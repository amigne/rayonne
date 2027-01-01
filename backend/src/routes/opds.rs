//! OPDS 1.2 catalogue, to read only (navigation and acquisition).
//!
//! Authentication: Bearer (session or API token), or Basic with a personal API token as
//! password, which is what reading applications use.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use serde::Deserialize;
use serde_json::Value;
use sqlx::types::Json as Jsonb;
use sqlx::PgPool;
use uuid::Uuid;

use super::AppState;
use crate::auth::{self, ReaderUser};
use crate::comic::Sent;
use crate::error::AppError;
use crate::issues::{ISSUE, PERIODICAL};
use crate::kind::Kind;

const NAV: &str = "application/atom+xml;profile=opds-catalog;kind=navigation";
const ACQ: &str = "application/atom+xml;profile=opds-catalog;kind=acquisition";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/opds", get(root))
        .route("/opds/libraries/:id", get(library_feed))
}

/// Books in a page of the feed of a library.
const PAGE: i64 = 100;
/// What is said of a book. The rest is on its page.
const MAX_SUMMARY_CHARS: i32 = 5000;
const MAX_NAMES: i64 = 20;
/// More than a page takes with these limits, and with the longest names and titles.
const MAX_PAGE_BYTES: i64 = 16 << 20;

/// Text for XML, without the characters that it refuses.
fn esc(s: &str) -> String {
    let allowed = |c: &char| match c {
        '\t' | '\n' | '\r' => true,
        '\u{fffe}' | '\u{ffff}' => false,
        c => *c >= ' ',
    };
    let text: String = s.chars().filter(allowed).collect();
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn atom(body: impl Into<Body>) -> Response {
    (
        [(header::CONTENT_TYPE, "application/atom+xml;charset=utf-8")],
        body.into(),
    )
        .into_response()
}

async fn now_iso(pool: &PgPool) -> Result<String, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')",
    )
    .fetch_one(pool)
    .await?)
}

fn content_type(format: &str) -> &'static str {
    match format.to_uppercase().as_str() {
        "EPUB" => "application/epub+zip",
        "PDF" => "application/pdf",
        "CBZ" => "application/vnd.comicbook+zip",
        "CBR" => "application/vnd.comicbook-rar",
        "MOBI" | "PRC" => "application/x-mobipocket-ebook",
        "AZW3" | "AZW" => "application/vnd.amazon.ebook",
        "TXT" => "text/plain",
        _ => "application/octet-stream",
    }
}

async fn root(
    State(state): State<AppState>,
    ReaderUser(user): ReaderUser,
) -> Result<Response, AppError> {
    let libs: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT l.id, l.name FROM libraries l \
         JOIN library_members m ON m.library_id = l.id \
         WHERE m.user_id = $1 AND ($2::uuid[] IS NULL OR l.id = ANY($2)) ORDER BY l.name",
    )
    .bind(user.id)
    .bind(user.only_libraries())
    .fetch_all(&state.pool)
    .await?;

    let now = now_iso(&state.pool).await?;
    let mut x = String::new();
    x.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    x.push_str(
        "<feed xmlns=\"http://www.w3.org/2005/Atom\" \
         xmlns:opds=\"http://opds-spec.org/2010/catalog\">\n",
    );
    x.push_str("<id>urn:rayonne:root</id>\n<title>Rayonne</title>\n");
    x.push_str(&format!("<updated>{now}</updated>\n"));
    x.push_str(&format!(
        "<link rel=\"self\" href=\"/api/opds\" type=\"{NAV}\"/>\n"
    ));
    x.push_str(&format!(
        "<link rel=\"start\" href=\"/api/opds\" type=\"{NAV}\"/>\n"
    ));
    for (id, name) in libs {
        x.push_str("<entry>\n");
        x.push_str(&format!("<title>{}</title>\n", esc(&name)));
        x.push_str(&format!("<id>urn:rayonne:library:{id}</id>\n"));
        x.push_str(&format!("<updated>{now}</updated>\n"));
        x.push_str(&format!(
            "<link rel=\"subsection\" href=\"/api/opds/libraries/{id}\" type=\"{ACQ}\"/>\n"
        ));
        x.push_str("</entry>\n");
    }
    x.push_str("</feed>\n");
    Ok(atom(x))
}

#[derive(sqlx::FromRow)]
struct FeedBook {
    id: Uuid,
    kind: Kind,
    title: String,
    comments: Option<String>,
    has_cover: bool,
    updated: Option<String>,
    authors: Vec<String>,
    formats: Vec<String>,
    /// Only for newspapers and magazines.
    issue: Option<Jsonb<Value>>,
    /// Who else took part.
    others: Vec<String>,
}

#[derive(Deserialize)]
struct Page {
    /// From 1.
    page: Option<i64>,
}

async fn library_feed(
    State(state): State<AppState>,
    ReaderUser(user): ReaderUser,
    Path(library_id): Path<Uuid>,
    Query(query): Query<Page>,
) -> Result<Response, AppError> {
    let (_role, can_download) = auth::library_access(&state.pool, &user, library_id).await?;

    let name: String = sqlx::query_scalar("SELECT name FROM libraries WHERE id = $1")
        .bind(library_id)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| AppError::rejected("library_not_found", "no such library"))?;

    let room = state.comics.list_room(user.who(), MAX_PAGE_BYTES).await?;
    let page = query.page.unwrap_or(1).clamp(1, i64::MAX / PAGE);
    // One more tells whether there is another page.
    let mut books: Vec<FeedBook> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT b.id, b.kind, CASE WHEN {PERIODICAL} THEN {ISSUE} END AS issue, b.title, \
         left(b.comments, $4) || CASE WHEN length(b.comments) > $4 THEN '…' ELSE '' END AS comments, \
         b.has_cover, \
         to_char(b.last_modified AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS updated, \
         ARRAY(SELECT a.name FROM book_authors ba JOIN authors a ON a.id = ba.author_id \
               WHERE ba.book_id = b.id AND ba.main AND b.kind NOT IN ('newspaper', 'magazine') \
               ORDER BY ba.position LIMIT $5) AS authors, \
         ARRAY(SELECT a.name FROM book_authors bo JOIN authors a ON a.id = bo.author_id \
               WHERE bo.book_id = b.id AND NOT bo.main ORDER BY bo.position LIMIT $5) AS others, \
         ARRAY(SELECT f.format FROM book_formats f WHERE f.book_id = b.id ORDER BY f.format) AS formats \
         FROM books b WHERE b.library_id = $1 AND b.deleted_at IS NULL \
         ORDER BY b.title, b.id LIMIT $2 OFFSET $3"
    )))
    .bind(library_id)
    .bind(PAGE + 1)
    .bind((page - 1) * PAGE)
    .bind(MAX_SUMMARY_CHARS)
    .bind(MAX_NAMES)
    .fetch_all(&state.pool)
    .await?;

    let has_more = books.len() as i64 > PAGE;
    books.truncate(PAGE as usize);

    let now = now_iso(&state.pool).await?;
    let mut x = String::new();
    x.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    x.push_str(
        "<feed xmlns=\"http://www.w3.org/2005/Atom\" \
         xmlns:opds=\"http://opds-spec.org/2010/catalog\">\n",
    );
    x.push_str(&format!("<id>urn:rayonne:library:{library_id}</id>\n"));
    x.push_str(&format!("<title>{}</title>\n", esc(&name)));
    x.push_str(&format!("<updated>{now}</updated>\n"));
    let mut link = |rel: &str, page: i64| {
        let query = match page {
            1 => String::new(),
            page => format!("?page={page}"),
        };
        x.push_str(&format!(
            "<link rel=\"{rel}\" href=\"/api/opds/libraries/{library_id}{query}\" type=\"{ACQ}\"/>\n"
        ));
    };
    link("self", page);
    if page > 1 {
        link("first", 1);
        link("previous", page - 1);
    }
    if has_more {
        link("next", page + 1);
    }
    x.push_str(&format!(
        "<link rel=\"start\" href=\"/api/opds\" type=\"{NAV}\"/>\n"
    ));

    for b in books {
        x.push_str("<entry>\n");
        x.push_str(&format!("<title>{}</title>\n", esc(&b.title)));
        x.push_str(&format!("<id>urn:rayonne:book:{}</id>\n", b.id));
        x.push_str(&format!(
            "<updated>{}</updated>\n",
            b.updated.as_deref().unwrap_or(&now)
        ));
        x.push_str(&format!(
            "<category scheme=\"urn:rayonne:type\" term=\"{}\"/>\n",
            b.kind.name()
        ));
        for (field, scheme) in [
            ("publication", "publication"),
            ("frequency", "frequency"),
            ("number", "issue-number"),
            ("date", "issue-date"),
            ("edition", "issue-edition"),
        ] {
            if let Some(value) = b.issue.as_ref().and_then(|issue| issue[field].as_str()) {
                let value = esc(value);
                x.push_str(&format!(
                    "<category scheme=\"urn:rayonne:{scheme}\" term=\"{value}\"/>\n"
                ));
            }
        }
        let authors = b.authors.iter().map(|name| ("author", name));
        for (element, name) in authors.chain(b.others.iter().map(|name| ("contributor", name))) {
            let name = esc(name);
            x.push_str(&format!("<{element}><name>{name}</name></{element}>\n"));
        }
        if let Some(c) = &b.comments {
            x.push_str(&format!("<summary type=\"text\">{}</summary>\n", esc(c)));
        }
        if b.has_cover {
            x.push_str(&format!(
                "<link rel=\"http://opds-spec.org/image\" href=\"/api/books/{}/cover\" type=\"image/jpeg\"/>\n",
                b.id
            ));
        }
        // Acquisition links lead to downloads, which need the matching right.
        for f in b.formats.iter().filter(|_| can_download) {
            x.push_str(&format!(
                "<link rel=\"http://opds-spec.org/acquisition\" href=\"/api/books/{}/formats/{}\" type=\"{}\"/>\n",
                b.id,
                f,
                content_type(f)
            ));
        }
        x.push_str("</entry>\n");
    }
    x.push_str("</feed>\n");
    Ok(atom(Sent::keep(x.into_bytes(), room).body()))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use sqlx::PgPool;

    use super::PAGE;
    use crate::test_support::TestApp;

    #[sqlx::test]
    async fn long_texts_are_cut(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let reader = app.member(library, "read", true).await;
        sqlx::query(
            "WITH b AS (INSERT INTO books (library_id, title, comments) VALUES \
               ($1, 'Long', repeat(chr(34), 500000)), ($1, 'Short', 'All of it') RETURNING id, title), \
             a AS (INSERT INTO authors (library_id, name) \
               SELECT $1, 'Name ' || n FROM generate_series(1, 50) n RETURNING id) \
             INSERT INTO book_authors (book_id, author_id, position, main) \
             SELECT b.id, a.id, row_number() OVER (), true FROM a, b WHERE b.title = 'Long'",
        )
        .bind(library)
        .execute(&app.pool)
        .await
        .unwrap();
        let path = format!("/opds/libraries/{library}");
        let (status, body) = app.get(&reader, &path).await;
        assert_eq!(status, StatusCode::OK);
        let feed = String::from_utf8(body).unwrap();
        assert!(feed.len() < 40_000, "{}", feed.len());
        assert_eq!(feed.matches("&quot;").count(), 5000);
        assert!(feed.contains("&quot;…</summary>") && feed.contains(">All of it</summary>"));
        assert_eq!(feed.matches("<author>").count(), 20);
    }

    #[sqlx::test]
    async fn a_large_library_has_pages_of_valid_xml(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let reader = app.member(library, "read", true).await;
        sqlx::query(
            "INSERT INTO books (library_id, title) \
             SELECT $1, 'Same' || chr(7) || ' & title' FROM generate_series(1, $2)",
        )
        .bind(library)
        .bind(2 * PAGE + 1)
        .execute(&app.pool)
        .await
        .unwrap();

        let mut next = Some(format!("/opds/libraries/{library}"));
        let (mut sizes, mut all) = (Vec::new(), std::collections::HashSet::new());
        while let Some(path) = next.take() {
            let (status, feed) = app.get(&reader, &path).await;
            assert_eq!(status, StatusCode::OK);
            let feed = String::from_utf8(feed).unwrap();
            let feed = crate::xml::parse(&feed).unwrap();
            let named = |name| {
                feed.descendants()
                    .filter(move |n| n.tag_name().name() == name)
            };
            sizes.push(named("entry").count() as i64);
            all.extend(named("id").filter_map(|n| n.text()).map(str::to_string));
            let titles = named("title").filter(|n| n.text() == Some("Same & title"));
            assert_eq!(titles.count() as i64, *sizes.last().unwrap());
            let link = |rel| named("link").find(move |n| n.attribute("rel") == Some(rel));
            assert_eq!(link("previous").is_some(), sizes.len() > 1);
            let href = link("next").and_then(|n| n.attribute("href"));
            next = href.map(|href| href.trim_start_matches("/api").to_string());
        }
        assert_eq!(sizes, [PAGE, PAGE, 1]);
        // Those of the feed too.
        assert_eq!(all.len() as i64, 2 * PAGE + 2);
        let (status, _) = app
            .get(&reader, &format!("/opds/libraries/{library}?page=99"))
            .await;
        assert_eq!(status, StatusCode::OK);
    }
}
