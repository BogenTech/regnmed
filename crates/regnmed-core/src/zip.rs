//! A minimal ZIP writer (PKWARE APPNOTE 6.3), for handing a company all of
//! its data as one file (docs/personvern.md §4).
//!
//! Built to be streamed: each file is finished in memory, handed out as
//! bytes, and forgotten. Only the directory at the end is kept, about a
//! hundred bytes a file, so the archive may be any size. Offsets past 4 GB
//! and more than 65 534 files use the ZIP64 records.

use std::io::Write;

use chrono::{Datelike, NaiveDateTime, Timelike};
use flate2::{Compression, Crc, write::DeflateEncoder};
use sha2::{Digest, Sha256};

const VERSION: u16 = 45; // 4.5 = ZIP64
const UTF8_NAMES: u16 = 1 << 11;

enum Body {
    Deflating(DeflateEncoder<Vec<u8>>),
    Deflated(Vec<u8>),
    Stored(Vec<u8>),
}

/// One file of the archive.
pub struct ZipEntry {
    name: String,
    body: Body,
    crc: Crc,
    sha256: Sha256,
    size: u64,
}

impl ZipEntry {
    /// A file worth compressing (text), written piece by piece.
    pub fn text(name: impl Into<String>) -> Self {
        let encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
        Self::new(name.into(), Body::Deflating(encoder))
    }

    /// A document that is compressed already (PDF, photo), stored as it is
    /// and without a second copy in memory.
    pub fn document(name: impl Into<String>, content: Vec<u8>) -> Self {
        let mut entry = Self::new(name.into(), Body::Stored(Vec::new()));
        entry.count(&content);
        entry.body = Body::Stored(content);
        entry
    }

    fn new(name: String, body: Body) -> Self {
        ZipEntry {
            name,
            body,
            crc: Crc::new(),
            sha256: Sha256::new(),
            size: 0,
        }
    }

    fn count(&mut self, bytes: &[u8]) {
        self.crc.update(bytes);
        self.sha256.update(bytes);
        self.size += bytes.len() as u64;
    }

    pub fn write(&mut self, bytes: &[u8]) {
        self.count(bytes);
        match &mut self.body {
            Body::Deflating(encoder) => encoder
                .write_all(bytes)
                .expect("writing to a Vec cannot fail"),
            Body::Stored(content) => content.extend(bytes),
            Body::Deflated(_) => panic!("the file is closed"),
        }
    }

    /// Nothing more is written. A compressor holds a third of a megabyte,
    /// which counts when many files wait to be added.
    pub fn close(mut self) -> Self {
        if let Body::Deflating(encoder) = self.body {
            self.body = Body::Deflated(encoder.finish().expect("writing to a Vec cannot fail"));
        }
        self
    }
}

/// What the archive holds of one file, for the table of contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub name: String,
    pub size: u64,
    pub sha256: [u8; 32],
}

pub struct ZipWriter {
    directory: Vec<u8>,
    count: u64,
    offset: u64,
    /// MS-DOS time and date, the same for every file.
    stamp: (u16, u16),
}

impl ZipWriter {
    pub fn new(at: NaiveDateTime) -> Self {
        let time = (at.hour() << 11) | (at.minute() << 5) | (at.second() / 2);
        let date = ((at.year() - 1980).clamp(0, 127) as u32) << 9 | (at.month() << 5) | at.day();
        ZipWriter {
            directory: Vec::new(),
            count: 0,
            offset: 0,
            stamp: (time as u16, date as u16),
        }
    }

    /// Finishes a file: its header and its content, to be sent in that
    /// order. A single file must be under 4 GB.
    pub fn add(&mut self, entry: ZipEntry) -> ([Vec<u8>; 2], Written) {
        let entry = entry.close();
        let (method, body) = match entry.body {
            Body::Deflated(content) => (8_u16, content),
            Body::Stored(content) => (0, content),
            Body::Deflating(_) => unreachable!("closed above"),
        };
        let size = u32::try_from(entry.size).expect("a file in the archive is under 4 GB");
        let packed = u32::try_from(body.len()).expect("a file in the archive is under 4 GB");

        // The fields the local header and the directory have in common.
        let mut common = Vec::with_capacity(26);
        for v in [VERSION, UTF8_NAMES, method, self.stamp.0, self.stamp.1] {
            common.extend(v.to_le_bytes());
        }
        for v in [entry.crc.sum(), packed, size] {
            common.extend(v.to_le_bytes());
        }
        common.extend((entry.name.len() as u16).to_le_bytes());

        let mut header = Vec::with_capacity(30 + entry.name.len());
        header.extend(0x0403_4b50_u32.to_le_bytes());
        header.extend(&common);
        header.extend(0_u16.to_le_bytes()); // extra field
        header.extend(entry.name.as_bytes());

        let far = self.offset >= u64::from(u32::MAX);
        let d = &mut self.directory;
        d.extend(0x0201_4b50_u32.to_le_bytes());
        d.extend(VERSION.to_le_bytes()); // made by
        d.extend(&common);
        d.extend(if far { 12_u16 } else { 0 }.to_le_bytes()); // extra field
        d.extend([0; 2 + 2 + 2 + 4]); // comment, disk, attributes
        d.extend(u32::try_from(self.offset).unwrap_or(u32::MAX).to_le_bytes());
        d.extend(entry.name.as_bytes());
        if far {
            d.extend(1_u16.to_le_bytes());
            d.extend(8_u16.to_le_bytes());
            d.extend(self.offset.to_le_bytes());
        }

        self.count += 1;
        self.offset += (header.len() + body.len()) as u64;
        let written = Written {
            name: entry.name,
            size: entry.size,
            sha256: entry.sha256.finalize().into(),
        };
        ([header, body], written)
    }

    /// The directory that ends the archive. Without it the file is not a
    /// ZIP, so a download that broke can never pass for a whole one.
    pub fn finish(self) -> Vec<u8> {
        let (start, size) = (self.offset, self.directory.len() as u64);
        let mut out = self.directory;
        if self.count >= 0xffff || start + size >= u64::from(u32::MAX) {
            out.extend(0x0606_4b50_u32.to_le_bytes());
            out.extend(44_u64.to_le_bytes()); // the rest of this record
            out.extend(VERSION.to_le_bytes());
            out.extend(VERSION.to_le_bytes());
            out.extend([0; 8]); // disk numbers
            for v in [self.count, self.count, size, start] {
                out.extend(v.to_le_bytes());
            }
            out.extend(0x0706_4b50_u32.to_le_bytes());
            out.extend(0_u32.to_le_bytes());
            out.extend((start + size).to_le_bytes());
            out.extend(1_u32.to_le_bytes());
        }
        out.extend(0x0605_4b50_u32.to_le_bytes());
        out.extend([0; 4]); // disk numbers
        let count = u16::try_from(self.count).unwrap_or(u16::MAX);
        out.extend(count.to_le_bytes());
        out.extend(count.to_le_bytes());
        for v in [size, start] {
            out.extend(u32::try_from(v).unwrap_or(u32::MAX).to_le_bytes());
        }
        out.extend([0; 2]); // comment
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn at() -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 13)
            .unwrap()
            .and_hms_opt(14, 30, 10)
            .unwrap()
    }

    /// `unzip` is the judge, not a reader written from the same
    /// understanding as the writer. `None` when it is not installed.
    fn unzip(args: &[&str]) -> Option<(bool, Vec<u8>)> {
        match Command::new("unzip").args(args).output() {
            Ok(o) => Some((o.status.success(), o.stdout)),
            Err(_) => {
                eprintln!("skipping: unzip not installed");
                None
            }
        }
    }

    #[test]
    fn unzip_reads_the_files_back() {
        let mut zip = ZipWriter::new(at());
        let mut out = Vec::new();
        let mut text = ZipEntry::text("regnskap/bilag på norsk.csv");
        text.write("æøå;1\r\n".repeat(5000).as_bytes());
        let document = ZipEntry::document("bilag/faktura.pdf", vec![0xff; 200_000]);
        for entry in [text, document, ZipEntry::text("tom.csv")] {
            let (parts, _) = zip.add(entry);
            out.extend(parts.concat());
        }
        out.extend(zip.finish());
        assert!(out.len() > 200_000 && out.len() < 210_000, "{}", out.len());

        let dir = std::env::temp_dir().join(format!("regnmed-zip-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("a.zip");
        std::fs::write(&file, &out).unwrap();
        let file = file.to_str().unwrap();
        if let Some((ok, text)) = unzip(&["-tq", file]) {
            assert!(ok, "{}", String::from_utf8_lossy(&text));
            let (_, body) = unzip(&["-p", file, "bilag/faktura.pdf"]).unwrap();
            assert_eq!(body.len(), 200_000);
            // A broken download is not a ZIP.
            std::fs::write(file, &out[..out.len() - 30]).unwrap();
            assert!(!unzip(&["-tq", file]).unwrap().0);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_hash_is_of_the_content() {
        let mut entry = ZipEntry::text("a");
        entry.write(b"ab");
        entry.write(b"c");
        let (_, written) = ZipWriter::new(at()).add(entry);
        assert_eq!(written.size, 3);
        assert_eq!(written.sha256, crate::hash::sha256(b"abc"));
    }

    /// Writes 4.2 GB, so it is run by hand:
    /// `cargo test -p regnmed-core zip64 -- --ignored`
    #[test]
    #[ignore = "writes 4.2 GB"]
    fn zip64_past_four_gigabytes_and_65535_files() {
        let path = std::env::temp_dir().join(format!("regnmed-{}.zip", uuid::Uuid::new_v4()));
        let mut file = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
        let mut zip = ZipWriter::new(at());
        let block = vec![7_u8; 100 << 20];
        for i in 0..42 {
            zip.add(ZipEntry::document(format!("stor/{i}"), block.clone()))
                .0
                .iter()
                .for_each(|p| file.write_all(p).unwrap());
        }
        for i in 0..66_000 {
            let mut entry = ZipEntry::text(format!("liten/{i}"));
            entry.write(i.to_string().as_bytes());
            zip.add(entry)
                .0
                .iter()
                .for_each(|p| file.write_all(p).unwrap());
        }
        file.write_all(&zip.finish()).unwrap();
        file.flush().unwrap();
        let path_text = path.to_str().unwrap();
        let tested = unzip(&["-tq", path_text]);
        let last = unzip(&["-p", path_text, "liten/65999"]);
        std::fs::remove_file(&path).unwrap();
        assert!(tested.unwrap().0);
        assert_eq!(last.unwrap().1, b"65999");
    }
}
