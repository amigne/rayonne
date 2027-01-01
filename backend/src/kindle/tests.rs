use std::io::{Cursor, Read};

use super::*;

const NEWER: &[u8] = include_bytes!("../../testdata/kindle/newer.azw3");
const BOTH: &[u8] = include_bytes!("../../testdata/kindle/both.mobi");
const SOURCE: &[u8] = include_bytes!("../../testdata/kindle/source.epub");

fn files(epub: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut zip = zip::ZipArchive::new(Cursor::new(epub)).unwrap();
    let count = zip.len();
    let read = |n| {
        let mut file = zip.by_index(n).unwrap();
        let mut content = Vec::new();
        file.read_to_end(&mut content).unwrap();
        (file.name().unwrap().to_string(), content)
    };
    (0..count).map(read).collect()
}

fn file(files: &[(String, Vec<u8>)], wanted: &str) -> String {
    let found = files.iter().find(|(name, _)| name.contains(wanted));
    String::from_utf8(found.unwrap_or_else(|| panic!("{wanted}")).1.clone()).unwrap()
}

/// The words of the pages, in order.
fn words(files: &[(String, Vec<u8>)]) -> Vec<String> {
    let mut words = Vec::new();
    for (name, page) in files {
        let is_page = name.ends_with(".xhtml") && !name.starts_with("nav") && name != "cover.xhtml";
        if !is_page {
            continue;
        }
        let page = String::from_utf8(page.clone()).unwrap();
        let page = crate::xml::parse_lenient(&page).unwrap_or_else(|e| panic!("{name}: {e}"));
        let body = page
            .descendants()
            .find(|n| n.has_tag_name(("http://www.w3.org/1999/xhtml", "body")));
        for text in body
            .unwrap()
            .descendants()
            .filter(|node| node.is_text())
            .map(|node| node.text())
        {
            words.extend(text.unwrap().split_whitespace().map(str::to_string));
        }
    }
    words
}

/// Follows a link to the text of the element that it leads to.
fn follow(files: &[(String, Vec<u8>)], link: &str) -> String {
    let (page, id) = link.split_once('#').unwrap_or((link, ""));
    let text = file(files, page);
    let page = crate::xml::parse_lenient(&text).unwrap();
    let mut nodes = page.descendants();
    let node = nodes.find(|n| n.attribute("id") == Some(id) || id.is_empty() && n.is_root());
    let node = node.unwrap_or_else(|| panic!("{link}"));
    node.descendants()
        .filter_map(|n| n.text().filter(|_| n.is_text()))
        .collect()
}

fn links(files: &[(String, Vec<u8>)], page: &str) -> Vec<(String, String)> {
    let text = file(files, page);
    let page = crate::xml::parse_lenient(&text).unwrap();
    let links = page.descendants().filter(|n| n.tag_name().name() == "a");
    let links =
        links.filter_map(|n| Some((n.text()?.to_string(), n.attribute("href")?.to_string())));
    links.collect()
}

#[test]
fn a_book_is_read_whole() {
    for data in [NEWER, BOTH] {
        let book = Kindle::open(data).unwrap();
        assert!(book.is_newer());
        assert_eq!(book.title().unwrap(), "Écueils & albatros");
        assert_eq!(book.texts(100), ["Jules Verne", "Charles Baudelaire"]);
        assert_eq!(book.language().unwrap(), "fr");
        let made = book.to_epub().unwrap();
        assert!(made == book.to_epub().unwrap());
        let files = files(&made);
        assert_eq!(words(&files), words(&self::files(SOURCE)));

        // Its table of contents and its links lead to the right places.
        let contents = links(&files, "nav.xhtml");
        let titles: Vec<&str> = contents.iter().map(|(title, _)| title.as_str()).collect();
        assert_eq!(
            titles,
            ["Un écueil fuyant", "Les gens de mer", "L’albatros"]
        );
        assert_eq!(follow(&files, &contents[1].1), "Les gens de mer");
        assert!(file(&files, "nav.xhtml").contains("Un écueil fuyant</a><ol><li>"));
        let all: Vec<_> = files
            .iter()
            .filter(|(name, _)| name.starts_with("page"))
            .flat_map(|(name, _)| links(&files, name))
            .collect();
        let to = |text: &str| {
            follow(
                &files,
                &all.iter().find(|(title, _)| title == text).unwrap().1,
            )
        };
        assert!(to("l’albatros").starts_with("Souvent, pour s’amuser"));
        assert!(to("la suite").starts_with("La suite : Les négociants"));
        assert_eq!(to("Retour"), "Un écueil fuyant");

        // So do those to images, styles and fonts. Calibre packs images
        // again: the paper, the cover, its small version, then the map.
        let all = |is_wanted: fn(&str) -> bool| -> String {
            let names = files.iter().filter(|(name, _)| is_wanted(name));
            names.map(|(name, _)| file(&files, name)).collect()
        };
        let named = |name: &str| &files.iter().find(|(other, _)| other == name).unwrap().1;
        let pages = all(|name| name.starts_with("page"));
        assert!(!pages.contains("kindle:") && !pages.contains(" aid="));
        let (_, map) = pages.split_once("src=\"").unwrap();
        assert!(map.starts_with("images/00004."));
        let styles = all(|name| name.ends_with(".css"));
        let (_, font) = styles.split_once("url(fonts/").unwrap();
        let font = named(&format!("fonts/{}", font.split_once(')').unwrap().0));
        assert!(font.starts_with(&[0, 1, 0, 0]));
        let cover = files
            .iter()
            .find(|(name, _)| name.starts_with("images/00002."));
        assert_eq!(book.cover().unwrap(), cover.unwrap().1);
    }
}

const OLDER: &[u8] = include_bytes!("../../testdata/kindle/older.mobi");
const PLAIN: &[u8] = include_bytes!("../../testdata/kindle/plain.mobi");

#[test]
fn an_old_book_is_read_whole() {
    for data in [OLDER, PLAIN] {
        let book = Kindle::open(data).unwrap();
        assert!(!book.is_newer());
        assert_eq!(book.title().unwrap(), "Écueils & albatros");
        assert_eq!(book.texts(100), ["Jules Verne", "Charles Baudelaire"]);
        assert_eq!(book.language().unwrap(), "fr");
        let files = files(&book.to_epub().unwrap());
        assert_eq!(words(&files), words(&self::files(SOURCE)));

        let contents = links(&files, "nav.xhtml");
        let titles: Vec<&str> = contents.iter().map(|(title, _)| title.as_str()).collect();
        assert_eq!(
            titles,
            ["Un écueil fuyant", "Les gens de mer", "L’albatros"]
        );
        // The name is just before the text that it leads to.
        let after = |link: &str| {
            let (page, id) = link.split_once('#').unwrap();
            let page = file(&files, page);
            let (_, after) = page.split_once(&format!("id=\"{id}\"")).unwrap();
            let after = after.split_once('>').unwrap().1;
            let after = after.replace("</a>", "");
            after.split_inclusive('>').find_map(|piece| {
                let text = piece.split('<').next().unwrap().trim();
                (!text.is_empty()).then(|| text.to_string())
            })
        };
        assert_eq!(after(&contents[1].1).unwrap(), "Les gens de mer");
        assert_eq!(after(&contents[2].1).unwrap(), "L’albatros");
        let pages = files.iter().filter(|(name, _)| name.starts_with("page"));
        let all: Vec<_> = pages.flat_map(|(name, _)| links(&files, name)).collect();
        let to = |text: &str| after(&all.iter().find(|(title, _)| title == text).unwrap().1);
        // Calibre puts it after the poem.
        assert!(to("l’albatros").unwrap().starts_with("Retour"));
        assert!(to("la suite").unwrap().starts_with("La suite"));
        assert_eq!(to("Retour").unwrap(), "Un écueil fuyant");
        assert!(file(&files, "page00000").contains("src=\"images/0000"));
        assert!(book.cover().is_some());
    }
}

/// A file with this text, written as the first readers want it.
fn old_book(packing: u16, codepage: u32, records: &[&[u8]], others: &[&[u8]]) -> Vec<u8> {
    let mut head = vec![0; 16 + 232];
    head[0..2].copy_from_slice(&packing.to_be_bytes());
    head[4..8].copy_from_slice(&1000u32.to_be_bytes());
    head[8..10].copy_from_slice(&(records.len() as u16).to_be_bytes());
    head[16..20].copy_from_slice(b"MOBI");
    let mut set = |at: usize, value: u32| head[at..at + 4].copy_from_slice(&value.to_be_bytes());
    set(20, 232);
    set(28, codepage);
    set(36, 6);
    set(84, 248);
    set(88, 5);
    set(108, records.len() as u32 + 1);
    set(112, records.len() as u32 + 1);
    set(116, others.len() as u32);
    set(244, u32::MAX);
    head.extend(b"Title");
    let mut all: Vec<&[u8]> = vec![&head];
    all.extend(records);
    all.extend(others);
    let mut data = vec![0; 78];
    data[60..68].copy_from_slice(b"BOOKMOBI");
    data[76..78].copy_from_slice(&(all.len() as u16).to_be_bytes());
    let mut at = 78 + 8 * all.len();
    for record in &all {
        data.extend((at as u32).to_be_bytes());
        data.extend([0; 4]);
        at += record.len();
    }
    data.extend(all.concat());
    data
}

fn text_of(data: &[u8]) -> String {
    let book = Kindle::open(data).unwrap();
    assert_eq!(book.title().unwrap(), "Title");
    words(&files(&book.to_epub().unwrap())).join(" ")
}

#[test]
fn both_encodings_are_read() {
    let old = old_book(1, 1252, &[b"<p>L\x92\xe9t\xe9 \x97 \x9cuvre"], &[]);
    assert_eq!(text_of(&old), "L’été — œuvre");
    let recent = old_book(1, 65001, &["<p>L’été <p>— œuvre".as_bytes()], &[]);
    assert_eq!(text_of(&recent), "L’été — œuvre");
}

#[test]
fn words_packed_with_codes_are_read() {
    // Codes of 8 bits: the byte n stands for the part 255 - n.
    let mut huffman = b"HUFF\0\0\0\x18".to_vec();
    huffman.extend(
        [24u32, 24 + 1024, 0, 0]
            .iter()
            .flat_map(|n| n.to_be_bytes()),
    );
    huffman.extend((0..256u32).flat_map(|_| (0xff << 8 | 0x80 | 8u32).to_be_bytes()));
    huffman.extend([0; 256]);
    // The last one is packed itself: it holds the two others.
    let parts: [(&[u8], u16); 3] = [(b"mer ", 0x8000), (b"<p>La ", 0x8000), (&[254, 255], 0)];
    let mut words = b"CDIC\0\0\0\x10".to_vec();
    words.extend([3u32, 8].iter().flat_map(|n| n.to_be_bytes()));
    let mut at = 2 * parts.len() as u16;
    for (part, _) in parts {
        words.extend(at.to_be_bytes());
        at += 2 + part.len() as u16;
    }
    for (part, flag) in parts {
        words.extend((part.len() as u16 | flag).to_be_bytes());
        words.extend(part);
    }
    let book = old_book(17480, 65001, &[&[253, 255], &[255]], &[&huffman, &words]);
    assert_eq!(text_of(&book), "La mer mer mer");
    // One that holds itself.
    let at = words.len() - 2;
    words[at..].copy_from_slice(&[253, 253]);
    let endless = old_book(17480, 65001, &[&[253]], &[&huffman, &words]);
    assert!(Kindle::open(&endless).unwrap().to_epub().is_err());
}

#[test]
fn old_pages_are_cut_and_linked() {
    let text =
        "<html><head><guide><reference type=\"toc\" filepos=0000000172></guide></head><body>\
        <p height=\"1em\" width=\"-5\">One<mbp:pagebreak/><mbp:pagebreak/><p>Two<mbp:pagebreak/>\
        <A filepos=0000000090><b>First</b> one</A></body></html>";
    let first = text.find("<p height").unwrap();
    let list = text.find("<A ").unwrap();
    let text = text
        .replace("0000000172", &format!("{list:010}"))
        .replace("0000000090", &format!("{first:010}"));
    let book = old_book(1, 65001, &[text.as_bytes()], &[]);
    let files = files(&Kindle::open(&book).unwrap().to_epub().unwrap());
    assert_eq!(
        files
            .iter()
            .filter(|(name, _)| name.starts_with("page"))
            .count(),
        3
    );
    assert_eq!(
        links(&files, "nav.xhtml"),
        [(
            "First one".to_string(),
            format!("page00000.xhtml#at{first}")
        )]
    );
    let page = file(&files, "page00000");
    assert!(
        page.contains("<p style=\"margin-top:1em;text-indent:-5px\">One</p>"),
        "{page}"
    );
    assert!(page.contains(&format!("<a id=\"at{first}\"></a>")));
}

#[test]
fn a_protected_book_is_left_alone() {
    let mut data = NEWER.to_vec();
    let first = u32::from_be_bytes(data[78..82].try_into().unwrap()) as usize;
    data[first + 13] = 2;
    let book = Kindle::open(&data).unwrap();
    assert!(matches!(
        book.check_protection(),
        Err(AppError::Rejected("encrypted", _))
    ));
    assert!(matches!(
        book.to_epub(),
        Err(AppError::Rejected("encrypted", _))
    ));
    // What it says of itself is not.
    assert_eq!(book.title().unwrap(), "Écueils & albatros");
}

#[test]
fn damaged_books_are_refused_without_harm() {
    let read = |data: &[u8]| Kindle::open(data).and_then(|book| book.to_epub());
    for data in [NEWER, OLDER] {
        for len in (0..data.len()).step_by(97) {
            let _ = read(&data[..len]);
        }
    }
    let mut seed = 7u32;
    let mut next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as usize
    };
    for n in 0..300 {
        let mut data = [BOTH, NEWER, OLDER][n % 3].to_vec();
        for _ in 0..4 {
            let at = next() % data.len();
            data[at] = next() as u8;
        }
        let _ = read(&data);
    }
    assert!(Kindle::open(b"PK").is_err());
}
