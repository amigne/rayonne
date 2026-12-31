//! What a book looks like on a shelf: the colour of its cover and its length. Also looks for
//! the cover of the EPUBs of books that have none.
//!
//! Computed in the background and once for each file, in the same way as the
//! text (see `indexer.rs`), for new books and for those that were there before.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use sqlx::PgPool;
use uuid::Uuid;

use crate::apart::{self, Task};
use crate::complete::covers;
use crate::content::Content;
use crate::discarded;
use crate::error::AppError;
use crate::kindle;
use crate::metadata;
use crate::metadata::ExtractedMeta;
use crate::poppler::{self, PdfError};
use crate::storage::EncryptedStore;

const POLL: Duration = Duration::from_secs(10);
/// How long to leave files alone after a problem that is not theirs.
const RETRY: Duration = Duration::from_secs(600);
const PDF_TIMEOUT: Duration = Duration::from_secs(60);
/// After this many tries, the length of a file is given up: it stops the program.
const MAX_TRIES: i16 = 3;
/// Characters on a page of a paperback, for books that have no pages.
const PAGE_CHARS: i32 = 1500;

pub struct Looks {
    pool: PgPool,
    store: Arc<EncryptedStore>,
    /// Formats whose files have pages to count.
    formats: Vec<String>,
    /// Objects that could not be read from storage.
    unavailable: Vec<String>,
}

impl Looks {
    pub fn new(pool: PgPool, store: Arc<EncryptedStore>) -> Self {
        Self {
            pool,
            store,
            formats: paged_formats(),
            unavailable: Vec::new(),
        }
    }

    /// Runs for as long as the server.
    pub async fn run(mut self) {
        let mut retry = tokio::time::Instant::now() + RETRY;
        loop {
            match self.next().await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(e) => tracing::error!(error = %format!("{e:#}"), "colours and lengths"),
            }
            tokio::time::sleep(POLL).await;
            if tokio::time::Instant::now() > retry {
                self.formats = paged_formats();
                self.unavailable.clear();
                retry = tokio::time::Instant::now() + RETRY;
            }
        }
    }

    /// Does one piece of the work. Returns false if there is none.
    pub async fn next(&mut self) -> Result<bool> {
        Ok(self.color().await?
            || self.cover().await?
            || self.estimate().await?
            || self.count().await?)
    }

    async fn color(&mut self) -> Result<bool> {
        let waiting: Option<(Uuid, String)> = sqlx::query_as(
            "SELECT id, cover_object_key FROM books \
             WHERE cover_object_key IS NOT NULL \
             AND cover_color_key IS DISTINCT FROM cover_object_key \
             AND cover_object_key <> ALL($1) AND deleted_at IS NULL LIMIT 1",
        )
        .bind(&self.unavailable)
        .fetch_optional(&self.pool)
        .await?;
        let Some((book, key)) = waiting else {
            return Ok(false);
        };
        let Some(image) = self.load(book, &key).await? else {
            return Ok(true);
        };
        let color = match apart::color(&image).await {
            Ok(color) => color,
            Err(e) => {
                // It says nothing of the image.
                tracing::warn!(%book, "the colour of a cover waits: {e:?}");
                self.unavailable.push(key);
                return Ok(true);
            }
        };
        // Unless the cover was replaced in the meantime.
        sqlx::query(
            "UPDATE books SET cover_color = $3, cover_color_key = $2 \
             WHERE id = $1 AND cover_object_key = $2",
        )
        .bind(book)
        .bind(&key)
        .bind(color.map(|[r, g, b]| format!("#{r:02x}{g:02x}{b:02x}")))
        .execute(&self.pool)
        .await?;
        Ok(true)
    }

    /// Books can be there since a version that did not find it.
    async fn cover(&mut self) -> Result<bool> {
        let waiting: Option<(Uuid, String, String)> = sqlx::query_as(
            "SELECT b.id, f.format, f.object_key FROM books b JOIN book_formats f ON f.book_id = b.id \
             WHERE b.cover_object_key IS NULL AND b.deleted_at IS NULL AND f.format = ANY($2) \
             AND f.object_key IS NOT NULL AND f.cover_key IS DISTINCT FROM f.object_key \
             AND f.object_key <> ALL($1) AND NOT EXISTS (SELECT FROM book_origins o \
             WHERE o.book_id = b.id AND o.field = 'cover' AND o.origin = 'person') \
             ORDER BY f.cover_tries LIMIT 1",
        )
        .bind(&self.unavailable)
        .bind([&["EPUB"], &kindle::FORMATS[..]].concat())
        .fetch_optional(&self.pool)
        .await?;
        let Some((book, format, key)) = waiting else {
            return Ok(false);
        };
        let Some(file) = self.load(book, &key).await? else {
            return Ok(true);
        };
        // Before it is opened, in case the process does not survive it.
        let tries: Option<i16> = sqlx::query_scalar(
            "UPDATE book_formats SET cover_tries = cover_tries + 1 \
             WHERE book_id = $1 AND format = $3 AND object_key = $2 RETURNING cover_tries",
        )
        .bind(book)
        .bind(&key)
        .bind(&format)
        .fetch_optional(&self.pool)
        .await?;
        let cover = if tries.is_some_and(|tries| tries > MAX_TRIES) {
            None
        } else {
            match good_cover(&format, &file).await {
                Ok(cover) => cover,
                Err(error) => {
                    tracing::warn!(%book, ?error, "the cover of a file cannot be read for now");
                    if matches!(error, AppError::TooFast(_)) {
                        self.not_tried(&key).await?;
                    }
                    self.unavailable.push(key);
                    return Ok(true);
                }
            }
        };
        let stored = match cover {
            Some(cover) => {
                let cover = Content::from(cover);
                match discarded::store(&self.pool, &self.store, &cover).await {
                    Ok((cover, ..)) => Some(cover),
                    Err(e) => {
                        tracing::warn!(%book, error = %format!("{e:#}"), "storage takes no cover");
                        self.not_tried(&key).await?;
                        self.unavailable.push(key);
                        return Ok(true);
                    }
                }
            }
            None => None,
        };
        let mut tx = self.pool.begin().await?;
        if let Some(cover) = stored {
            if covers::found_in_file(&mut tx, book, &cover).await? {
                discarded::kept(&mut tx, &cover).await?;
            }
        }
        sqlx::query(
            "UPDATE book_formats SET cover_key = $2, cover_tries = 0 \
             WHERE book_id = $1 AND format = $3 AND object_key = $2",
        )
        .bind(book)
        .bind(&key)
        .bind(&format)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// The cover of this file waits, for a reason that has nothing to do with it.
    async fn not_tried(&self, key: &str) -> Result<()> {
        sqlx::query(
            "UPDATE book_formats SET cover_tries = cover_tries - 1 \
             WHERE object_key = $1 AND cover_tries > 0",
        )
        .bind(key)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Lengths of the EPUBs whose text is there.
    async fn estimate(&self) -> Result<bool> {
        let done = sqlx::query(
            "UPDATE book_formats f SET pages_key = object_key, pages = \
             (SELECT ceil(sum(length(p.content)) / $1::float8)::int FROM passages p \
              WHERE p.book_id = f.book_id AND p.format = f.format) \
             WHERE (f.book_id, f.format) IN \
             (SELECT w.book_id, w.format FROM book_formats w \
              WHERE w.format = ANY($2) AND w.object_key IS NOT NULL \
              AND w.text_key = w.object_key AND w.pages_key IS DISTINCT FROM w.object_key \
              LIMIT 100)",
        )
        .bind(PAGE_CHARS)
        .bind([&["EPUB"], &kindle::FORMATS[..]].concat())
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    async fn count(&mut self) -> Result<bool> {
        let waiting: Option<(Uuid, String, String)> = sqlx::query_as(
            "SELECT f.book_id, f.format, f.object_key \
             FROM book_formats f JOIN books b ON b.id = f.book_id \
             WHERE f.object_key IS NOT NULL AND f.pages_key IS DISTINCT FROM f.object_key \
             AND f.format = ANY($1) AND f.object_key <> ALL($2) AND b.deleted_at IS NULL \
             ORDER BY f.pages_tries LIMIT 1",
        )
        .bind(&self.formats)
        .bind(&self.unavailable)
        .fetch_optional(&self.pool)
        .await?;
        let Some((book, format, key)) = waiting else {
            return Ok(false);
        };
        let Some(file) = self.load(book, &key).await? else {
            return Ok(true);
        };
        // Before it is opened, in case the process does not survive it.
        let tries: Option<i16> = sqlx::query_scalar(
            "UPDATE book_formats SET pages_try_key = object_key, pages_tries = \
             CASE WHEN pages_try_key = object_key THEN pages_tries + 1 ELSE 1 END \
             WHERE book_id = $1 AND format = $2 AND object_key = $3 RETURNING pages_tries",
        )
        .bind(book)
        .bind(&format)
        .bind(&key)
        .fetch_optional(&self.pool)
        .await?;
        let pages = if tries.is_some_and(|tries| tries > MAX_TRIES) {
            None
        } else if format == "PDF" {
            match pdf_pages(&file).await {
                Ok(pages) => pages,
                Err(PdfError::File(error)) if error.is::<std::io::Error>() => {
                    // The system stopped the tool. It counts as a try.
                    tracing::warn!(%book, ?error, "the file cannot be read for now");
                    self.unavailable.push(key);
                    return Ok(true);
                }
                Err(PdfError::File(_)) => None,
                Err(PdfError::NoTool) => {
                    tracing::warn!("pdfinfo (poppler-utils) is not installed: no length of PDFs");
                    self.formats.retain(|f| f != "PDF");
                    // It was not tried.
                    sqlx::query("UPDATE book_formats SET pages_tries = 0 WHERE object_key = $1")
                        .bind(&key)
                        .execute(&self.pool)
                        .await?;
                    return Ok(true);
                }
            }
        } else {
            match apart::read_or_tell(Task::Count, &file).await {
                Ok(pages) => pages.ok(),
                Err(error) => {
                    tracing::warn!(%book, ?error, "the file cannot be read for now");
                    if matches!(error, AppError::TooFast(_)) {
                        // It only waited for a place.
                        sqlx::query(
                            "UPDATE book_formats SET pages_tries = pages_tries - 1 \
                             WHERE object_key = $1 AND pages_tries > 0",
                        )
                        .bind(&key)
                        .execute(&self.pool)
                        .await?;
                    }
                    self.unavailable.push(key);
                    return Ok(true);
                }
            }
        };
        sqlx::query(
            "UPDATE book_formats SET pages = $4, pages_key = $3, pages_tries = 0 \
             WHERE book_id = $1 AND format = $2 AND object_key = $3",
        )
        .bind(book)
        .bind(&format)
        .bind(&key)
        .bind(pages)
        .execute(&self.pool)
        .await?;
        Ok(true)
    }

    /// A file, or `None` if it is left for later.
    async fn load(&mut self, book: Uuid, key: &str) -> Result<Option<Content>> {
        let (store, wanted) = (self.store.clone(), key.to_string());
        match tokio::task::spawn_blocking(move || store.whole(&wanted)).await? {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) => {
                tracing::warn!(%book, error = %format!("{e:#}"), "file unavailable");
                self.unavailable.push(key.to_string());
                Ok(None)
            }
        }
    }
}

/// The cover of an EPUB or of a file for Kindle. One that is not good enough was already left out by completion.
async fn good_cover(format: &str, file: &Content) -> Result<Option<Vec<u8>>, AppError> {
    let format = metadata::supported(format)?;
    let meta: Result<ExtractedMeta> = apart::read_or_tell(Task::Metadata(format), file).await?;
    let Some(cover) = meta.ok().and_then(|meta| meta.cover) else {
        return Ok(None);
    };
    let is_good = apart::flaw(&cover).await?.is_none();
    Ok(is_good.then_some(cover))
}

fn paged_formats() -> Vec<String> {
    ["PDF", "CBZ", "CBR"].map(String::from).to_vec()
}

async fn pdf_pages(file: &Content) -> Result<Option<i32>, PdfError> {
    let info = poppler::run("pdfinfo", &["-"], file, 1 << 20, PDF_TIMEOUT).await?;
    let info = String::from_utf8_lossy(&info);
    let pages = info.lines().find_map(|line| line.strip_prefix("Pages:"));
    Ok(pages.and_then(|pages| pages.trim().parse().ok()))
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::ops::Range;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::SystemTime;

    use axum::http::StatusCode;
    use image::ImageFormat;

    use super::*;
    use crate::indexer::Indexer;
    use crate::storage::{Object, ObjectStore};
    use crate::test_support::{epub, image, pdf, zip, TestApp, Token};

    async fn work(app: &TestApp) {
        let mut indexer = Indexer::new(app.pool.clone(), app.store.clone());
        while indexer.next().await.unwrap() {}
        let mut looks = Looks::new(app.pool.clone(), app.store.clone());
        while looks.next().await.unwrap() {}
    }

    #[sqlx::test]
    async fn epubs_from_before_get_their_cover(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        let image = image(ImageFormat::Jpeg, 600, 800);
        let book = |id: &str| {
            let package = format!(
                "<package xmlns='http://www.idpf.org/2007/opf'><metadata><title>{id}</title>\
                 </metadata><manifest><item id='c' href='c.xhtml'/>\
                 <item id='i' href='i.jpg' media-type='image/jpeg'/></manifest>\
                 <spine><itemref idref='c'/></spine></package>"
            );
            zip(&[
                (
                    "META-INF/container.xml",
                    b"<container><rootfile full-path='p.opf'/></container>",
                ),
                ("p.opf", package.as_bytes()),
                ("c.xhtml", b"<html><body><img src='i.jpg'/></body></html>"),
                ("i.jpg", &image),
            ])
        };
        for id in ["old", "chosen", "trashed"] {
            let status = app.upload(&writer, library, "a.epub", &book(id)).await;
            assert_eq!(status, StatusCode::OK);
        }
        // As a version that did not find it would have left them.
        sqlx::raw_sql(
            "UPDATE books SET cover_object_key = NULL, has_cover = false; \
             DELETE FROM book_origins WHERE field = 'cover'; \
             UPDATE books SET deleted_at = now() WHERE title = 'trashed'; \
             INSERT INTO book_origins (book_id, field, origin, sources) \
             SELECT id, 'cover', 'person', '{}' FROM books WHERE title = 'chosen'",
        )
        .execute(&app.pool)
        .await
        .unwrap();
        work(&app).await;
        let covered: Vec<(String, bool, Option<String>)> = sqlx::query_as(
            "SELECT title, cover_object_key IS NOT NULL AND has_cover, \
             (SELECT origin FROM book_origins WHERE book_id = b.id AND field = 'cover') \
             FROM books b ORDER BY title",
        )
        .fetch_all(&app.pool)
        .await
        .unwrap();
        let expected = [
            ("chosen", false, Some("person")),
            ("old", true, Some("file")),
            ("trashed", false, None),
        ];
        let expected =
            expected.map(|(title, has, origin)| (title.into(), has, origin.map(String::from)));
        assert_eq!(covered, expected);
        // The stored file belongs to the book.
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM discarded_files WHERE object_key IN \
             (SELECT cover_object_key FROM books)",
        )
        .fetch_one(&app.pool)
        .await
        .unwrap();
        assert_eq!(waiting, 0);
        let mut looks = Looks::new(app.pool.clone(), app.store.clone());
        assert!(!looks.next().await.unwrap());
    }

    async fn pages(app: &TestApp, who: &Token, book: Uuid) -> Option<i64> {
        let list = app.get_json(who, "/books").await;
        let books = list["books"].as_array().unwrap();
        let book = books.iter().find(|b| b["id"] == book.to_string());
        book.unwrap()["pages"].as_i64()
    }

    #[sqlx::test]
    async fn lengths_are_counted_or_estimated(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let reader = app.member(library, "read", false).await;
        let page = image(ImageFormat::Png, 10, 10);
        let comic = zip(&[("1.png", &page), ("2.png", &page), ("3.png", &page)]);
        let comic = app.book(library, "CBZ", &comic).await;
        let paper = app.book(library, "PDF", &pdf(&["One", "Two"])).await;
        let novel = app
            .book(library, "EPUB", &epub(&[&"word ".repeat(1000)]))
            .await;
        let damaged = app.book(library, "CBR", b"PK nothing").await;
        let unknown = app.book(library, "MOBI", b"text").await;
        assert_eq!(pages(&app, &reader, comic).await, None);

        work(&app).await;
        assert_eq!(pages(&app, &reader, comic).await, Some(3));
        assert_eq!(pages(&app, &reader, paper).await, Some(2));
        assert_eq!(pages(&app, &reader, novel).await, Some(4));
        assert_eq!(pages(&app, &reader, damaged).await, None);
        assert_eq!(pages(&app, &reader, unknown).await, None);

        let list = app.get_json(&reader, "/books?sort=pages&order=desc").await;
        let lengths: Vec<_> = list["books"].as_array().unwrap().iter().collect();
        let lengths: Vec<_> = lengths.iter().map(|b| b["pages"].as_i64()).collect();
        assert_eq!(lengths, [Some(4), Some(3), Some(2), None, None]);
    }

    #[sqlx::test]
    async fn a_file_that_stops_the_program_is_given_up(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let reader = app.member(library, "read", false).await;
        let comic = zip(&[("1.png", b"x")]);
        let book = app.book(library, "CBZ", &comic).await;
        // As when it was stopped each time.
        let tries = "UPDATE book_formats SET pages_try_key = object_key, pages_tries = 3";
        sqlx::query(tries).execute(&app.pool).await.unwrap();
        work(&app).await;
        assert_eq!(pages(&app, &reader, book).await, None);
        // Another file has all its tries.
        let key = app.store.store(&comic).unwrap();
        let tries = "UPDATE book_formats SET object_key = $1, pages_tries = 3";
        let replace = sqlx::query(tries).bind(&key).execute(&app.pool);
        replace.await.unwrap();
        work(&app).await;
        assert_eq!(pages(&app, &reader, book).await, Some(1));
    }

    #[sqlx::test]
    async fn colors_follow_the_cover(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let book = app.book(library, "MOBI", b"text").await;
        let color = || async {
            work(&app).await;
            app.get_json(&writer, "/books").await["books"][0]["cover_color"].clone()
        };
        assert!(color().await.is_null());

        for (r, g, b) in [(200, 30, 30), (20, 40, 160)] {
            let pixels = image::RgbImage::from_pixel(60, 90, image::Rgb([r, g, b]));
            let mut jpeg = std::io::Cursor::new(Vec::new());
            pixels.write_to(&mut jpeg, ImageFormat::Jpeg).unwrap();
            let path = format!("/books/{book}/cover");
            let status = app.put_bytes(&writer, &path, jpeg.get_ref()).await;
            assert_eq!(status, StatusCode::OK);
            let found = color().await;
            let found = u32::from_str_radix(&found.as_str().unwrap()[1..], 16).unwrap();
            for (shift, wanted) in [(16, r), (8, g), (0, b)] {
                let value = (found >> shift & 0xFF) as i32;
                assert!((value - i32::from(wanted)).abs() < 6, "{found:06x}");
            }
        }
        // Not an image after all: no colour, and it is not tried for ever.
        let path = format!("/books/{book}/cover");
        app.put_bytes(&writer, &path, &[0xFF, 0xD8, 0xFF]).await;
        assert!(color().await.is_null());
    }

    /// Storage that can refuse what it is given.
    struct Refusing(crate::storage::LocalStore, std::sync::Arc<AtomicBool>);

    impl ObjectStore for Refusing {
        fn put(&self, key: &str, content: &mut dyn Read) -> Result<()> {
            anyhow::ensure!(!self.1.load(Ordering::Relaxed), "no room");
            self.0.put(key, content)
        }
        fn get(&self, key: &str) -> Result<Object> {
            self.0.get(key)
        }
        fn get_range(&self, key: &str, range: Range<u64>) -> Result<(Box<dyn Read + Send>, u64)> {
            self.0.get_range(key, range)
        }
        fn delete(&self, key: &str) -> Result<()> {
            self.0.delete(key)
        }
        fn clean(&self, before: SystemTime, is_named: &dyn Fn(&str) -> bool) -> Result<usize> {
            self.0.clean(before, is_named)
        }
    }

    #[sqlx::test]
    async fn a_cover_waits_for_storage_as_long_as_it_takes(pool: PgPool) {
        let folder = std::env::temp_dir().join(format!("rayonne-looks-{}", Uuid::new_v4()));
        let refuses = std::sync::Arc::new(AtomicBool::new(false));
        let local = crate::storage::LocalStore::new(&folder).unwrap();
        let app = TestApp::with_storage(pool, Box::new(Refusing(local, refuses.clone())));
        let library = app.library().await;
        let image = image(ImageFormat::Jpeg, 600, 800);
        let package = "<package><manifest><item id='c' href='c.xhtml'/>\
             <item id='i' href='i.jpg' media-type='image/jpeg'/></manifest>\
             <spine><itemref idref='c'/></spine></package>";
        let file = zip(&[
            (
                "META-INF/container.xml",
                b"<container><rootfile full-path='p.opf'/></container>",
            ),
            ("p.opf", package.as_bytes()),
            ("c.xhtml", b"<html><body><img src='i.jpg'/></body></html>"),
            ("i.jpg", &image),
        ]);
        app.book(library, "EPUB", &file).await;
        let has_cover = || async {
            let found = "SELECT cover_object_key IS NOT NULL FROM books";
            let found = sqlx::query_scalar::<_, bool>(found).fetch_one(&app.pool);
            found.await.unwrap()
        };
        refuses.store(true, Ordering::Relaxed);
        for _ in 0..=MAX_TRIES {
            work(&app).await;
            assert!(!has_cover().await);
        }
        refuses.store(false, Ordering::Relaxed);
        work(&app).await;
        assert!(has_cover().await);
        std::fs::remove_dir_all(&folder).ok();
    }
}
