//! Export of what a user wrote: annotations, ratings and reviews.
//!
//! It only holds the user's own data, so it covers every book they wrote about,
//! even in the trash or in a library they have left.

use std::collections::BTreeMap;
use std::fmt::Write;

use anyhow::Context;
use axum::extract::{Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use serde::{Deserialize, Serialize};
use serde_json::value::{to_raw_value, RawValue};
use serde_json::{json, Value};
use sqlx::types::Json;
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::AppState;
use crate::auth::AuthUser;
use crate::comic::Sent;
use crate::error::AppError;

pub fn routes() -> Router<AppState> {
    Router::new().route("/me/export", get(export))
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Format {
    #[default]
    Json,
    Markdown,
}

/// Language of the headings in Markdown.
#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Lang {
    #[default]
    En,
    Fr,
}

#[derive(Deserialize)]
struct Options {
    #[serde(default)]
    format: Format,
    #[serde(default)]
    lang: Lang,
    /// Only this book.
    book: Option<Uuid>,
}

#[derive(Serialize)]
struct Export {
    application: &'static str,
    /// Changes if the structure does.
    version: u32,
    exported_at: String,
    books: Vec<Book>,
}

#[derive(Serialize, sqlx::FromRow)]
struct Book {
    #[serde(skip)]
    id: Uuid,
    title: String,
    authors: Vec<String>,
    series: Option<String>,
    series_index: Option<f64>,
    publisher: Option<String>,
    identifiers: Json<BTreeMap<String, String>>,
    #[sqlx(skip)]
    ratings: Vec<Rating>,
    #[sqlx(skip)]
    annotations: Vec<Annotation>,
}

#[derive(Serialize, sqlx::FromRow)]
struct Rating {
    #[serde(skip)]
    book_id: Uuid,
    criterion: String,
    /// The file rated, for the quality of the ebook.
    format: Option<String>,
    /// From 1 to 5.
    rating: i16,
    review: Option<String>,
    shared: bool,
    created_at: String,
    updated_at: String,
}

#[derive(Serialize, sqlx::FromRow)]
struct Annotation {
    #[serde(skip)]
    book_id: Uuid,
    format: String,
    /// `cfi` in an EPUB, `page` elsewhere.
    /// As it is: once read, it can take a hundred times more memory.
    position: Json<Box<RawValue>>,
    excerpt: Option<String>,
    note: Option<String>,
    color: String,
    shared: bool,
    created_at: String,
    updated_at: String,
}

const MAX_EXPORT_BYTES: i64 = 64 << 20;
/// Those that are being made, for everybody.
static EXPORTS: Semaphore = Semaphore::const_new(2);

async fn export(
    State(state): State<AppState>,
    user: AuthUser,
    Query(options): Query<Options>,
) -> Result<Response, AppError> {
    let bytes = weigh(&state, &user, options.book).await?;
    if bytes > MAX_EXPORT_BYTES {
        return Err(AppError::rejected(
            "notes_too_large",
            "there are too many notes: export those of one book with `book`",
        ));
    }
    let room = state.comics.list_room(user.who(), bytes).await?;
    let turn = EXPORTS.acquire().await.map_err(anyhow::Error::from)?;
    let read = collect(&state, &user, options.book).await?;
    // Places are read and sorted, for up to all the notes of someone.
    let done = tokio::task::spawn_blocking(move || write(read.sorted(), &options));
    let (content, day, kind, extension) = done.await.map_err(anyhow::Error::from)??;
    let disposition = format!("attachment; filename=\"rayonne-{day}.{extension}\"");
    let headers = [
        (header::CONTENT_TYPE, kind.to_string()),
        (header::CONTENT_DISPOSITION, disposition),
        (header::CACHE_CONTROL, "no-store".to_string()),
    ];
    drop(turn);
    Ok((headers, Sent::keep(content.into_bytes(), room).body()).into_response())
}

/// The content of the file, its day, its type and its extension.
fn write(
    export: Export,
    options: &Options,
) -> anyhow::Result<(String, String, &'static str, &'static str)> {
    let (content, kind, extension) = match options.format {
        Format::Json => {
            let content = serde_json::to_string_pretty(&export).context("export")?;
            (content, "application/json", "json")
        }
        Format::Markdown => (
            markdown(&export, options.lang),
            "text/markdown; charset=utf-8",
            "md",
        ),
    };
    let day = export.exported_at[..10].to_string();
    Ok((content, day, kind, extension))
}

/// What the database has for an export.
struct Read {
    exported_at: String,
    books: Vec<Book>,
    ratings: Vec<Rating>,
    annotations: Vec<Annotation>,
}

/// SQL for a date in RFC 3339, in UTC.
macro_rules! rfc3339 {
    ($date:literal) => {
        concat!(
            "to_char(",
            $date,
            " AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')"
        )
    };
}

/// About how many bytes the export has.
async fn weigh(state: &AppState, user: &AuthUser, book: Option<Uuid>) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "WITH x AS ( \
           SELECT book_id, 300 + octet_length(location::text) \
             + COALESCE(octet_length(to_json(note)::text), 0) \
             + COALESCE(octet_length(to_json(excerpt)::text), 0) AS bytes \
           FROM annotations WHERE user_id = $1 AND ($2::uuid IS NULL OR book_id = $2) \
             AND NOT EXISTS (SELECT FROM books h WHERE h.id = book_id AND h.library_id = ANY($3)) \
           UNION ALL \
           SELECT book_id, 300 + COALESCE(octet_length(to_json(review)::text), 0) \
           FROM appreciations WHERE user_id = $1 AND ($2::uuid IS NULL OR book_id = $2) \
             AND NOT EXISTS (SELECT FROM books h WHERE h.id = book_id AND h.library_id = ANY($3))) \
         SELECT (COALESCE((SELECT sum(bytes) FROM x), 0) + COALESCE((SELECT sum( \
             octet_length(b.title) + COALESCE(octet_length(b.isbn), 0) \
             + COALESCE((SELECT sum(octet_length(a.name)) FROM book_authors l \
               JOIN authors a ON a.id = l.author_id WHERE l.book_id = b.id), 0) \
             + COALESCE((SELECT sum(octet_length(i.val)) FROM book_identifiers i \
               WHERE i.book_id = b.id), 0)) \
           FROM books b WHERE b.id IN (SELECT book_id FROM x)), 0))::int8",
    )
    .bind(user.id)
    .bind(book)
    .bind(&user.hidden)
    .fetch_one(&state.pool)
    .await
}

async fn collect(state: &AppState, user: &AuthUser, book: Option<Uuid>) -> Result<Read, AppError> {
    // One snapshot, so that the parts match each other.
    let mut tx = state.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let exported_at = sqlx::query_scalar(concat!("SELECT ", rfc3339!("now()")))
        .fetch_one(&mut *tx)
        .await?;
    let books: Vec<Book> = sqlx::query_as(
        "SELECT b.id, b.title, s.name AS series, p.name AS publisher, \
         CASE WHEN s.id IS NOT NULL THEN b.series_index END AS series_index, \
         ARRAY(SELECT a.name FROM book_authors ba JOIN authors a ON a.id = ba.author_id \
           WHERE ba.book_id = b.id AND ba.main \
         AND b.kind NOT IN ('newspaper', 'magazine') ORDER BY ba.position) AS authors, \
         (SELECT COALESCE(jsonb_object_agg(i.type, i.val), '{}') || CASE \
             WHEN b.isbn <> '' THEN jsonb_build_object('isbn', b.isbn) ELSE '{}' END \
           FROM book_identifiers i WHERE i.book_id = b.id) AS identifiers \
         FROM books b LEFT JOIN series s ON s.id = b.series_id \
         LEFT JOIN publishers p ON p.id = b.publisher_id \
         WHERE ($2::uuid IS NULL OR b.id = $2) AND b.library_id <> ALL($3) \
         AND (EXISTS (SELECT 1 FROM annotations x WHERE x.book_id = b.id AND x.user_id = $1) \
           OR EXISTS (SELECT 1 FROM appreciations x WHERE x.book_id = b.id AND x.user_id = $1)) \
         ORDER BY COALESCE(b.title_sort, b.title), b.id",
    )
    .bind(user.id)
    .bind(book)
    .bind(&user.hidden)
    .fetch_all(&mut *tx)
    .await?;
    let ratings: Vec<Rating> = sqlx::query_as(concat!(
        "SELECT book_id, criterion, format, rating, review, shared, ",
        rfc3339!("created_at"),
        " AS created_at, ",
        rfc3339!("updated_at"),
        " AS updated_at FROM appreciations \
         WHERE user_id = $1 AND ($2::uuid IS NULL OR book_id = $2) \
             AND NOT EXISTS (SELECT FROM books h WHERE h.id = book_id AND h.library_id = ANY($3)) \
         ORDER BY array_position(ARRAY['overall', 'writing', 'content'], criterion), format"
    ))
    .bind(user.id)
    .bind(book)
    .bind(&user.hidden)
    .fetch_all(&mut *tx)
    .await?;
    let annotations: Vec<Annotation> = sqlx::query_as(concat!(
        "SELECT book_id, format, location AS position, excerpt, note, color, shared, ",
        rfc3339!("created_at"),
        " AS created_at, ",
        rfc3339!("updated_at"),
        " AS updated_at FROM annotations a \
         WHERE user_id = $1 AND ($2::uuid IS NULL OR book_id = $2) \
             AND NOT EXISTS (SELECT FROM books h WHERE h.id = book_id AND h.library_id = ANY($3)) \
         ORDER BY format, a.created_at, id"
    ))
    .bind(user.id)
    .bind(book)
    .bind(&user.hidden)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Read {
        exported_at,
        books,
        ratings,
        annotations,
    })
}

impl Read {
    /// Puts notes and ratings with their books.
    fn sorted(self) -> Export {
        let mut books = self.books;
        let places: BTreeMap<Uuid, usize> =
            books.iter().enumerate().map(|(i, b)| (b.id, i)).collect();
        for rating in self.ratings {
            if let Some(i) = places.get(&rating.book_id) {
                books[*i].ratings.push(rating);
            }
        }
        for mut annotation in self.annotations {
            annotation.count_pages_from_one();
            if let Some(i) = places.get(&annotation.book_id) {
                books[*i].annotations.push(annotation);
            }
        }
        for book in &mut books {
            // Stable: those at the same place stay in the order they were made.
            book.annotations
                .sort_by_cached_key(|a| (a.format.clone(), a.order()));
        }
        Export {
            application: "Rayonne",
            version: 1,
            exported_at: self.exported_at,
            books,
        }
    }
}

impl Annotation {
    fn place(&self) -> Value {
        serde_json::from_str(self.position.get()).unwrap_or_default()
    }

    /// The reader counts the pages of comics from 0, and those of PDFs from 1.
    fn count_pages_from_one(&mut self) {
        if matches!(self.format.as_str(), "CBZ" | "CBR") {
            let mut place = self.place();
            if let Some(page) = place["page"].as_u64() {
                place["page"] = json!(page.saturating_add(1));
                self.position.0 = to_raw_value(&place).expect("a JSON value");
            }
        }
    }

    /// Sorts the annotations of a file from its beginning to its end.
    fn order(&self) -> Vec<u64> {
        let place = self.place();
        if let Some(cfi) = place["cfi"].as_str() {
            return cfi_steps(cfi);
        }
        // Heights are parts of the page, from its top.
        let top = place["rects"][0][1].as_f64().unwrap_or(0.0);
        let page = place["page"].as_u64().unwrap_or(0);
        vec![page, (top.max(0.0) * 1e6) as u64]
    }
}

/// The numbers of an EPUB CFI, which follow the order of the text. What is
/// between brackets only names elements.
fn cfi_steps(cfi: &str) -> Vec<u64> {
    let mut steps = Vec::new();
    let mut bracket = false;
    let mut number = String::new();
    for c in cfi.chars() {
        match c {
            '[' => bracket = true,
            ']' => bracket = false,
            '0'..='9' if !bracket => {
                number.push(c);
                continue;
            }
            _ => {}
        }
        if !number.is_empty() {
            steps.push(number.parse().unwrap_or(u64::MAX));
            number.clear();
        }
    }
    steps
}

// ----- Markdown ---------------------------------------------------------

fn markdown(export: &Export, lang: Lang) -> String {
    let say = |en: &'static str, fr: &'static str| match lang {
        Lang::En => en,
        Lang::Fr => fr,
    };
    let colon = say(":", " :");
    let day = |date: &str| date[..10].to_string();
    let mut out = String::new();
    // Writing to a String cannot fail.
    macro_rules! line {
        ($($arg:tt)*) => { let _ = writeln!(out, $($arg)*); };
    }

    line!("# {}\n", say("My reading notes", "Mes notes de lecture"));
    line!(
        "{} {}.",
        say("Exported from Rayonne on", "Export de Rayonne du"),
        day(&export.exported_at)
    );
    if export.books.is_empty() {
        line!(
            "\n{}",
            say(
                "No annotations, ratings or reviews.",
                "Aucune annotation, note ou critique."
            )
        );
    }
    for book in &export.books {
        line!("\n## {}", inline(&book.title));
        let mut details = Vec::new();
        if !book.authors.is_empty() {
            let label = say("Authors", "Auteurs");
            details.push((label, inline(&book.authors.join(", "))));
        }
        if let Some(series) = &book.series {
            let index = book.series_index.unwrap_or(1.0);
            details.push((
                say("Series", "Série"),
                format!("{} ({index})", inline(series)),
            ));
        }
        if let Some(publisher) = &book.publisher {
            details.push((say("Publisher", "Éditeur"), inline(publisher)));
        }
        if !book.identifiers.is_empty() {
            let all: Vec<String> = book
                .identifiers
                .iter()
                .map(|(kind, value)| inline(&format!("{kind} {value}")))
                .collect();
            details.push((say("Identifiers", "Identifiants"), all.join(", ")));
        }
        for (i, (label, value)) in details.iter().enumerate() {
            let gap = if i == 0 { "\n" } else { "" };
            line!("{gap}- {label}{colon} {value}");
        }

        if !book.ratings.is_empty() {
            line!("\n### {}", say("Ratings and reviews", "Notes et critiques"));
        }
        for rating in &book.ratings {
            let criterion = match rating.criterion.as_str() {
                "overall" => say("Overall", "Note globale"),
                "writing" => say("Writing", "Écriture"),
                "content" => say("Content", "Contenu"),
                _ => say("File quality", "Qualité du fichier"),
            };
            let format = rating.format.iter().map(|f| format!(" {}", inline(f)));
            line!(
                "\n**{criterion}{}{colon} {}/5** ({})",
                format.collect::<String>(),
                rating.rating,
                day(&rating.updated_at)
            );
            if let Some(review) = &rating.review {
                line!("\n{}", block(review, ""));
            }
        }

        if !book.annotations.is_empty() {
            line!("\n### Annotations");
        }
        for annotation in &book.annotations {
            if let Some(excerpt) = annotation.excerpt.as_deref().filter(|e| !e.is_empty()) {
                line!("\n{}", block(excerpt, "> "));
            }
            if let Some(note) = annotation.note.as_deref().filter(|n| !n.is_empty()) {
                line!("\n{}", block(note, ""));
            }
            let bookmark = annotation
                .excerpt
                .is_none()
                .then(|| say("Bookmark", "Marque-page"));
            let page = annotation.place()["page"].as_u64();
            let place: Vec<String> = [
                bookmark.map(str::to_string),
                Some(inline(&annotation.format)),
                page.map(|page| format!("page {page}")),
                Some(day(&annotation.created_at)),
            ]
            .into_iter()
            .flatten()
            .collect();
            line!("\n*{}*", place.join(" · "));
        }
    }
    out
}

/// Text on one line, without any Markdown or HTML meaning.
fn inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
    {
        if matches!(
            c,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '&' | '~'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Text of several lines: they are kept, and none becomes a heading or a list.
fn block(text: &str, prefix: &str) -> String {
    let lines = text.trim().lines().map(|line| {
        let line = inline(line);
        let digits = line.bytes().take_while(u8::is_ascii_digit).count();
        let marker = line.as_bytes().get(digits).copied();
        let line = match marker {
            Some(b'#' | b'-' | b'+' | b'=') if digits == 0 => format!("\\{line}"),
            Some(b'.' | b')') if digits > 0 => {
                format!("{}\\{}", &line[..digits], &line[digits..])
            }
            _ => line,
        };
        format!("{prefix}{line}").trim_end().to_string()
    });
    // Two spaces break the line inside a paragraph.
    let mut out = String::new();
    let lines: Vec<String> = lines.collect();
    for (i, line) in lines.iter().enumerate() {
        out.push_str(line);
        if let Some(next) = lines.get(i + 1) {
            let empty = |line: &str| line.len() <= prefix.trim_end().len();
            out.push_str(if empty(line) || empty(next) {
                "\n"
            } else {
                "  \n"
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use sqlx::PgPool;

    use super::*;
    use crate::test_support::{TestApp, Token};

    async fn text(app: &TestApp, who: &Token, query: &str) -> String {
        let (status, body) = app.get(who, &format!("/me/export?{query}")).await;
        assert_eq!(status, StatusCode::OK);
        String::from_utf8(body).unwrap()
    }

    #[sqlx::test]
    async fn a_user_gets_all_their_data_and_nothing_else(pool: PgPool) {
        let app = TestApp::new(pool.clone());
        let library = app.library().await;
        let book = app.book(library, "EPUB", b"x").await;
        let comic = app.book(library, "CBZ", b"x").await;
        let me = app.member(library, "read", false).await;
        let other = app.member(library, "admin", false).await;
        sqlx::query("UPDATE books SET title = 'The *Whale*', isbn = '978' WHERE id = $1")
            .bind(book)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO book_identifiers (book_id, type, val) VALUES ($1, 'doi', '10.1')")
            .bind(book)
            .execute(&pool)
            .await
            .unwrap();

        for (who, mark) in [(&me, "mine"), (&other, "theirs")] {
            // The later place is annotated first.
            for (cfi, excerpt) in [("/6/10!/4/2", "later"), ("/6/4[c12]!/4/20", "sooner")] {
                let new = json!({ "format": "EPUB", "location": { "cfi": format!("epubcfi({cfi})") },
                    "excerpt": format!("{mark} {excerpt}"), "note": "# not\na heading", "shared": true });
                app.post(who, &format!("/books/{book}/annotations"), new)
                    .await;
            }
            let bookmark = json!({ "format": "CBZ", "location": { "page": 0 } });
            app.post(who, &format!("/books/{comic}/annotations"), bookmark)
                .await;
            let rating = json!({ "rating": 4, "review": format!("{mark} review"), "shared": true });
            app.put_json(who, &format!("/books/{book}/appreciation"), rating)
                .await;
        }
        // What users wrote stays theirs when they lose access to the book.
        sqlx::query("UPDATE books SET deleted_at = now()")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM library_members")
            .execute(&pool)
            .await
            .unwrap();

        let all = app.get_json(&me, "/me/export").await;
        assert!(!all.to_string().contains("theirs"), "{all}");
        assert!(!all.to_string().contains("@example.org"), "{all}");
        let books = all["books"].as_array().unwrap();
        assert_eq!(books.len(), 2);
        let whale = books.iter().find(|b| b["title"] == "The *Whale*").unwrap();
        assert_eq!(
            whale["identifiers"],
            json!({ "doi": "10.1", "isbn": "978" })
        );
        assert_eq!(whale["ratings"][0]["rating"], 4);
        assert_eq!(whale["ratings"][0]["review"], "mine review");
        assert_eq!(whale["annotations"].as_array().unwrap().len(), 2);
        let first = &whale["annotations"][0];
        assert_eq!(first["excerpt"], "mine sooner");
        assert_eq!(first["position"]["cfi"], "epubcfi(/6/4[c12]!/4/20)");
        let date = first["created_at"].as_str().unwrap();
        assert!(date.len() == 20 && date.ends_with('Z'), "{date}");
        let comics = books.iter().find(|b| b["title"] != "The *Whale*").unwrap();
        assert_eq!(comics["annotations"][0]["position"]["page"], 1);

        let read = text(&app, &me, "format=markdown").await;
        assert!(!read.contains("theirs"), "{read}");
        for part in [
            "## The \\*Whale\\*\n\n- Identifiers: doi 10.1, isbn 978\n\n### Ratings",
            "**Overall: 4/5**",
            "\nmine review\n",
            "\n> mine sooner\n\n\\# not  \na heading\n\n*EPUB · ",
            "*Bookmark · CBZ · page 1 · ",
        ] {
            assert!(read.contains(part), "{part:?} in {read}");
        }
        let french = text(&app, &me, "format=markdown&lang=fr").await;
        assert!(french.contains("**Note globale : 4/5**"), "{french}");

        let one = text(&app, &me, &format!("book={comic}")).await;
        assert!(!one.contains("Whale") && one.contains("CBZ"), "{one}");
        let nobody = app.user().await;
        let none = text(&app, &nobody, &format!("book={book}")).await;
        assert!(none.contains("\"books\": []"), "{none}");
    }

    #[test]
    fn annotations_follow_the_text() {
        let order = |a: &str, b: &str| assert!(cfi_steps(a) < cfi_steps(b), "{a} {b}");
        order("epubcfi(/6/4!/4/2/1:9)", "epubcfi(/6/4!/4/2/1:10)");
        order("epubcfi(/6/4[z9]!/4)", "epubcfi(/6/14[a1]!/4)");
        order(
            "epubcfi(/6/4!/4/2,/1:0,/1:5)",
            "epubcfi(/6/4!/4/2,/1:3,/1:4)",
        );
    }

    #[test]
    fn text_keeps_its_lines_and_loses_its_markup() {
        assert_eq!(
            inline("a_b <i>\n[x](y) & c"),
            "a\\_b \\<i\\> \\[x\\](y) \\& c"
        );
        assert_eq!(block("1. a\n- b\n\n2024", ""), "1\\. a  \n\\- b\n\n2024");
        assert_eq!(block("a\n\nb\nc", "> "), "> a\n>\n> b  \n> c");
    }
}
