//! The one way this crate reads XML. quick-xml hands out `A &amp; B` as
//! three events, and splits text at a comment or CDATA too, so a reader that
//! takes each text event as the value keeps only a part of it. Here an
//! element's text is one value again.

use quick_xml::Reader;
use quick_xml::escape::{escape, unescape};
use quick_xml::events::Event;

pub(crate) enum Node {
    /// The local name, without a namespace prefix.
    Start(String),
    End(String),
    /// Unescaped and trimmed, never empty.
    Text(String),
    Eof,
}

pub(crate) struct XmlReader<'a> {
    reader: Reader<&'a [u8]>,
    held: Option<Node>,
    position: usize,
}

impl<'a> XmlReader<'a> {
    pub(crate) fn new(xml: &'a str) -> Self {
        XmlReader {
            reader: Reader::from_str(xml),
            held: None,
            position: 0,
        }
    }

    /// Bytes read up to the end of the node last returned.
    pub(crate) fn position(&self) -> usize {
        self.position
    }

    pub(crate) fn next(&mut self) -> Result<Node, String> {
        if let Some(node) = self.held.take() {
            self.position = self.reader.buffer_position() as usize;
            return Ok(node);
        }
        let mut raw = String::new();
        loop {
            let before = self.reader.buffer_position() as usize;
            let node = match self.reader.read_event().map_err(|e| e.to_string())? {
                Event::Text(text) => {
                    raw.push_str(&text);
                    continue;
                }
                Event::GeneralRef(name) => {
                    raw.push_str(&format!("&{};", &*name));
                    continue;
                }
                Event::CData(text) => {
                    raw.push_str(&escape(&*text));
                    continue;
                }
                Event::Start(tag) => Node::Start(tag.local_name().as_ref().to_string()),
                Event::End(tag) => Node::End(tag.local_name().as_ref().to_string()),
                Event::Eof => Node::Eof,
                _ => continue,
            };
            let text = raw.trim();
            if !text.is_empty() {
                let text = unescape(text).map_err(|e| e.to_string())?.into_owned();
                self.held = Some(node);
                self.position = before;
                return Ok(Node::Text(text));
            }
            self.position = self.reader.buffer_position() as usize;
            return Ok(node);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(xml: &str) -> Result<Vec<String>, String> {
        let mut reader = XmlReader::new(xml);
        let mut out = Vec::new();
        loop {
            match reader.next()? {
                Node::Text(text) => out.push(text),
                Node::Eof => return Ok(out),
                _ => {}
            }
        }
    }

    #[test]
    fn text_with_entities_is_one_value() {
        let xml =
            "<a>\n <b> Berg &amp; S&#248;nn &lt;AS&gt; </b>\n <c/>\n <d>&quot;x&quot;</d>\n</a>";
        assert_eq!(texts(xml).unwrap(), ["Berg & Sønn <AS>", "\"x\""]);
    }

    #[test]
    fn cdata_and_comments_do_not_cut_the_text() {
        let xml = "<a><b>A <![CDATA[& <B>]]> &amp; C</b><c>Berg <!-- x -->AS</c></a>";
        assert_eq!(texts(xml).unwrap(), ["A & <B> & C", "Berg AS"]);
    }

    #[test]
    fn an_unknown_entity_is_refused() {
        assert!(texts("<a>x &nosuch; y</a>").is_err());
    }

    #[test]
    fn the_position_is_where_the_text_ends() {
        let xml = "<a>1&amp;2</a>";
        let mut reader = XmlReader::new(xml);
        reader.next().unwrap();
        assert!(matches!(reader.next().unwrap(), Node::Text(t) if t == "1&2"));
        assert_eq!(reader.position(), xml.find("</a>").unwrap());
        assert!(matches!(reader.next().unwrap(), Node::End(_)));
        assert_eq!(reader.position(), xml.len());
    }
}
