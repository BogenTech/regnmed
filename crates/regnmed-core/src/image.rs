//! A company logo made ready for the PDF writer (#93, docs/faktura.md).
//!
//! Done ONCE, when the logo is uploaded: the result is stored and every
//! document embeds those bytes as they are, so rendering never decodes
//! or re-encodes an image and stays deterministic.
//!
//! - JPEG goes in unchanged (`DCTDecode`); only the header is read.
//! - PNG is decoded to 8-bit samples and deflated again (`FlateDecode`).
//!   PNG's own filtered rows could go in with a predictor, but not its
//!   transparency: a PDF image has no alpha without a soft mask. Logos
//!   are usually transparent PNGs, so transparency is flattened onto
//!   white — the colour of the paper the logo sits on.

use std::io::{Read, Write};

use crate::pdf::{Image, ImageFilter};

/// The largest image accepted, in pixels. A logo needs a few hundred
/// pixels across; the cap keeps a decompression bomb out of the API's
/// memory budget.
pub const MAX_PIXELS: u64 = 4_000_000;
pub const MAX_SIDE: u32 = 4_000;
/// The most a logo may add to each PDF. Every issued invoice stores its
/// own copy, so a photo-sized logo would multiply across the archive and
/// every e-mail.
pub const MAX_EMBEDDED_BYTES: usize = 512 * 1024;

pub fn prepare(bytes: &[u8]) -> Result<Image, String> {
    let image = if bytes.starts_with(&[0xFF, 0xD8]) {
        jpeg(bytes)?
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(bytes)?
    } else {
        return Err("Logoen må være en PNG- eller JPEG-fil.".into());
    };
    if image.data.len() > MAX_EMBEDDED_BYTES {
        return Err(format!(
            "Logoen blir {} kB i hver PDF, og høyst {} kB er lov. Lagre den i lavere oppløsning.",
            image.data.len().div_ceil(1024),
            MAX_EMBEDDED_BYTES / 1024
        ));
    }
    Ok(image)
}

fn check_size(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("Bildet har ingen størrelse.".into());
    }
    if width > MAX_SIDE || height > MAX_SIDE || width as u64 * height as u64 > MAX_PIXELS {
        return Err(format!(
            "Bildet er {width}×{height} piksler. En logo trenger noen hundre piksler i bredden; \
             gjør den mindre (høyst {MAX_SIDE} piksler på hver side)."
        ));
    }
    Ok(())
}

fn be16(b: &[u8], at: usize) -> Option<u32> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]) as u32)
}

fn jpeg(bytes: &[u8]) -> Result<Image, String> {
    let broken = || "JPEG-filen er skadet.".to_string();
    let mut i = 2;
    loop {
        if *bytes.get(i).ok_or_else(broken)? != 0xFF {
            return Err(broken());
        }
        let marker = *bytes.get(i + 1).ok_or_else(broken)?;
        match marker {
            0xFF => i += 1, // fill byte
            0x01 | 0xD0..=0xD7 => i += 2,
            // SOFn: every start-of-frame except DHT, JPG and DAC.
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => {
                let height = be16(bytes, i + 5).ok_or_else(broken)?;
                let width = be16(bytes, i + 7).ok_or_else(broken)?;
                let components = *bytes.get(i + 9).ok_or_else(broken)?;
                if *bytes.get(i + 4).ok_or_else(broken)? != 8 {
                    return Err("JPEG med mer enn 8 bit per farge støttes ikke.".into());
                }
                if !matches!(components, 1 | 3) {
                    return Err(
                        "JPEG i CMYK støttes ikke. Lagre logoen som RGB, eller som PNG.".into(),
                    );
                }
                check_size(width, height)?;
                return Ok(Image {
                    width,
                    height,
                    components,
                    filter: ImageFilter::Dct,
                    data: bytes.to_vec(),
                });
            }
            0xD9 | 0xDA => return Err(broken()),
            _ => i += 2 + be16(bytes, i + 2).ok_or_else(broken)? as usize,
        }
    }
}

fn png(bytes: &[u8]) -> Result<Image, String> {
    let broken = || "PNG-filen er skadet.".to_string();
    let mut header = None;
    let (mut palette, mut transparency, mut compressed) = (&[][..], &[][..], Vec::new());
    let mut i = 8;
    while i + 8 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        let kind = &bytes[i + 4..i + 8];
        let data = bytes.get(i + 8..i + 8 + len).ok_or_else(broken)?;
        match kind {
            b"IHDR" if len == 13 => header = Some(data),
            b"PLTE" => palette = data,
            b"tRNS" => transparency = data,
            b"IDAT" => compressed.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        i += 12 + len;
    }
    let h = header.ok_or_else(broken)?;
    let width = u32::from_be_bytes(h[0..4].try_into().unwrap());
    let height = u32::from_be_bytes(h[4..8].try_into().unwrap());
    let (depth, color) = (h[8], h[9]);
    check_size(width, height)?;
    if h[12] != 0 {
        return Err("Lagre logoen uten interlacing (Adam7).".into());
    }
    let channels: usize = match (color, depth) {
        (0, 1 | 2 | 4 | 8) | (3, 1 | 2 | 4 | 8) => 1,
        (2, 8) => 3,
        (4, 8) => 2,
        (6, 8) => 4,
        (2 | 4 | 6 | 0, 16) => return Err("PNG med 16 bit per farge støttes ikke.".into()),
        _ => return Err(broken()),
    };
    if color == 3 && palette.is_empty() {
        return Err(broken());
    }
    let (w, rows) = (width as usize, height as usize);
    let row_bytes = (w * channels * depth as usize).div_ceil(8);
    let mut raw = Vec::with_capacity(rows * (row_bytes + 1));
    flate2::read::ZlibDecoder::new(&compressed[..])
        .take((rows * (row_bytes + 1)) as u64)
        .read_to_end(&mut raw)
        .map_err(|_| broken())?;
    if raw.len() != rows * (row_bytes + 1) {
        return Err(broken());
    }
    unfilter(&mut raw, row_bytes, (channels * depth as usize).div_ceil(8))?;

    let gray = matches!(color, 0 | 4);
    let mut out = Vec::with_capacity(w * rows * if gray { 1 } else { 3 });
    let max = (1u32 << depth) - 1;
    for row in raw.chunks(row_bytes + 1) {
        let row = &row[1..];
        // The n-th sample of the row, for depths below 8 too.
        let sample = |n: usize| -> u8 {
            if depth == 8 {
                row[n]
            } else {
                let bit = n * depth as usize;
                ((row[bit / 8] >> (8 - depth as usize - bit % 8)) as u32 & max) as u8
            }
        };
        for x in 0..w {
            let (rgb, alpha): ([u8; 3], u8) = match color {
                0 => {
                    let v = sample(x);
                    let key = be16(transparency, 0).map(|k| k as u8);
                    let g = (v as u32 * 255 / max) as u8;
                    ([g; 3], if key == Some(v) { 0 } else { 255 })
                }
                2 => {
                    let px = [row[3 * x], row[3 * x + 1], row[3 * x + 2]];
                    let key = (transparency.len() == 6)
                        .then(|| [transparency[1], transparency[3], transparency[5]]);
                    (px, if key == Some(px) { 0 } else { 255 })
                }
                3 => {
                    let n = sample(x) as usize;
                    let px = palette.get(3 * n..3 * n + 3).ok_or_else(broken)?;
                    (
                        [px[0], px[1], px[2]],
                        transparency.get(n).copied().unwrap_or(255),
                    )
                }
                4 => ([row[2 * x]; 3], row[2 * x + 1]),
                _ => ([row[4 * x], row[4 * x + 1], row[4 * x + 2]], row[4 * x + 3]),
            };
            let on_white =
                |c: u8| ((c as u32 * alpha as u32 + 255 * (255 - alpha as u32) + 127) / 255) as u8;
            if gray {
                out.push(on_white(rgb[0]));
            } else {
                out.extend(rgb.map(on_white));
            }
        }
    }
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&out).map_err(|e| e.to_string())?;
    Ok(Image {
        width,
        height,
        components: if gray { 1 } else { 3 },
        filter: ImageFilter::Flate,
        data: encoder.finish().map_err(|e| e.to_string())?,
    })
}

/// Reverses PNG's per-row filters in place (PNG spec §9). `bpp` is the
/// bytes per complete pixel, at least 1.
fn unfilter(raw: &mut [u8], row_bytes: usize, bpp: usize) -> Result<(), String> {
    let stride = row_bytes + 1;
    for r in 0..raw.len() / stride {
        let (done, rest) = raw.split_at_mut(r * stride);
        let prior = if r == 0 {
            None
        } else {
            Some(&done[done.len() - row_bytes..])
        };
        let (filter, row) = rest[..stride].split_first_mut().unwrap();
        for i in 0..row_bytes {
            let a = if i >= bpp { row[i - bpp] as i16 } else { 0 };
            let b = prior.map_or(0, |p| p[i] as i16);
            let c = if i >= bpp {
                prior.map_or(0, |p| p[i - bpp] as i16)
            } else {
                0
            };
            let add = match *filter {
                0 => 0,
                1 => a,
                2 => b,
                3 => (a + b) / 2,
                4 => {
                    let p = a + b - c;
                    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
                _ => return Err("PNG-filen er skadet.".into()),
            };
            row[i] = row[i].wrapping_add(add as u8);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PNG from raw rows, each stored with filter 0 (`filters_are_undone`
    /// covers the others). CRCs are left zero: the decoder does not read
    /// them.
    fn png_file(
        w: u32,
        h: u32,
        color: u8,
        depth: u8,
        rows: &[Vec<u8>],
        extra: &[(&[u8; 4], &[u8])],
    ) -> Vec<u8> {
        let mut raw = Vec::new();
        for row in rows {
            raw.push(0);
            raw.extend_from_slice(row);
        }
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&raw).unwrap();
        let idat = z.finish().unwrap();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[depth, color, 0, 0, 0]);
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut chunk = |kind: &[u8], data: &[u8]| {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            out.extend_from_slice(&[0; 4]);
        };
        chunk(b"IHDR", &ihdr);
        for (kind, data) in extra {
            chunk(*kind, data);
        }
        chunk(b"IDAT", &idat);
        chunk(b"IEND", &[]);
        out
    }

    fn samples(image: &Image) -> Vec<u8> {
        let mut out = Vec::new();
        flate2::read::ZlibDecoder::new(&image.data[..])
            .read_to_end(&mut out)
            .unwrap();
        out
    }

    #[test]
    fn transparency_is_flattened_onto_white() {
        // RGBA: opaque red, fully transparent black, half-transparent black.
        let file = png_file(
            3,
            1,
            6,
            8,
            &[vec![255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 128]],
            &[],
        );
        let image = prepare(&file).unwrap();
        assert_eq!((image.width, image.height, image.components), (3, 1, 3));
        assert_eq!(image.filter, ImageFilter::Flate);
        assert_eq!(samples(&image), [255, 0, 0, 255, 255, 255, 127, 127, 127]);
    }

    #[test]
    fn a_palette_png_with_one_bit_depth() {
        // Two colours, eight pixels in one byte: 1010_0000 plus padding.
        let file = png_file(
            3,
            1,
            3,
            1,
            &[vec![0b1010_0000]],
            &[(b"PLTE", &[0, 0, 255, 255, 255, 0]), (b"tRNS", &[255, 0])],
        );
        let image = prepare(&file).unwrap();
        // Index 1 is transparent yellow -> white; index 0 is blue.
        assert_eq!(samples(&image), [255, 255, 255, 0, 0, 255, 255, 255, 255]);
    }

    #[test]
    fn filters_are_undone() {
        // Gray, two rows, both filtered: Sub on the first, Up on the second.
        let mut raw = vec![1, 10, 5, 5];
        raw.extend([2, 1, 1, 1]);
        unfilter(&mut raw, 3, 1).unwrap();
        assert_eq!(raw, [1, 10, 15, 20, 2, 11, 16, 21]);
        // Paeth on a single row reduces to Sub.
        let mut raw = vec![4, 7, 1];
        unfilter(&mut raw, 2, 1).unwrap();
        assert_eq!(raw, [4, 7, 8]);
    }

    #[test]
    fn a_gray_png_stays_gray() {
        let file = png_file(2, 1, 0, 8, &[vec![0, 200]], &[]);
        let image = prepare(&file).unwrap();
        assert_eq!(image.components, 1);
        assert_eq!(samples(&image), [0, 200]);
    }

    #[test]
    fn a_jpeg_goes_in_as_it_is() {
        // SOI, an APP0 segment, then SOF0: 8 bit, 20 high, 30 wide, 3 comps.
        let mut file = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0];
        file.extend([0xFF, 0xC0, 0, 17, 8, 0, 20, 0, 30, 3]);
        file.extend([0; 9]);
        let image = prepare(&file).unwrap();
        assert_eq!((image.width, image.height, image.components), (30, 20, 3));
        assert_eq!(image.filter, ImageFilter::Dct);
        assert_eq!(image.data, file);
        // A photo-sized file would be copied into every stored invoice.
        file.resize(MAX_EMBEDDED_BYTES + 1, 0);
        assert!(prepare(&file).unwrap_err().contains("i hver PDF"));
    }

    #[test]
    fn refuses_what_it_cannot_embed() {
        assert!(prepare(b"GIF89a").unwrap_err().contains("PNG- eller JPEG"));
        let mut cmyk = vec![0xFF, 0xD8, 0xFF, 0xC2, 0, 20, 8, 0, 20, 0, 30, 4];
        cmyk.extend([0; 12]);
        assert!(prepare(&cmyk).unwrap_err().contains("CMYK"));
        let wide = png_file(5_000, 1, 0, 8, &[vec![0; 5_000]], &[]);
        assert!(prepare(&wide).unwrap_err().contains("5000×1"));
        let deep = png_file(1, 1, 2, 16, &[vec![0; 6]], &[]);
        assert!(prepare(&deep).unwrap_err().contains("16 bit"));
        // Truncated pixel data.
        let short = png_file(4, 4, 0, 8, &[vec![0; 4]], &[]);
        assert!(prepare(&short).unwrap_err().contains("skadet"));
    }
}
