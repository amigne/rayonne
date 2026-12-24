//! Catalogue OPDS 1.2 en lecture (navigation + acquisition).
//!
//! Authentification : Bearer (session ou jeton d'API) ou Basic dont le mot de
//! passe est un jeton d'API personnel (les lecteurs OPDS externes utilisent Basic).

use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use sqlx::PgPool;
use uuid::Uuid;

use super::AppState;
use crate::auth::{self, ReaderUser};
use crate::error::AppError;

const NAV: &str = "application/atom+xml;profile=opds-catalog;kind=navigation";
const ACQ: &str = "application/atom+xml;profile=opds-catalog;kind=acquisition";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/opds", get(root))
        .route("/opds/libraries/:id", get(library_feed))
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn atom(body: String) -> Response {
    (
        [(header::CONTENT_TYPE, "application/atom+xml;charset=utf-8")],
        body,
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
        "MOBI" => "application/x-mobipocket-ebook",
        "AZW3" => "application/vnd.amazon.ebook",
        "TXT" => "text/plain",
        _ => "application/octet-stream",
    }
}

async fn root(
    State(state): State<AppState>,
    ReaderUser(user): ReaderUser,
) -> Result<Response, AppError> {
    let libs: Vec<(Uuid, String)> = if user.is_global_admin {
        sqlx::query_as("SELECT id, name FROM libraries ORDER BY name")
            .fetch_all(&state.pool)
            .await?
    } else {
        sqlx::query_as(
            "SELECT l.id, l.name FROM libraries l \
             JOIN library_members m ON m.library_id = l.id WHERE m.user_id = $1 ORDER BY l.name",
        )
        .bind(user.id)
        .fetch_all(&state.pool)
        .await?
    };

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
    title: String,
    comments: Option<String>,
    has_cover: bool,
    updated: Option<String>,
    authors: Vec<String>,
}

async fn library_feed(
    State(state): State<AppState>,
    ReaderUser(user): ReaderUser,
    Path(library_id): Path<Uuid>,
) -> Result<Response, AppError> {
    let (_role, can_download) = auth::library_access(&state.pool, &user, library_id).await?;

    let name: String = sqlx::query_scalar("SELECT name FROM libraries WHERE id = $1")
        .bind(library_id)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| AppError::BadRequest("bibliothèque introuvable".to_string()))?;

    let books: Vec<FeedBook> = sqlx::query_as(
        "SELECT b.id, b.title, b.comments, b.has_cover, \
         to_char(b.last_modified AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS updated, \
         COALESCE((SELECT array_agg(a.name ORDER BY ba.position) FROM book_authors ba \
           JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id), '{}') AS authors \
         FROM books b WHERE b.library_id = $1 AND b.deleted_at IS NULL ORDER BY b.title",
    )
    .bind(library_id)
    .fetch_all(&state.pool)
    .await?;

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
    x.push_str(&format!(
        "<link rel=\"self\" href=\"/api/opds/libraries/{library_id}\" type=\"{ACQ}\"/>\n"
    ));
    x.push_str(&format!(
        "<link rel=\"start\" href=\"/api/opds\" type=\"{NAV}\"/>\n"
    ));

    for b in books {
        let formats: Vec<String> = sqlx::query_scalar(
            "SELECT format FROM book_formats WHERE book_id = $1 ORDER BY format",
        )
        .bind(b.id)
        .fetch_all(&state.pool)
        .await?;

        x.push_str("<entry>\n");
        x.push_str(&format!("<title>{}</title>\n", esc(&b.title)));
        x.push_str(&format!("<id>urn:rayonne:book:{}</id>\n", b.id));
        x.push_str(&format!(
            "<updated>{}</updated>\n",
            b.updated.as_deref().unwrap_or(&now)
        ));
        for a in &b.authors {
            x.push_str(&format!("<author><name>{}</name></author>\n", esc(a)));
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
        for f in formats.iter().filter(|_| can_download) {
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
    Ok(atom(x))
}
