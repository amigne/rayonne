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
    for len in (0..NEWER.len()).step_by(97) {
        let _ = read(&NEWER[..len]);
    }
    let mut seed = 7u32;
    let mut next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as usize
    };
    for _ in 0..300 {
        let mut data = BOTH.to_vec();
        for _ in 0..4 {
            let at = next() % data.len();
            data[at] = next() as u8;
        }
        let _ = read(&data);
    }
    assert!(Kindle::open(b"PK").is_err());
}
