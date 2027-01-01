//! Writes the version for reading: an EPUB with the text of the file, that only Rayonne uses.

use std::io::{Cursor, Write};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use super::tidy::escape;
use crate::error::AppError;

pub struct File {
    pub name: String,
    pub kind: &'static str,
    pub content: Vec<u8>,
}

/// A line of the table of contents.
pub struct Line {
    pub title: String,
    pub href: String,
    pub lines: Vec<Line>,
}

#[derive(Default)]
pub struct Book {
    pub title: String,
    pub language: Option<String>,
    pub isbns: Vec<String>,
    /// From right to left.
    pub is_rtl: bool,
    /// In the order of reading.
    pub pages: Vec<(String, String)>,
    pub files: Vec<File>,
    pub contents: Vec<Line>,
}

const CONTAINER: &str = "<?xml version=\"1.0\"?><container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\"><rootfiles><rootfile full-path=\"book.opf\" media-type=\"application/oebps-package+xml\"/></rootfiles></container>";

fn text(value: &str) -> String {
    let mut out = String::new();
    escape(value, true, &mut out);
    out
}

fn list(lines: &[Line], out: &mut String) {
    out.push_str("<ol>");
    for line in lines {
        let (href, title) = (text(&line.href), text(&line.title));
        out.push_str(&format!("<li><a href=\"{href}\">{title}</a>"));
        if !line.lines.is_empty() {
            list(&line.lines, out);
        }
        out.push_str("</li>");
    }
    out.push_str("</ol>");
}

impl Book {
    /// The same book always gives the same file.
    pub fn write(&self) -> Result<Vec<u8>, AppError> {
        let failed = |e: zip::result::ZipError| AppError::Internal(format!("writing: {e}"));
        let io = |e: std::io::Error| AppError::Internal(format!("writing: {e}"));
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let plain = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .last_modified_time(DateTime::default());
        let packed = plain.compression_method(CompressionMethod::Deflated);
        let mut add = |name: &str, options, content: &[u8]| {
            zip.start_file(name, options).map_err(failed)?;
            zip.write_all(content).map_err(io)
        };
        add("mimetype", plain, b"application/epub+zip")?;
        add("META-INF/container.xml", packed, CONTAINER.as_bytes())?;
        add("book.opf", packed, self.package().as_bytes())?;
        let mut contents = String::new();
        list(&self.contents, &mut contents);
        let title = text(&self.title);
        let contents = format!("<?xml version=\"1.0\" encoding=\"utf-8\"?><html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\"><head><title>{title}</title></head><body><nav epub:type=\"toc\">{contents}</nav></body></html>");
        add("nav.xhtml", packed, contents.as_bytes())?;
        for (name, page) in &self.pages {
            add(name, packed, page.as_bytes())?;
        }
        for file in &self.files {
            // Images are packed already.
            let options = match file.kind {
                "text/css" | "image/svg+xml" | "font/ttf" | "font/otf" | "image/bmp" => packed,
                _ => plain,
            };
            add(&file.name, options, &file.content)?;
        }
        Ok(zip.finish().map_err(failed)?.into_inner())
    }

    fn package(&self) -> String {
        let mut items = String::new();
        let mut spine = String::new();
        for (n, (name, page)) in self.pages.iter().enumerate() {
            let svg = if page.contains("<svg") {
                " properties=\"svg\""
            } else {
                ""
            };
            items += &format!(
                "<item id=\"p{n}\" href=\"{name}\" media-type=\"application/xhtml+xml\"{svg}/>"
            );
            spine += &format!("<itemref idref=\"p{n}\"/>");
        }
        for (n, File { name, kind, .. }) in self.files.iter().enumerate() {
            items += &format!("<item id=\"f{n}\" href=\"{name}\" media-type=\"{kind}\"/>");
        }
        let language = text(self.language.as_deref().unwrap_or("und"));
        let title = text(&self.title);
        let isbns: String = self
            .isbns
            .iter()
            .map(|n| {
                format!(
                    "<dc:identifier opf:scheme=\"ISBN\">{}</dc:identifier>",
                    text(n)
                )
            })
            .collect();
        let direction = match self.is_rtl {
            true => " page-progression-direction=\"rtl\"",
            false => "",
        };
        format!("<?xml version=\"1.0\" encoding=\"utf-8\"?><package xmlns=\"http://www.idpf.org/2007/opf\" xmlns:opf=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"id\"><metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:identifier id=\"id\">rayonne-reading</dc:identifier>{isbns}<dc:title>{title}</dc:title><dc:language>{language}</dc:language><meta property=\"dcterms:modified\">2000-01-01T00:00:00Z</meta></metadata><manifest><item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>{items}</manifest><spine{direction}>{spine}</spine></package>")
    }
}
