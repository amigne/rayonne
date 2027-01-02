//! These tests need `qpdf` too.

use axum::http::StatusCode;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::copies::Copier;
use super::job::Reader;
use crate::clean::job::Cleaner;
use crate::indexer::Indexer;
use crate::poppler;
use crate::test_support::{mixed_pdf, Sheet, TestApp, Token};

const FRENCH: &[u8] = include_bytes!("../../testdata/scan-french.png");
const RIGHTS: &[u8] = include_bytes!("../../testdata/scan-rights.png");
const BENT: &[u8] = include_bytes!("../../testdata/scan-bent.png");

async fn index(app: &TestApp) {
    let mut cleaner = Cleaner::new(app.pool.clone(), app.store.clone());
    while cleaner.next().await.unwrap() {}
    let mut indexer = Indexer::new(app.pool.clone(), app.store.clone());
    while indexer.next().await.unwrap() {}
}

async fn read(app: &TestApp) -> Reader {
    index(app).await;
    let mut reader = Reader::new(app.pool.clone(), app.store.clone());
    reader.look_for_engine().await.unwrap();
    while reader.next().await.unwrap() {}
    index(app).await;
    reader
}

async fn copy(app: &TestApp) -> Copier {
    let copier = Copier::new(app.pool.clone(), app.store.clone());
    copier.look_for_tool().await.unwrap();
    while copier.next().await.unwrap() {}
    copier
}

async fn add(app: &TestApp, who: &Token, library: Uuid, file: &[u8]) -> Uuid {
    let book = app.book(library, "PDF", file).await;
    let path = format!("/books/{book}");
    app.patch(who, &path, json!({ "languages": ["fra"] })).await;
    book
}

async fn state(app: &TestApp, who: &Token, book: Uuid) -> Value {
    let record = app.get_json(who, &format!("/books/{book}")).await;
    record["scan"]["copy"].clone()
}

async fn text(file: &[u8], more: &[&str]) -> String {
    let arguments = [&["-q", "-enc", "UTF-8"], more, &["-", "-"]].concat();
    let time = std::time::Duration::from_secs(60);
    let output = poppler::run("pdftotext", &arguments, file, 1 << 24, time).await;
    String::from_utf8(output.unwrap()).unwrap()
}

/// Selecting a word highlights it: Tesseract saw it at the same place, on a page whose shape
/// is that of an A4 sheet.
async fn word_is_in_its_place(app: &TestApp, file: &[u8]) {
    let boxes = text(file, &["-bbox", "-f", "1", "-l", "1"]).await;
    let mut lines = boxes.lines();
    let line = lines.find(|line| line.contains(">registre<")).unwrap();
    let side = |name: &str| -> f64 {
        let value = line.split_once(&format!("{name}=\"")).unwrap().1;
        value.split('"').next().unwrap().parse().unwrap()
    };
    let reading: sqlx::types::Json<super::tesseract::Reading> =
        sqlx::query_scalar("SELECT words FROM scan_pages WHERE page = 1")
            .fetch_one(&app.pool)
            .await
            .unwrap();
    let mut words = reading.0.lines.iter().flat_map(|line| &line.1);
    let word = words.find(|word| word.5 == "registre").unwrap();
    let points = 842.0 / f64::from(reading.0.height);
    for (found, expected) in [
        (side("xMin"), f64::from(word.0)),
        (side("xMax"), f64::from(word.0 + word.2)),
        (side("yMax"), f64::from(word.1 + word.3)),
    ] {
        assert!((found - expected * points).abs() < 3.0, "{line} {word:?}");
    }
}

/// Puts something else, as long, in a file.
fn replace(file: &mut [u8], old: &str, new: &str) {
    assert_eq!(old.len(), new.len());
    let at = file
        .windows(old.len())
        .position(|part| part == old.as_bytes());
    file[at.unwrap()..][..old.len()].copy_from_slice(new.as_bytes());
}

#[sqlx::test]
async fn pages_can_be_turned_and_cut(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", true).await;
    // The image is on its side, and the page turns it when it is shown.
    let image = image::load_from_memory(FRENCH).unwrap().rotate270();
    let mut side = std::io::Cursor::new(Vec::new());
    image.write_to(&mut side, image::ImageFormat::Png).unwrap();
    let mut file = mixed_pdf(&[Sheet::Scan(&side.into_inner())]);
    replace(&mut file, "595 0 0 842 0 0 cm", "842 0 0 595 7 9 cm");
    replace(
        &mut file,
        "/Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]",
        "/Rotate 90/Parent 2 0 R/MediaBox[7 9 849 604]",
    );
    // A box that hides the margins makes the file longer.
    let at = file
        .windows(8)
        .position(|part| part == b"/Rotate ")
        .unwrap();
    file.splice(at..at, *b"/Type/Page/CropBox[27 19 829 594]");
    let book = add(&app, &admin, library, &file).await;
    read(&app).await;
    copy(&app).await;
    let asked = format!("/books/{book}/formats/PDF/text");
    app.post_any(&admin, &asked, json!({})).await;
    copy(&app).await;
    assert_eq!(state(&app, &admin, book).await["state"], "ready");
    let (_, made) = app.get(&admin, &asked).await;
    let words = text(&made, &[]).await;
    assert!(words.contains("la hauteur des vagues"), "{words}");
    word_is_in_its_place(&app, &made).await;
}

#[sqlx::test]
async fn a_scan_gets_a_version_with_text(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", true).await;
    let reader = app.member(library, "read", false).await;
    let stranger = app.user().await;
    let own = "This page had a text of its own from the start, which stays as it is here.\n\
        It is long enough not to be taken for a stamp that a library puts on its scans.";
    let sheets = [Sheet::Scan(FRENCH), Sheet::Text(own), Sheet::Scan(RIGHTS)];
    let original = mixed_pdf(&sheets);
    let book = add(&app, &admin, library, &original).await;
    let path = format!("/books/{book}/formats/PDF");
    let asked = format!("{path}/text");
    // Not before it was read.
    let copier = Copier::new(app.pool.clone(), app.store.clone());
    copier.look_for_tool().await.unwrap();
    index(&app).await;
    let (status, answer) = app.post_any(&admin, &asked, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(answer["code"], "scan_copy_missing");
    read(&app).await;
    assert_eq!(state(&app, &admin, book).await["state"], "none");

    for who in [&reader, &stranger] {
        let status = app.post(who, &asked, json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    assert_eq!(app.get(&admin, &asked).await.0, StatusCode::BAD_REQUEST);
    let (_, answer) = app.post_any(&admin, &asked, json!({})).await;
    assert_eq!(answer["state"], "waiting");
    // Storage does not give the file: it is tried again later.
    let key: String = sqlx::query_scalar("SELECT object_key FROM book_formats")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    app.store.delete(&key).unwrap();
    for _ in 0..4 {
        copy(&app).await;
    }
    assert_eq!(state(&app, &admin, book).await["state"], "waiting");
    app.store.store_as(&key, &original).unwrap();
    copy(&app).await;
    let made = state(&app, &admin, book).await;
    assert_eq!(made["state"], "ready", "{made}");
    for who in [&reader, &stranger] {
        assert_eq!(app.get(who, &asked).await.0, StatusCode::FORBIDDEN);
    }
    let (status, file) = app.get(&admin, &asked).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(made["size"], file.len());
    // It stays when it cannot be made again, and nothing tries for ever.
    sqlx::query("UPDATE scan_copies SET made_from = -1, tries = 100")
        .execute(&app.pool)
        .await
        .unwrap();
    copy(&app).await;
    assert_eq!(state(&app, &admin, book).await, made);
    assert_eq!(app.get(&admin, &asked).await.1, file);

    // The words are on their pages, in the order of reading.
    for more in [&[][..], &["-raw"]] {
        let text = text(&file, more).await;
        let pages: Vec<&str> = text.split('\u{c}').collect();
        assert_eq!(pages.len(), 4);
        let first = pages[0].replace('’', "'");
        let places = [
            "La lumi",
            "l'extrémité du bourg",
            "Le gardien du phare",
            "œufs",
        ]
        .map(|words| {
            first
                .find(words)
                .unwrap_or_else(|| panic!("{words}: {first}"))
        });
        assert!(places.is_sorted(), "{places:?}");
        assert!(pages[1].contains("had a text of its own") && !pages[1].contains("phare"));
        assert!(pages[2].contains("978"), "{}", pages[2]);
    }
    word_is_in_its_place(&app, &file).await;

    // The original is the same, and both are counted.
    assert!(app.get(&admin, &path).await.1 == original);
    let scans = app
        .get_json(&admin, &format!("/libraries/{library}/scans"))
        .await;
    assert_eq!(scans["copies"], json!({ "files": 1, "size": file.len() }));
    assert_eq!(app.stored_objects(), 2);
    // Exports have the original, unless the other one is wanted.
    for (with_text, expected) in [(false, &original), (true, &file)] {
        let content = crate::export::Library::read(&app.pool, library, with_text).await;
        let mut archive = Vec::new();
        let progress = crate::export::Progress::default();
        content
            .unwrap()
            .write(&app.store, &mut archive, &progress)
            .unwrap();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive)).unwrap();
        let names: Vec<String> = zip
            .file_names()
            .map(|name| name.unwrap().into_owned())
            .collect();
        let name = names.iter().find(|name| name.ends_with(".pdf")).unwrap();
        let mut found = Vec::new();
        std::io::Read::read_to_end(&mut zip.by_name(name).unwrap(), &mut found).unwrap();
        assert!(&found == expected, "{with_text}");
    }

    // Asking again does not make another one.
    let (_, answer) = app.post_any(&admin, &asked, json!({})).await;
    assert_eq!(answer["state"], "ready");
    assert!(!copy(&app).await.next().await.unwrap());

    // It goes with the original.
    let new = mixed_pdf(&[Sheet::Scan(RIGHTS)]);
    let files = format!("/books/{book}/formats?replace=true");
    app.send_file(&admin, &files, "new.pdf", &new).await;
    app.remove_replaced().await;
    assert_eq!(app.get(&admin, &asked).await.0, StatusCode::BAD_REQUEST);
    read(&app).await;
    assert_eq!(state(&app, &admin, book).await["state"], "none");
    let discarded = "SELECT count(*) FROM discarded_files WHERE size > 0";
    let discarded = || sqlx::query_scalar::<_, i64>(discarded).fetch_one(&app.pool);
    assert_eq!(discarded().await.unwrap(), 1);

    // Or with the book.
    app.post_any(&admin, &asked, json!({})).await;
    copy(&app).await;
    let path = format!("/books/{book}");
    app.post(&admin, &format!("{path}/trash"), json!({})).await;
    assert_eq!(app.delete(&admin, &path).await, StatusCode::OK);
    assert_eq!(discarded().await.unwrap(), 2);
}

#[sqlx::test]
async fn it_follows_the_second_reading(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", true).await;
    let book = add(&app, &admin, library, &mixed_pdf(&[Sheet::Scan(BENT)])).await;
    let mut reader = read(&app).await;
    let asked = format!("/books/{book}/formats/PDF/text");
    copy(&app).await;
    app.post_any(&admin, &asked, json!({})).await;
    // At once, with the first text.
    copy(&app).await;
    let (_, first) = app.get(&admin, &asked).await;
    let phrase = "seule his";
    assert!(!text(&first, &["-raw"]).await.contains(phrase));
    while reader.next_second().await.unwrap() {}
    copy(&app).await;
    let (status, second) = app.get(&admin, &asked).await;
    assert_eq!(status, StatusCode::OK);
    let words = text(&second, &["-raw"]).await;
    assert!(words.contains(phrase), "{words}");
}

#[sqlx::test]
async fn some_files_are_left_alone(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", true).await;
    let file = mixed_pdf(&[Sheet::Scan(RIGHTS)]);
    let mut signed = file.clone();
    let end = signed.len() - b"trailer<</Root 1 0 R>>\n%%EOF\n".len();
    signed.splice(
        end..end,
        *b"99 0 obj<</Type/Sig/ByteRange [0 1 2 3]>>endobj\n",
    );
    let folder = std::env::temp_dir().join(format!("rayonne-protected-{}", Uuid::new_v4()));
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("a.pdf"), &file).unwrap();
    // Anyone can open it, but not change it.
    let done = std::process::Command::new("qpdf")
        .args([
            "--encrypt",
            "--owner-password=owner",
            "--bits=256",
            "--",
            "a.pdf",
            "b.pdf",
        ])
        .current_dir(&folder)
        .status();
    assert!(matches!(done.unwrap().code(), Some(0 | 3)));
    let protected = std::fs::read(folder.join("b.pdf")).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();

    copy(&app).await;
    for (file, reason) in [(&signed, "signed"), (&protected, "protected")] {
        let book = add(&app, &admin, library, file).await;
        read(&app).await;
        let asked = format!("/books/{book}/formats/PDF/text");
        let (_, answer) = app.post_any(&admin, &asked, json!({})).await;
        assert_eq!(answer["state"], "waiting", "{reason}: {answer}");
        copy(&app).await;
        let made = state(&app, &admin, book).await;
        assert_eq!(
            (&made["state"], &made["reason"]),
            (&json!("refused"), &json!(reason))
        );
        assert_eq!(app.get(&admin, &asked).await.0, StatusCode::BAD_REQUEST);
    }
    // Without the tool, nothing is offered.
    let book = add(&app, &admin, library, &file).await;
    read(&app).await;
    sqlx::query("DELETE FROM ocr_engines WHERE name = 'qpdf'")
        .execute(&app.pool)
        .await
        .unwrap();
    assert_eq!(state(&app, &admin, book).await, Value::Null);
}
