//! How a browser presents a file, and the name that it saves it with (RFC 6266).

#[derive(Clone, Copy)]
pub enum Disposition {
    /// Saved.
    Attachment,
    /// Shown, when the browser can.
    Inline,
}

/// Bytes of a name. File systems take no more, and proxies refuse long headers.
const LONGEST: usize = 255;

impl Disposition {
    /// The header `Content-Disposition` of a file, whatever its name. Only has ASCII, which
    /// headers are limited to: the name is also written encoded, and simpler for old programs.
    pub fn named(self, stem: &str, extension: &str) -> String {
        // What is no name for a file, or could end the header.
        let clean = |c: char| match c {
            '/' | '\\' => '_',
            c if c.is_control() => '_',
            c => c,
        };
        let extension: String = extension.chars().map(clean).collect();
        let mut name = String::new();
        for c in stem.chars().map(clean) {
            if name.len() + c.len_utf8() + 1 + extension.len() > LONGEST {
                break;
            }
            name.push(c);
        }
        let name = format!("{name}.{extension}");

        let simple: String = name
            .chars()
            .map(|c| match c {
                '"' => '_',
                c if c.is_ascii() => c,
                _ => '_',
            })
            .collect();
        let encoded: String = name
            .bytes()
            .map(|b| match b {
                b if b.is_ascii_alphanumeric() || b"-._".contains(&b) => char::from(b).to_string(),
                b => format!("%{b:02X}"),
            })
            .collect();
        let kind = match self {
            Self::Attachment => "attachment",
            Self::Inline => "inline",
        };
        format!("{kind}; filename=\"{simple}\"; filename*=UTF-8''{encoded}")
    }
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::Disposition::{Attachment, Inline};

    #[test]
    fn any_name_makes_a_header() {
        for (stem, simple, encoded) in [
            ("Ete", "Ete", "Ete"),
            ("\u{c9}t\u{e9}", "_t_", "%C3%89t%C3%A9"),
            ("E\u{301}te\u{301}", "E_te_", "E%CC%81te%CC%81"),
            ("日本", "__", "%E6%97%A5%E6%9C%AC"),
            (
                "a \"1\"; b='%'",
                "a _1_; b='%'",
                "a%20%221%22%3B%20b%3D%27%25%27",
            ),
            ("..\\../a", ".._.._a", ".._.._a"),
            (
                "a\r\nSet-Cookie: b\0\u{7f}",
                "a__Set-Cookie: b__",
                "a__Set-Cookie%3A%20b__",
            ),
        ] {
            let header = Attachment.named(stem, "epub");
            let expected =
                format!("attachment; filename=\"{simple}.epub\"; filename*=UTF-8''{encoded}.epub");
            assert_eq!(header, expected);
            HeaderValue::from_str(&header).unwrap();
        }
        assert!(Inline
            .named("a", "pdf")
            .starts_with("inline; filename=\"a.pdf\""));
    }

    #[test]
    fn a_long_name_is_cut_before_its_extension() {
        for (stem, kept) in [("a".repeat(5000), 250), ("é".repeat(5000), 125)] {
            let header = Attachment.named(&stem, "epub");
            let name = header.split('"').nth(1).unwrap();
            assert_eq!(name.len(), kept + ".epub".len());
            assert!(name.ends_with(".epub") && header.len() < 1000);
        }
    }
}
