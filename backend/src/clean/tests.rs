use std::collections::BTreeMap;
use std::io::Cursor;

use image::{DynamicImage, GrayImage, ImageFormat, Luma, Rgb, RgbImage, Rgba, RgbaImage};

use super::log::{Code, Log};
use super::*;
use crate::test_support::{image, rar, zip};

/// Cleans on a thread where tools can be waited for, as the server does.
async fn run(format: &'static str, data: &[u8]) -> (Outcome, Log) {
    let (outcome, log, _) = run_with(format, data, Kept::default()).await;
    (outcome, log)
}

async fn run_with(format: &'static str, data: &[u8], kept: Kept) -> Cleaning {
    let data = data.to_vec();
    let work = tokio::task::spawn_blocking(move || clean(format, &data, &kept));
    work.await.unwrap()
}

async fn cleaned(format: &'static str, data: &[u8]) -> (BTreeMap<String, Vec<u8>>, Log) {
    let (outcome, log) = run(format, data).await;
    let Outcome::Cleaned(file) = outcome else {
        panic!("{outcome:?} {log:?}")
    };
    assert!(file.len() < data.len());
    // There is nothing left to do.
    let (again, second) = run(format, &file).await;
    assert_eq!(again, Outcome::Unchanged, "{second:?}");
    (unpacked(&file), log)
}

fn unpacked(data: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut zip = open_zip(data).unwrap();
    let names: Vec<String> = entries(&mut zip)
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    let files = names.into_iter().enumerate();
    files
        .map(|(i, name)| (name, read(&mut zip, i).unwrap()))
        .collect()
}

fn codes(log: &Log, file: &str) -> Vec<Code> {
    let decisions = log.decisions.iter().filter(|d| d.file == file);
    decisions.map(|d| d.code).collect()
}

/// An image that a photograph could be: it cannot be compressed much.
fn noise(format: ImageFormat, seed: u32) -> Vec<u8> {
    let mut state = seed.wrapping_mul(2_654_435_769) | 1;
    let pixels = RgbImage::from_fn(90, 70, |_, _| {
        Rgb([0; 3].map(|_: u8| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 24) as u8
        }))
    });
    encoded(&DynamicImage::ImageRgb8(pixels), format)
}

fn encoded(image: &DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, format).unwrap();
    out.into_inner()
}

/// An EPUB from its package document, that lists `items`, and its other files.
fn book(items: &str, head: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
    let container = b"<?xml version='1.0'?><container><rootfiles>\
        <rootfile full-path='OEBPS/book.opf'/></rootfiles></container>";
    let package = format!(
        "<?xml version='1.0' encoding='utf-8'?>\n<package xmlns='http://www.idpf.org/2007/opf'>\n\
         <metadata xmlns:dc='http://purl.org/dc/elements/1.1/'><dc:title>Whales</dc:title>{head}\
         </metadata>\n<manifest>\n  <item id='one' href='text/1.xhtml' \
         media-type='application/xhtml+xml'/>\n  {items}\n</manifest>\n\
         <spine><itemref idref='one'/></spine>\n</package>"
    );
    let mut all: Vec<(&str, &[u8])> = vec![
        ("mimetype", b"application/epub+zip"),
        ("META-INF/container.xml", container),
        ("OEBPS/book.opf", package.as_bytes()),
    ];
    all.extend(files);
    zip(&all)
}

fn item(id: &str, href: &str, kind: &str) -> String {
    format!("<item id='{id}' href='{href}' media-type='{kind}'/>\n  ")
}

const PAGE: &str = "OEBPS/text/1.xhtml";

#[tokio::test]
async fn files_that_nothing_refers_to_are_removed() {
    let cover = noise(ImageFormat::Jpeg, 1);
    let bitmap = noise(ImageFormat::Bmp, 2);
    let page = b"<html><body id='content'><p>Text of whales</p><img src='../images/cover.jpg'/>\
                 </body></html>";
    let items = item("cover", "images/cover.jpg", "image/jpeg")
        + &item("alone", "images/alone.jpg", "image/jpeg");
    let alone = noise(ImageFormat::Jpeg, 3);
    let data = book(
        &items,
        "<meta name='cover' content='cover'/>",
        &[
            ("OEBPS/text/1.xhtml", page),
            ("OEBPS/images/cover.jpg", &cover),
            ("OEBPS/images/alone.jpg", &alone),
            ("content", &bitmap),
            ("cover.jpg", &cover),
            ("META-INF/calibre_bookmarks.txt", b"where someone stopped"),
            (
                "META-INF/com.apple.ibooks.display-options.xml",
                b"<display_options/>",
            ),
            ("__MACOSX/._1.xhtml", b"x"),
            ("OEBPS/.DS_Store", b"x"),
        ],
    );
    let (files, log) = cleaned("EPUB", &data).await;
    let names: Vec<&str> = files.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "META-INF/calibre_bookmarks.txt",
            "META-INF/com.apple.ibooks.display-options.xml",
            "META-INF/container.xml",
            "OEBPS/book.opf",
            "OEBPS/images/cover.jpg",
            "OEBPS/text/1.xhtml",
            "mimetype",
        ]
    );
    assert_eq!(files[PAGE], page);
    assert_eq!(codes(&log, "content"), [Code::RemovedUnused]);
    assert_eq!(codes(&log, "cover.jpg"), [Code::RemovedUnused]);
    assert_eq!(codes(&log, "OEBPS/.DS_Store"), [Code::RemovedJunk]);
    // To be in the list of the files is not enough, and its line goes too.
    assert_eq!(codes(&log, "OEBPS/images/alone.jpg"), [Code::RemovedUnused]);
    let package = String::from_utf8_lossy(&files["OEBPS/book.opf"]);
    assert!(!package.contains("alone") && package.contains("images/cover.jpg"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_document_type_is_no_damage() {
    let page: (&str, &[u8]) = (PAGE, b"<html><body><p>a</p></body></html>");
    let mut files = unpacked(&book("", "", &[page, ("unused", &[7; 3000])]));
    let package = String::from_utf8(files["OEBPS/book.opf"].clone()).unwrap();
    let kind = "<!DOCTYPE package PUBLIC '+//ISBN 0-9673008-1-9//DTD OEB 1.2 Package//EN' 'a.dtd'>";
    let package = package.replacen("<package", &format!("{kind}<package"), 1);
    files.insert("OEBPS/book.opf".to_string(), package.into_bytes());
    let mimetype = files.remove("mimetype").unwrap();
    let mut all: Vec<(&str, &[u8])> = vec![("mimetype", &mimetype)];
    all.extend(files.iter().map(|(name, data)| (&**name, &**data)));
    let (files, _) = cleaned("EPUB", &zip(&all)).await;
    assert!(!files.contains_key("unused"));
}

/// In a page that is XML, a style can write any character as an entity, and its document type can
/// name files.
#[tokio::test]
async fn files_that_entities_name_are_kept() {
    let page = b"<?xml version='1.0'?><!DOCTYPE html [\n\
        <!ENTITY chapter SYSTEM 'part.xml'>\n<!ENTITY note PUBLIC \"-//A//B\" \"note.xml\">]>\
        <html><head><style>p { background: url(&quot;../images/a&amp;b.jpg&quot;) }</style>\
        </head><body><p>a</p>&chapter;&note;</body></html>";
    let picture = noise(ImageFormat::Jpeg, 1);
    let data = book(
        "",
        "",
        &[
            (PAGE, page),
            ("OEBPS/text/part.xml", b"<p>b</p>"),
            ("OEBPS/text/note.xml", b"<p>c</p>"),
            ("OEBPS/images/a&b.jpg", &picture),
            ("OEBPS/images/other.jpg", &noise(ImageFormat::Jpeg, 2)),
        ],
    );
    let (files, log) = cleaned("EPUB", &data).await;
    for name in ["text/part.xml", "text/note.xml", "images/a&b.jpg"] {
        assert!(files.contains_key(&format!("OEBPS/{name}")), "{name}");
    }
    assert_eq!(files[PAGE], page);
    assert_eq!(codes(&log, "OEBPS/images/other.jpg"), [Code::RemovedUnused]);
}

/// Another archive is no text: it does not count as what could name the pages.
#[tokio::test]
async fn an_archive_inside_a_comic_does_not_prevent_its_cleaning() {
    let inside = zip(&[("1.png", &[7; 3000])]);
    let inside = [inside, vec![0xFF; 50 << 20]].concat();
    let data = zip(&[
        ("1.png", &noise(ImageFormat::Png, 1)),
        ("other.cbz", &inside),
        ("Thumbs.db", &[1; 200_000]),
    ]);
    let (files, _) = cleaned("CBZ", &data).await;
    let names: Vec<&str> = files.keys().map(String::as_str).collect();
    assert_eq!(names, ["1.png", "other.cbz"]);
    assert!(files["other.cbz"] == inside);
}

#[tokio::test]
async fn what_may_be_used_is_kept() {
    let extra = noise(ImageFormat::Jpeg, 1);
    for page in [
        "<html><body><p>a</p><img src='../IMAGES/Extra.JPG'/></body></html>",
        "<html><body><p>a</p><img srcset='../images/extra.jpg 2x'/></body></html>",
        "<html><body><p>a</p><img src='..\\images\\extra.jpg'/></body></html>",
        "<html><body><p>a</p><img src='..%5Cimages%5cextra.jpg'/></body></html>",
        "<html><body><p>a</p><img data-late='../images/extra.jpg'/></body></html>",
        "<html><body><p>a</p><script>show('extra.jpg')</script></body></html>",
        "<html><body><p onclick=\"show('extra.jpg')\">a</p></body></html>",
        "<html><head><base href='x'/></head><body><p>a</p><img src='extra.jpg'/></body></html>",
        "<html><head><style>p{background:url(\"../images/extra.jpg\")}</style></head>\
         <body><p>a</p></body></html>",
        "<html><head><style>p{background:url(../images/e\\78 tra.jpg)}</style></head>\
         <body><p>a</p></body></html>",
    ] {
        let files: [(&str, &[u8]); 3] = [
            (PAGE, page.as_bytes()),
            ("OEBPS/images/extra.jpg", &extra),
            ("OEBPS/unused.bin", &[7; 3000]),
        ];
        let (files, _) = cleaned("EPUB", &book("", "", &files)).await;
        assert!(files.contains_key("OEBPS/images/extra.jpg"), "{page}");
        assert!(!files.contains_key("OEBPS/unused.bin"), "{page}");
        assert_eq!(files[PAGE], page.as_bytes());
    }
}

#[tokio::test]
async fn an_address_in_another_encoding_leads_to_its_file() {
    let image = noise(ImageFormat::Jpeg, 1);
    let page = |address: &[u8]| {
        let start = b"<html><body><p>a</p><img src='../images/";
        [start, address, b"'/></body></html>"].concat()
    };
    for address in [&b"%E9t%e9.jpg"[..], b"\xe9t\xe9.jpg", "Été.JPG".as_bytes()] {
        let page = page(address);
        let files: [(&str, &[u8]); 3] = [
            (PAGE, &page),
            ("OEBPS/images/été.jpg", &image),
            ("OEBPS/images/hiver.jpg", &image),
        ];
        let (files, _) = cleaned("EPUB", &book("", "", &files)).await;
        assert!(files.contains_key("OEBPS/images/été.jpg"), "{address:?}");
        assert!(!files.contains_key("OEBPS/images/hiver.jpg"));
        assert_eq!(files[PAGE], page);
    }
}

#[tokio::test]
async fn copies_become_one_file() {
    let whale = noise(ImageFormat::Jpeg, 1);
    let page = "<html><head><link href='../b/style.css' rel='stylesheet'/>\
        <link href='../a/style.css'/><link href='../c/other.css'/></head><body>\
        <p style='background: url(\"../images/two%20b.jpg\")'>Text</p>\
        <img alt='two b.jpg' src='../images/one.jpg'/><img src='../images/two%20b.jpg#x'/>\
        <svg xmlns:xlink='x'><image xlink:href='../images/two%20b.jpg'/></svg></body></html>";
    let style = b"p { color: red; margin: 0 }";
    let css = b"p { background: url( '../images/two b.jpg' ) } q { background: url(one.jpg) }";
    let items = item("a", "images/one.jpg", "image/jpeg")
        + &item("b", "images/two%20b.jpg", "image/jpeg")
        + &item("c", "a/style.css", "text/css")
        + &item("d", "b/style.css", "text/css")
        + &item("e", "c/other.css", "text/css");
    let data = book(
        &items,
        "<meta name='cover' content='b'/>",
        &[
            (PAGE, page.as_bytes()),
            ("OEBPS/images/one.jpg", &whale),
            ("OEBPS/images/two b.jpg", &whale),
            ("OEBPS/a/style.css", style),
            ("OEBPS/b/style.css", style),
            ("OEBPS/c/other.css", css),
        ],
    );
    let (files, log) = cleaned("EPUB", &data).await;
    // The cover stays.
    assert!(!files.contains_key("OEBPS/images/one.jpg"));
    assert!(!files.contains_key("OEBPS/b/style.css"));
    assert_eq!(codes(&log, "OEBPS/images/one.jpg")[0], Code::Merged);
    let expected = page
        .replace("../b/style.css", "../a/style.css")
        .replace("../images/one.jpg", "../images/two%20b.jpg");
    assert_eq!(files[PAGE], expected.as_bytes());
    // What was wrong stays so.
    assert_eq!(files["OEBPS/c/other.css"], css);
    let package = String::from_utf8(files["OEBPS/book.opf"].clone()).unwrap();
    assert!(!package.contains("one.jpg") && !package.contains("b/style.css"));
    assert!(package.contains("<item id='b' href='images/two%20b.jpg'"));
}

#[tokio::test]
async fn copies_that_are_not_the_same_for_the_book_stay_apart() {
    let whale = noise(ImageFormat::Jpeg, 1);
    let css = b"p { background: url(back.jpg) }";
    let plain = "<html><body><p>a</p><img src='../a/w.jpg'/><img src='../b/w.jpg'/></body></html>";
    let pictures = item("a", "a/w.jpg", "image/jpeg") + &item("b", "b/w.jpg", "image/jpeg");
    let named = "<html><body><p>a</p><script>1</script><img src='../a/w.jpg'/>\
                 <img src='../b/w.jpg'/></body></html>";
    let loose = plain.replace("../b/w.jpg'", "../b/w.jpg?1'");
    let role = format!("{pictures}<item id='c' href='x' fallback='b' media-type='x'/>");
    let first = format!("{role}<item id='d' href='y' fallback='a' media-type='x'/>");
    for (items, page, code) in [
        (&pictures, named, Code::CopyScript),
        (&pictures, loose.as_str(), Code::CopyReference),
        (&first, plain, Code::CopyRole),
    ] {
        let files: [(&str, &[u8]); 4] = [
            (PAGE, page.as_bytes()),
            ("OEBPS/a/w.jpg", &whale),
            ("OEBPS/b/w.jpg", &whale),
            ("unused", &[7; 3000]),
        ];
        let (files, log) = cleaned("EPUB", &book(items, "", &files)).await;
        assert!(files.contains_key("OEBPS/a/w.jpg") && files.contains_key("OEBPS/b/w.jpg"));
        assert!(codes(&log, "OEBPS/b/w.jpg").contains(&code), "{log:?}");
    }
    let other = noise(ImageFormat::Jpeg, 2);
    let sheets = item("a", "a/s.css", "text/css") + &item("b", "b/s.css", "text/css");
    let page = "<html><head><link href='../a/s.css'/><link href='../b/s.css'/></head>\
                <body><p>a</p></body></html>";
    let data = book(
        &sheets,
        "",
        &[
            (PAGE, page.as_bytes()),
            ("OEBPS/a/s.css", css),
            ("OEBPS/b/s.css", css),
            ("OEBPS/a/back.jpg", &whale),
            ("OEBPS/b/back.jpg", &other),
            ("unused", &[7; 3000]),
        ],
    );
    let (files, log) = cleaned("EPUB", &data).await;
    assert!(files.contains_key("OEBPS/b/s.css"));
    assert_eq!(codes(&log, "OEBPS/b/s.css"), [Code::CopyRelative]);
}

#[tokio::test]
async fn bitmaps_become_png_images() {
    let bitmap = image(ImageFormat::Bmp, 300, 200);
    let page = "<html><body><p>a</p><img src='../images/a.bmp'/><img src='../images/b.bmp'/>\
                <img src='../images/a.png'/></body></html>";
    let items = item("a", "images/a.bmp", "image/bmp")
        + &item("b", "images/b.bmp", "image/bmp")
        + &item("c", "images/a.png", "image/png");
    let png = image(ImageFormat::Png, 50, 50);
    let data = book(
        &items,
        "",
        &[
            (PAGE, page.as_bytes()),
            ("OEBPS/images/a.bmp", &bitmap),
            ("OEBPS/images/b.bmp", &bitmap),
            ("OEBPS/images/a.png", &png),
        ],
    );
    let (files, log) = cleaned("EPUB", &data).await;
    assert_eq!(codes(&log, "OEBPS/images/a.bmp"), [Code::Converted]);
    let new = &files["OEBPS/images/a-1.png"];
    assert!(images::same(&bitmap, new) && images::kind(new) == Some(images::Kind::Png));
    assert!(images::same(&png, &files["OEBPS/images/a.png"]));
    let expected = page.replace("a.bmp", "a-1.png").replace("b.bmp", "a-1.png");
    assert_eq!(files[PAGE], expected.as_bytes());
    let package = String::from_utf8(files["OEBPS/book.opf"].clone()).unwrap();
    assert!(package.contains("<item id='a' href='images/a-1.png' media-type='image/png'/>"));
    assert!(!package.contains("bmp"));
}

#[tokio::test]
async fn pictures_can_be_chapters() {
    let picture = image(ImageFormat::Png, 200, 100);
    let items = item("p", "p.png", "image/png");
    let page = b"<html><body><p>Text</p></body></html>";
    let data = book(&items, "", &[(PAGE, page), ("OEBPS/p.png", &picture)]);
    let mut files = unpacked(&data);
    let package = String::from_utf8(files["OEBPS/book.opf"].clone()).unwrap();
    let package = package.replace("</spine>", "<itemref idref='p'/></spine>");
    files.insert("OEBPS/book.opf".to_string(), package.into_bytes());
    let files: Vec<(&str, &[u8])> = files.iter().map(|(n, c)| (n.as_str(), &c[..])).collect();
    let data = zip(&files);
    assert_eq!(crate::text::epub(&data).unwrap().len(), 1);
    let (files, _) = cleaned("EPUB", &data).await;
    assert!(images::same(&files["OEBPS/p.png"], &picture));
}

#[tokio::test]
async fn images_keep_all_their_pixels() {
    let pixels = |x: u32, y: u32| (x * 7 + y * 3) as u8;
    let clear = RgbaImage::from_fn(80, 60, |x, y| Rgba([pixels(x, y), 9, 200, (x * 3) as u8]));
    let grey = GrayImage::from_fn(80, 60, |x, y| Luma([pixels(x, y) / 9 * 9]));
    let deep = image::ImageBuffer::from_fn(80, 60, |x, y| Rgb([(x * 700) as u16, 5, y as u16]));
    let photo = noise(ImageFormat::Jpeg, 5);
    for (name, data) in [
        (
            "1.png",
            encoded(&DynamicImage::ImageRgba8(clear), ImageFormat::Png),
        ),
        (
            "2.png",
            encoded(&DynamicImage::ImageLuma8(grey.clone()), ImageFormat::Png),
        ),
        (
            "3.png",
            encoded(&DynamicImage::ImageRgb16(deep), ImageFormat::Png),
        ),
        ("4.jpg", photo),
        (
            "5.jpg",
            encoded(&DynamicImage::ImageLuma8(grey), ImageFormat::Jpeg),
        ),
    ] {
        let work = tokio::task::spawn_blocking(move || {
            let stored = images::packed(&data);
            (images::smaller(&data, stored, true), data)
        });
        let (result, data) = work.await.unwrap();
        match result {
            images::Smaller::Same(new) | images::Smaller::Png(new) => {
                assert!(images::packed(&new) < images::packed(&data), "{name}");
                assert!(images::same(&data, &new), "{name}");
            }
            images::Smaller::No(code) => {
                assert_eq!(code, Code::ImageNotSmaller, "{name}");
            }
        }
    }
}

#[test]
fn a_changed_pixel_is_noticed() {
    let picture = RgbImage::from_fn(40, 30, |x, y| Rgb([x as u8, y as u8, 3]));
    let mut other = picture.clone();
    other.put_pixel(39, 29, Rgb([39, 29, 4]));
    let png = |image: RgbImage| encoded(&DynamicImage::ImageRgb8(image), ImageFormat::Png);
    let bitmap = encoded(&DynamicImage::ImageRgb8(picture.clone()), ImageFormat::Bmp);
    assert!(images::same(&png(picture.clone()), &bitmap));
    assert!(!images::same(&png(other), &bitmap));
    let opaque = DynamicImage::ImageRgb8(picture).to_rgba8();
    assert!(images::same(
        &encoded(&opaque.clone().into(), ImageFormat::Png),
        &bitmap
    ));
    let mut clear = opaque;
    clear.get_pixel_mut(0, 0).0[3] = 254;
    assert!(!images::same(
        &encoded(&clear.into(), ImageFormat::Png),
        &bitmap
    ));
}

#[tokio::test]
async fn protected_signed_and_damaged_files_are_left_alone() {
    let page: (&str, &[u8]) = (PAGE, b"<html><body><p>a</p></body></html>");
    let unused: (&str, &[u8]) = ("unused", &[7; 3000]);
    let encryption = |algorithm: &str| {
        format!(
            "<encryption><enc:EncryptedData xmlns:enc='x'><enc:EncryptionMethod \
             Algorithm='{algorithm}'/><enc:CipherData><enc:CipherReference \
             URI='OEBPS/f.otf'/></enc:CipherData></enc:EncryptedData></encryption>"
        )
    };
    let drm = encryption("http://www.w3.org/2001/04/xmlenc#aes128-cbc");
    for (file, reason) in [
        (
            ("META-INF/signatures.xml", &b"<signatures/>"[..]),
            Reason::Signed,
        ),
        (("META-INF/rights.xml", b"<rights/>"), Reason::Protected),
        (
            ("META-INF/encryption.xml", drm.as_bytes()),
            Reason::Protected,
        ),
        (("META-INF/encryption.xml", b"\xFF"), Reason::Protected),
    ] {
        let (outcome, _) = run("EPUB", &book("", "", &[page, unused, file])).await;
        assert_eq!(outcome, Outcome::Left(reason));
    }

    // Fonts that are only disguised.
    let fonts = encryption("http://www.idpf.org/2008/embedding");
    let font: &[u8] = &[9; 2000];
    let styled = b"<html><head><style>@font-face { src: url(../g.otf) }</style></head>\
                   <body><p>a</p></body></html>";
    let data = book(
        &(item("f", "f.otf", "font/otf") + &item("g", "g.otf", "font/otf")),
        "",
        &[
            (PAGE, styled),
            unused,
            ("META-INF/encryption.xml", fonts.as_bytes()),
            ("OEBPS/f.otf", font),
            ("OEBPS/g.otf", font),
        ],
    );
    let (files, log) = cleaned("EPUB", &data).await;
    assert_eq!(files["OEBPS/f.otf"], font);
    assert!(files.contains_key("OEBPS/g.otf") && !files.contains_key("unused"));
    assert!(codes(&log, "OEBPS/f.otf").contains(&Code::KeptProtected));

    let good = book("", "", &[page, unused]);
    let mut broken = good.clone();
    let at = good.windows(8).position(|w| w == b"<p>a</p>").unwrap();
    broken[at + 3] = b'b';
    for data in [&broken[..], b"PK\x03\x04 nothing", &good[..good.len() / 2]] {
        let (outcome, _) = run("EPUB", data).await;
        assert_eq!(outcome, Outcome::Left(Reason::Damaged));
    }
    for (format, data) in [("PDF", &b"%PDF-1.4"[..]), ("CBR", &rar(&[("1.jpg", b"x")]))] {
        assert_eq!(run(format, data).await.0, Outcome::Left(Reason::Format));
    }
}

#[test]
fn the_result_goes_from_one_process_to_the_other() {
    let mut log = Log::default();
    log.add(Code::Converted, "1.bmp", Some("1.png"), Some((9, 5)));
    let hidden = || {
        vec![Hidden {
            index: 3,
            name: "a.epub".to_string(),
            packed: 9,
            stays: false,
        }]
    };
    let refused = Reason::Refused(Difference::Image, "é".to_string());
    for outcome in [
        || Outcome::Cleaned(b"PK new".to_vec()),
        || Outcome::Unchanged,
        || Outcome::Left(Reason::TooLarge),
    ] {
        let answer = pack((outcome(), log.clone(), hidden())).unwrap();
        assert_eq!(unpack(answer), Some((outcome(), log.clone(), hidden())));
    }
    let answer = pack((Outcome::Left(refused), log, Vec::new())).unwrap();
    assert_eq!(unpack(answer[..answer.len() - 1].to_vec()), None);
    assert_eq!(unpack(vec![1]), None);
    let (outcome, ..) = unpack(answer).unwrap();
    assert!(matches!(outcome, Outcome::Left(Reason::Refused(Difference::Image, f)) if f == "é"));
}

#[tokio::test]
async fn frames_without_an_animation_are_left() {
    // The size of the frame is that of thousands of computers.
    let page = image(ImageFormat::Png, 90, 70);
    let mut frame = b"fcTL".to_vec();
    for number in [0u32, 1 << 30, 1 << 24, 0, 0, 0, 0] {
        frame.extend(number.to_be_bytes());
    }
    frame.truncate(4 + 26);
    let mut crc = flate2::Crc::new();
    crc.update(&frame);
    let chunk = [&26u32.to_be_bytes()[..], &frame, &crc.sum().to_be_bytes()].concat();
    let end = page.len() - 12;
    let page = [&page[..end], &chunk, &page[end..]].concat();
    let (_, log) = run("CBZ", &zip(&[("1.png", &page)])).await;
    assert_eq!(codes(&log, "1.png"), [Code::ImageFormat]);
}

#[test]
fn new_images_are_kept_within_a_limit() {
    let mut plan = Plan::default();
    let mut add = |index| plan.write_image(index, format!("{index}.png"), vec![0; 200 << 20]);
    assert_eq!((add(0), add(1)), (Ok(()), Ok(())));
    assert_eq!(add(2), Err(Reason::TooLarge));
}

#[tokio::test]
async fn files_that_share_their_content_are_left() {
    let page = noise(ImageFormat::Bmp, 3);
    let archive = |copies: usize| {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("0.bmp", options).unwrap();
        zip.write_all(&page).unwrap();
        for i in 1..=copies {
            zip.shallow_copy_file("0.bmp", &format!("{i}.bmp")).unwrap();
        }
        zip.finish().unwrap().into_inner()
    };
    assert!(matches!(
        run("CBZ", &archive(0)).await.0,
        Outcome::Cleaned(_)
    ));
    assert_eq!(
        run("CBZ", &archive(30)).await.0,
        Outcome::Left(Reason::Damaged)
    );
}

#[tokio::test]
async fn small_files_that_need_much_memory_are_left() {
    let texts = vec![b'x'; 80 << 20];
    let page = image(ImageFormat::Png, 200, 200);
    let comic = zip(&[("1.png", &page), ("a.txt", &texts), ("b.txt", &texts)]);
    assert_eq!(run("CBZ", &comic).await.0, Outcome::Left(Reason::TooLarge));

    let tags = "<a".repeat(5_000_000);
    let container = b"<container><rootfiles><rootfile full-path='p.opf'/></rootfiles></container>";
    let book = zip(&[
        ("META-INF/container.xml", &container[..]),
        ("p.opf", b"<package/>"),
        ("a.xhtml", tags.as_bytes()),
    ]);
    assert_eq!(run("EPUB", &book).await.0, Outcome::Left(Reason::TooLarge));

    // References that are not in tags, and a list of protected files.
    let quotes = "'.'".repeat(3_000_000);
    let images = format!("<img srcset='{}'/>", "a,".repeat(3_000_000));
    let styles = format!("<style>{}</style>", "'.'".repeat(900_000)).repeat(4);
    for (name, text) in [
        ("a.css", &quotes),
        ("b.xhtml", &styles),
        ("a.xhtml", &images),
        ("META-INF/encryption.xml", &tags),
    ] {
        let book = zip(&[
            ("META-INF/container.xml", &container[..]),
            ("p.opf", b"<package/>"),
            (name, text.as_bytes()),
        ]);
        let left = run("EPUB", &book).await.0;
        assert_eq!(left, Outcome::Left(Reason::TooLarge), "{name}");
    }

    // A copy whose other name is long, named many times.
    let long = format!("{}.png", "n".repeat(60_000));
    let picture = crate::test_support::image(ImageFormat::Png, 8, 8);
    let package = format!(
        "<package><manifest><item id='a' href='{long}' media-type='image/png'/>\
         <item id='b' href='b.png' media-type='image/png'/>\
         <item id='c' href='c.css' media-type='text/css'/></manifest>\
         <spine><itemref idref='a'/><itemref idref='c'/></spine></package>"
    );
    let book = zip(&[
        ("META-INF/container.xml", &container[..]),
        ("p.opf", package.as_bytes()),
        (&long, &picture),
        ("b.png", &picture),
        ("c.css", "url(b.png)".repeat(100_000).as_bytes()),
    ]);
    assert_eq!(run("EPUB", &book).await.0, Outcome::Left(Reason::TooLarge));

    // One address leads to all these.
    let mut book = vec![
        ("META-INF/container.xml", &container[..]),
        ("p.opf", b"<package/>"),
    ];
    book.extend(["page", "Page", "pAge", "paGe", "pagE"].map(|name| (name, &b"text"[..])));
    let left = run("EPUB", &zip(&book)).await.0;
    assert_eq!(left, Outcome::Left(Reason::TooLarge));
}

#[tokio::test]
async fn comics_keep_their_pages() {
    let (one, two) = (
        noise(ImageFormat::Png, 1),
        image(ImageFormat::Png, 200, 200),
    );
    let info = b"<ComicInfo><Title>T</Title></ComicInfo>";
    let data = zip(&[
        ("p10.png", &two),
        ("p2.png", &one),
        // A repeated page is part of the content.
        ("p3.png", &one),
        ("p4.bmp", &image(ImageFormat::Bmp, 90, 90)),
        ("p11.bmp", &image(ImageFormat::Bmp, 100, 90)),
        ("ComicInfo.xml", info),
        ("notes.txt", b"kept"),
        ("Thumbs.db", &[1; 2000]),
        ("__MACOSX/._p2.png", b"x"),
    ]);
    let (files, log) = cleaned("CBZ", &data).await;
    let names: Vec<&str> = files.keys().map(String::as_str).collect();
    // Readers who stopped on the third page would be elsewhere with one before it.
    let expected = [
        "ComicInfo.xml",
        "notes.txt",
        "p10.png",
        "p11.png",
        "p2.png",
        "p3.png",
        "p4.bmp",
    ];
    assert_eq!(names, expected);
    assert_eq!(files["ComicInfo.xml"], info);
    assert!(images::same(&files["p2.png"], &one) && images::same(&files["p10.png"], &two));
    assert_eq!(codes(&log, "p4.bmp"), [Code::ImageOrder]);
    assert_eq!(codes(&log, "Thumbs.db"), [Code::RemovedJunk]);
}

#[tokio::test]
async fn listed_files_stay_when_something_may_need_them() {
    let page = |more: &str| format!("<html><body><p>Text of whales</p>{more}</body></html>");
    let image = noise(ImageFormat::Jpeg, 1);
    let extra = item("extra", "extra.jpg", "image/jpeg");
    // What the package says of it, what the page holds, and the code in the log.
    let cases = [
        (extra.clone(), "", "", Some(Code::RemovedUnused)),
        (extra.clone(), "", "<img src='../extra.jpg'/>", None),
        (extra.clone(), "<meta refines='#extra'>x</meta>", "", None),
        (extra.replace("id='extra'", "id='Cover'"), "", "", None),
        (
            extra.replace("/>", " properties='cover-image'/>"),
            "",
            "",
            None,
        ),
        (
            extra.replace("/>", " properties='svg'/>"),
            "",
            "",
            Some(Code::RemovedUnused),
        ),
        (
            extra.replace("/>", " properties='data-nav'/>"),
            "",
            "",
            Some(Code::KeptListed),
        ),
        // An address among other things.
        (
            extra.clone(),
            "",
            "<svg><rect mask='url(../extra.jpg#a)'/></svg>",
            Some(Code::KeptNamed),
        ),
        (
            extra.clone(),
            "",
            "<object><param name='FlashVars' value='a=1&amp;src=../extra.jpg'/></object>",
            Some(Code::KeptNamed),
        ),
        (
            extra.replace("/>", " unusual='x'/>"),
            "",
            "",
            Some(Code::KeptListed),
        ),
        (
            extra.replace("extra.jpg", "EXTRA.jpg"),
            "",
            "",
            Some(Code::KeptListed),
        ),
        (
            extra.clone(),
            "",
            "<script>show('ex' + 'tra.jpg')</script>",
            Some(Code::KeptScript),
        ),
        // Another listed page has the script, and nothing leads to it either.
        (
            extra.clone() + &item("s", "s.js", "text/javascript"),
            "",
            "",
            Some(Code::KeptScript),
        ),
    ];
    for (items, head, more, code) in cases {
        let page = page(more);
        let data = book(
            &items,
            head,
            &[
                (PAGE, page.as_bytes()),
                ("OEBPS/extra.jpg", &image),
                ("OEBPS/s.js", b"start()"),
                ("unused", &[7; 3000]),
            ],
        );
        let (files, log) = cleaned("EPUB", &data).await;
        let is_kept = code != Some(Code::RemovedUnused);
        assert_eq!(files.contains_key("OEBPS/extra.jpg"), is_kept, "{items}");
        let found = codes(&log, "OEBPS/extra.jpg");
        assert!(code.is_none_or(|c| found.contains(&c)), "{items} {found:?}");
        let said = [Code::KeptListed, Code::KeptScript, Code::RemovedUnused];
        assert!(
            code.is_some() || !found.iter().any(|c| said.contains(c)),
            "{items} {found:?}"
        );
    }
}

#[tokio::test]
async fn unusual_packages_keep_their_table_of_contents_and_images() {
    let image = noise(ImageFormat::Jpeg, 1);
    let page = "<html><body><p>Text of whales</p><img src='../w.jpg'/></body></html>";
    // In UTF-16, without saying so. In UTF-8, the bytes of its accents would be wrong.
    let page = page.replace("Text", "Été");
    let page: Vec<u8> = page.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let items = item("w", "w.jpg", "image/jpeg") + &item("n", "toc.ncx", "text/xml");
    let files: [(&str, &[u8]); 4] = [
        (PAGE, &page),
        ("OEBPS/w.jpg", &image),
        ("OEBPS/toc.ncx", b"<ncx/>"),
        ("unused", &[7; 3000]),
    ];
    let (outcome, log) = run("EPUB", &book(&items, "", &files)).await;
    for name in ["OEBPS/w.jpg", "OEBPS/toc.ncx"] {
        assert!(!codes(&log, name).contains(&Code::RemovedUnused), "{log:?}");
    }
    if let Outcome::Cleaned(file) = outcome {
        let files = unpacked(&file);
        assert!(files.contains_key("OEBPS/w.jpg") && files.contains_key("OEBPS/toc.ncx"));
    }
}

#[tokio::test]
async fn a_text_with_a_null_is_still_read() {
    let image = noise(ImageFormat::Jpeg, 1);
    let page = b"<html><head><link rel='stylesheet' href='../s.css'/></head><body>a</body></html>";
    for style in [
        "p { background: url(w.jpg) }\0".to_string(),
        format!("p {{ background: url(w.jpg) }}{}", "\0".repeat(5000)),
    ] {
        let items = item("w", "w.jpg", "image/jpeg") + &item("s", "s.css", "text/css");
        let files: [(&str, &[u8]); 4] = [
            (PAGE, page),
            ("OEBPS/w.jpg", &image),
            ("OEBPS/s.css", style.as_bytes()),
            ("OEBPS/unused.bin", &[7; 3000]),
        ];
        let (files, _) = cleaned("EPUB", &book(&items, "", &files)).await;
        assert!(files.contains_key("OEBPS/w.jpg"));
    }
}

#[tokio::test]
async fn names_in_an_old_encoding_are_not_written_again() {
    let page = image(ImageFormat::Png, 200, 200);
    let mut data = zip(&[
        ("XXXX_1.png", &page),
        ("XXXX_2.png", &page),
        ("Thumbs.db", b"a"),
    ]);
    // Two Japanese letters in Shift-JIS.
    for i in 0..data.len() - 4 {
        if &data[i..i + 4] == b"XXXX" {
            data[i..i + 4].copy_from_slice(b"\x91\xe6\x98\x62");
        }
    }
    let (outcome, _) = run("CBZ", &data).await;
    assert_eq!(outcome, Outcome::Left(Reason::Names));
}

#[tokio::test]
async fn names_in_utf_8_are_all_marked_so() {
    // The first page is written again. The second one, already as small as it can be, is copied.
    let small = noise(ImageFormat::Jpeg, 1);
    let mut data = zip(&[
        ("\u{c9}t\u{e9}/1.bmp", &image(ImageFormat::Bmp, 200, 200)),
        ("\u{c9}t\u{e9}/2.jpg", &small),
        ("Thumbs.db", b"a"),
    ]);
    // As programs that do not say it: the flag is 8 bytes after the start of an entry in the
    // list, and 6 after that of a file.
    let marks = |data: &[u8]| -> Vec<usize> {
        let starts = |i: &usize| match &data[*i..*i + 4] {
            b"PK\x01\x02" => Some(i + 9),
            b"PK\x03\x04" => Some(i + 7),
            _ => None,
        };
        (0..data.len() - 4).filter_map(|i| starts(&i)).collect()
    };
    for mark in marks(&data) {
        data[mark] &= !8;
    }
    let (outcome, _) = run("CBZ", &data).await;
    let Outcome::Cleaned(file) = outcome else {
        panic!("{outcome:?}")
    };
    let marks = marks(&file);
    assert_eq!(marks.len(), 4);
    assert!(marks.iter().all(|mark| file[*mark] & 8 != 0));
}

#[tokio::test]
async fn a_comic_keeps_its_comment() {
    let page = image(ImageFormat::Png, 200, 200);
    let mut data = zip(&[("1.png", &page), ("Thumbs.db", b"a")]);
    // At the end, after its length.
    let end = data.len();
    data[end - 2..].copy_from_slice(&9u16.to_le_bytes());
    data.extend(b"ComicInfo");
    let (outcome, _) = run("CBZ", &data).await;
    let Outcome::Cleaned(file) = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(open_zip(&file[..]).unwrap().comment(), b"ComicInfo");
}

#[tokio::test]
async fn files_that_only_need_each_other_are_removed() {
    let (one, two) = (noise(ImageFormat::Jpeg, 1), noise(ImageFormat::Jpeg, 2));
    // The page of the book has a fallback; those that nothing opens have one too.
    let items = "<item id='a' href='a.xhtml' media-type='application/xhtml+xml' fallback='b'/>\
                 <item id='b' href='b.xhtml' media-type='application/xhtml+xml' fallback='a'/>\
                 <item id='c' href='c.pdf' media-type='application/pdf' fallback='d'/>\
                 <item id='d' href='d.jpg' media-type='image/jpeg'/>\
                 <item id='e' href='e.jpg' media-type='image/jpeg'></item>\
                 <item id='ncx' href='toc.ncx' media-type='application/x-dtbncx+xml'/>";
    let ncx = b"<ncx><navMap><navPoint><navLabel><text>One</text></navLabel>\
                <content src='text/1.xhtml'/></navPoint></navMap></ncx>";
    let data = book(
        items,
        "",
        &[
            (
                PAGE,
                b"<html><body><p>a</p><a href='../c.pdf'>b</a></body></html>",
            ),
            (
                "OEBPS/a.xhtml",
                b"<html><body><a href='b.xhtml'>b</a></body></html>",
            ),
            (
                "OEBPS/b.xhtml",
                b"<html><body><img src='e.jpg'/></body></html>",
            ),
            ("OEBPS/c.pdf", b"%PDF-1.4"),
            ("OEBPS/d.jpg", &one),
            ("OEBPS/e.jpg", &two),
            ("OEBPS/toc.ncx", ncx),
        ],
    );
    let (files, _) = cleaned("EPUB", &data).await;
    let names: Vec<&str> = files.keys().map(String::as_str).collect();
    let expected = [
        "META-INF/container.xml",
        "OEBPS/book.opf",
        "OEBPS/c.pdf",
        "OEBPS/d.jpg",
        PAGE,
        "OEBPS/toc.ncx",
        "mimetype",
    ];
    assert_eq!(names, expected);
    let package = String::from_utf8_lossy(&files["OEBPS/book.opf"]);
    assert!(
        !package.contains("</item>") && !package.contains("e.jpg"),
        "{package}"
    );
    let package = crate::xml::parse_lenient(&package).unwrap();
    let items = package
        .descendants()
        .filter(|n| n.has_tag_name("item") || n.tag_name().name() == "item");
    assert_eq!(items.count(), 4);
}

/// The other books in a file: where they are, and whether they stay.
fn found(hidden: &[Hidden]) -> Vec<(&str, bool)> {
    hidden.iter().map(|h| (&*h.name, h.stays)).collect()
}

#[tokio::test]
async fn other_books_leave_the_file_with_their_line() {
    let page = b"<html><body><p>Text of whales</p><a href='linked.bin'>More</a></body></html>";
    let inner = |title: &str| book("", title, &[(PAGE, title.as_bytes())]);
    let (listed, alone, linked) = (inner("One"), inner("Two"), inner("Three"));
    let useless = noise(ImageFormat::Bmp, 1);
    let items = item("other", "other%20one.epub", "application/epub+zip")
        + &item("linked", "text/linked.bin", "application/octet-stream");
    let data = book(
        &items,
        "",
        &[
            (PAGE, page),
            ("OEBPS/other one.epub", &listed),
            // Whatever their name.
            ("forgotten.dat", &alone),
            ("OEBPS/text/linked.bin", &linked),
            ("useless.epub", &useless),
        ],
    );
    let (outcome, log, hidden) = run_with("EPUB", &data, Kept::default()).await;
    let Outcome::Cleaned(file) = outcome else {
        panic!("{outcome:?}")
    };
    let expected = [
        ("OEBPS/other one.epub", false),
        ("forgotten.dat", false),
        ("OEBPS/text/linked.bin", true),
    ];
    assert_eq!(found(&hidden), expected);
    assert_eq!(super::hidden(&data, hidden[0].index).unwrap(), listed);
    // What becomes of them is only known once they are in the library.
    assert_eq!(codes(&log, "forgotten.dat"), []);
    assert_eq!(codes(&log, "useless.epub"), [Code::RemovedUnused]);
    let files = unpacked(&file);
    assert_eq!(files["OEBPS/text/linked.bin"], linked);
    assert!(!files.contains_key("OEBPS/other one.epub") && !files.contains_key("forgotten.dat"));
    let package = String::from_utf8_lossy(&files["OEBPS/book.opf"]);
    assert!(!package.contains("other"), "{package}");
    assert!(package.contains("text/linked.bin") && package.contains("text/1.xhtml"));
    // Nothing more the second time.
    let (outcome, _, hidden) = run_with("EPUB", &file, Kept::default()).await;
    assert_eq!(outcome, Outcome::Unchanged);
    assert_eq!(found(&hidden), [("OEBPS/text/linked.bin", true)]);

    // Those that must stay do.
    for kept in [
        Kept {
            all: true,
            ..Default::default()
        },
        Kept {
            some: (0..9).collect(),
            ..Default::default()
        },
    ] {
        let (outcome, _, hidden) = run_with("EPUB", &data, kept).await;
        assert!(hidden.iter().all(|h| h.stays) && hidden.len() == 3);
        let Outcome::Cleaned(file) = outcome else {
            panic!("{outcome:?}")
        };
        let files = unpacked(&file);
        assert_eq!(files["OEBPS/other one.epub"], listed);
        assert_eq!(files["forgotten.dat"], alone);
    }
}

#[test]
fn an_epub_is_known_by_its_content() {
    let whole = book("", "", &[(PAGE, b"x")]);
    assert!(is_epub(&whole));
    // Its end is missing: it is no useless file all the same.
    assert!(is_epub(&whole[..whole.len() / 2]));
    let container: &[(&str, &[u8])] = &[("META-INF/container.xml", b"<container/>")];
    assert!(is_epub(&zip(container)));
    let late: &[(&str, &[u8])] = &[("a", b"b"), ("mimetype", b"application/epub+zip\n")];
    assert!(is_epub(&zip(late)));
    assert!(!is_epub(&zip(&[(
        "a.txt",
        b"mimetypeapplication/epub+zip"
    )])));
    assert!(!is_epub(b"PK") && !is_epub(b"mimetypeapplication/epub+zip"));
}

#[tokio::test]
async fn the_check_refuses_another_book() {
    let whale = noise(ImageFormat::Jpeg, 1);
    let page = |text: &str| format!("<html><body>{text}<img src='../w.jpg'/></body></html>");
    let items = item("w", "w.jpg", "image/jpeg");
    let made = |text: &str, image: &[u8]| {
        book(
            &items,
            "",
            &[(PAGE, page(text).as_bytes()), ("OEBPS/w.jpg", image)],
        )
    };
    let old = made("<p>Whales</p>", &whale);
    let names: Vec<String> = unpacked(&old).into_keys().collect();
    let same: HashMap<_, _> = names.iter().map(|n| (n.clone(), Some(n.clone()))).collect();
    assert!(verify::check("EPUB", &old, &old, &same).is_ok());
    for new in [
        made("<p>Sharks</p>", &whale),
        made("<p id='x'>Whales</p>", &whale),
        made("<p>Whales</p>", &noise(ImageFormat::Jpeg, 2)),
        made("<p>Whales</p>", b"x"),
        book(&items, "", &[(PAGE, page("<p>Whales</p>").as_bytes())]),
        book(
            "",
            "",
            &[
                (PAGE, page("<p>Whales</p>").as_bytes()),
                ("OEBPS/w.jpg", &whale),
            ],
        ),
    ] {
        assert!(verify::check("EPUB", &old, &new, &same).is_err());
    }
    // What a page shows cannot be left out.
    let without = book(&items, "", &[(PAGE, page("<p>Whales</p>").as_bytes())]);
    let mut gone = same.clone();
    gone.insert("OEBPS/w.jpg".to_string(), None);
    let problem = verify::check("EPUB", &old, &without, &gone).unwrap_err();
    assert_eq!(problem, (Difference::Reference, "OEBPS/w.jpg".to_string()));
}

#[tokio::test]
async fn the_check_refuses_other_pages() {
    let (one, two) = (noise(ImageFormat::Png, 1), noise(ImageFormat::Png, 2));
    let old = zip(&[("1.png", &one), ("2.png", &two)]);
    let to = |a: &str, b: &str| -> HashMap<String, Option<String>> {
        let name = |name: &str| Some(name.to_string());
        HashMap::from([
            ("1.png".to_string(), name(a)),
            ("2.png".to_string(), name(b)),
        ])
    };
    assert!(verify::check("CBZ", &old, &old, &to("1.png", "2.png")).is_ok());
    // Each image is there, but not in its place.
    let turned = zip(&[("2.png", &one), ("1.png", &two)]);
    assert!(verify::check("CBZ", &old, &turned, &to("2.png", "1.png")).is_err());
    assert!(verify::check("CBZ", &old, &turned, &to("1.png", "2.png")).is_err());
}
