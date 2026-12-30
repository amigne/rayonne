use std::collections::BTreeMap;
use std::io::Cursor;

use image::{DynamicImage, GrayImage, ImageFormat, Luma, Rgb, RgbImage, Rgba, RgbaImage};

use super::log::{Code, Log};
use super::*;
use crate::test_support::{image, rar, zip};

/// Cleans on a thread where tools can be waited for, as the server does.
async fn run(format: &'static str, data: &[u8]) -> (Outcome, Log) {
    let data = data.to_vec();
    let work = tokio::task::spawn_blocking(move || clean(format, &data));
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
            "META-INF/com.apple.ibooks.display-options.xml",
            "META-INF/container.xml",
            "OEBPS/book.opf",
            "OEBPS/images/alone.jpg",
            "OEBPS/images/cover.jpg",
            "OEBPS/text/1.xhtml",
            "mimetype",
        ]
    );
    assert_eq!(files[PAGE], page);
    assert_eq!(codes(&log, "content"), [Code::RemovedUnused]);
    assert_eq!(codes(&log, "cover.jpg"), [Code::RemovedUnused]);
    let junk = "META-INF/calibre_bookmarks.txt";
    assert_eq!(codes(&log, junk), [Code::RemovedJunk]);
    // The book lists it: a script may use it.
    assert!(codes(&log, "OEBPS/images/alone.jpg").contains(&Code::KeptListed));
    assert!(!codes(&log, "OEBPS/images/cover.jpg").contains(&Code::KeptListed));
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

#[tokio::test]
async fn what_may_be_used_is_kept() {
    let extra = noise(ImageFormat::Jpeg, 1);
    for page in [
        "<html><body><p>a</p><img src='../IMAGES/Extra.JPG'/></body></html>",
        "<html><body><p>a</p><img srcset='../images/extra.jpg 2x'/></body></html>",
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
    let page = "<html><head><link href='../b/style.css' rel='stylesheet'/></head><body>\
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
    let data = book(
        &(item("f", "f.otf", "font/otf") + &item("g", "g.otf", "font/otf")),
        "",
        &[
            page,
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
    let refused = Reason::Refused(Difference::Image, "é".to_string());
    for outcome in [
        || Outcome::Cleaned(b"PK new".to_vec()),
        || Outcome::Unchanged,
        || Outcome::Left(Reason::TooLarge),
    ] {
        let answer = pack(outcome(), log.clone()).unwrap();
        assert_eq!(unpack(answer), Some((outcome(), log.clone())));
    }
    let answer = pack(Outcome::Left(refused), log).unwrap();
    assert_eq!(unpack(answer[..answer.len() - 1].to_vec()), None);
    assert_eq!(unpack(vec![1]), None);
    let (outcome, _) = unpack(answer).unwrap();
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
         <item id='c' href='c.css' media-type='text/css'/></manifest></package>"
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
