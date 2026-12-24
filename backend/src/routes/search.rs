//! Lot 4 — recherche sémantique, livres similaires et recommandations.

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::AppState;
use crate::auth::{self, AuthUser};
use crate::embed;
use crate::error::AppError;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/libraries/:id/index", post(index_library))
        .route("/libraries/:id/search", get(search))
        .route("/libraries/:id/recommendations", get(recommendations))
        .route("/books/:id/similar", get(similar))
}

async fn book_library(pool: &sqlx::PgPool, book_id: Uuid) -> Result<Uuid, AppError> {
    sqlx::query_scalar("SELECT library_id FROM books WHERE id = $1")
        .bind(book_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::BadRequest("livre introuvable".to_string()))
}

/// Texte représentatif d'un livre pour l'embedding.
fn book_text(title: &str, authors: &[String], tags: &[String], comments: Option<&str>) -> String {
    let mut parts = vec![title.to_string()];
    if !authors.is_empty() {
        parts.push(authors.join(", "));
    }
    if !tags.is_empty() {
        parts.push(tags.join(", "));
    }
    if let Some(c) = comments {
        if !c.is_empty() {
            parts.push(c.to_string());
        }
    }
    parts.join(". ")
}

/// (Ré)indexe les livres de la bibliothèque dépourvus d'embedding.
async fn index_library(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    let (indexed, model) = index_books(&state, library_id, None).await?;
    Ok(Json(json!({ "indexed": indexed, "model": model })))
}

/// Computes the missing vectors of a library, or of one of its books.
/// Returns the number of indexed books and the model used.
pub async fn index_books(
    state: &AppState,
    library_id: Uuid,
    only: Option<Uuid>,
) -> Result<(usize, String), AppError> {
    let rows = sqlx::query_as::<_, (Uuid, String, Option<String>, Vec<String>, Vec<String>)>(
        "SELECT b.id, b.title, b.comments, \
         COALESCE(array_agg(DISTINCT a.name) FILTER (WHERE a.name IS NOT NULL), '{}') AS authors, \
         COALESCE(array_agg(DISTINCT t.name) FILTER (WHERE t.name IS NOT NULL), '{}') AS tags \
         FROM books b \
         LEFT JOIN book_embeddings e ON e.book_id = b.id \
         LEFT JOIN book_authors ba ON ba.book_id = b.id LEFT JOIN authors a ON a.id = ba.author_id \
         LEFT JOIN book_tags bt ON bt.book_id = b.id LEFT JOIN tags t ON t.id = bt.tag_id \
         WHERE b.library_id = $1 AND e.book_id IS NULL AND ($2::uuid IS NULL OR b.id = $2) \
         GROUP BY b.id",
    )
    .bind(library_id)
    .bind(only)
    .fetch_all(&state.pool)
    .await?;

    let embedder = embed::Embedder::resolve(&state.settings).await;
    let model = embedder.model_name();
    let mut indexed = 0usize;

    for chunk in rows.chunks(64) {
        let ids: Vec<Uuid> = chunk.iter().map(|r| r.0).collect();
        let texts: Vec<String> = chunk
            .iter()
            .map(|(_, title, comments, authors, tags)| {
                book_text(title, authors, tags, comments.as_deref())
            })
            .collect();
        let vectors = embedder.embed(&texts).await.map_err(AppError::from)?;
        for (id, vector) in ids.iter().zip(vectors.iter()) {
            sqlx::query(
                "INSERT INTO book_embeddings (book_id, model, dim, embedding) \
                 VALUES ($1, $2, $3, $4::halfvec) \
                 ON CONFLICT (book_id) DO UPDATE SET model = EXCLUDED.model, \
                 dim = EXCLUDED.dim, embedding = EXCLUDED.embedding, updated_at = now()",
            )
            .bind(id)
            .bind(&model)
            .bind(embed::EMBED_DIM as i32)
            .bind(embed::to_pg(vector))
            .execute(&state.pool)
            .await?;
            indexed += 1;
        }
    }

    Ok((indexed, model.to_string()))
}

fn to_results(rows: Vec<(Uuid, String, Vec<String>, bool, f64)>) -> Vec<Value> {
    rows.into_iter()
        .map(|(id, title, authors, has_cover, dist)| {
            json!({
                "id": id,
                "title": title,
                "authors": authors,
                "has_cover": has_cover,
                "score": 1.0 - dist,
            })
        })
        .collect()
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
    limit: Option<i64>,
}

/// Recherche sémantique : embedding de la requête, plus proches voisins cosinus.
async fn search(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
    Query(sq): Query<SearchQuery>,
) -> Result<Json<Value>, AppError> {
    auth::library_access(&state.pool, &user, library_id).await?;
    let limit = sq.limit.unwrap_or(20).clamp(1, 100);

    let embedder = embed::Embedder::resolve(&state.settings).await;
    let vectors = embedder
        .embed(std::slice::from_ref(&sq.q))
        .await
        .map_err(AppError::from)?;
    let qv = vectors
        .into_iter()
        .next()
        .ok_or_else(|| AppError::Internal("embedding de requête vide".to_string()))?;

    let rows = sqlx::query_as::<_, (Uuid, String, Vec<String>, bool, f64)>(
        "SELECT b.id, b.title, \
         (SELECT COALESCE(array_agg(a.name ORDER BY ba.position), '{}') \
          FROM book_authors ba JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id), \
         b.has_cover, (e.embedding <=> $2::halfvec)::float8 AS dist \
         FROM book_embeddings e JOIN books b ON b.id = e.book_id \
         WHERE b.library_id = $1 ORDER BY e.embedding <=> $2::halfvec LIMIT $3",
    )
    .bind(library_id)
    .bind(embed::to_pg(&qv))
    .bind(limit)
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(
        json!({ "results": to_results(rows), "model": embedder.model_name() }),
    ))
}

#[derive(Deserialize)]
struct LimitQuery {
    limit: Option<i64>,
}

/// Livres similaires : plus proches voisins de l'embedding du livre donné.
async fn similar(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Query(lq): Query<LimitQuery>,
) -> Result<Json<Value>, AppError> {
    let library_id = book_library(&state.pool, book_id).await?;
    auth::library_access(&state.pool, &user, library_id).await?;
    let limit = lq.limit.unwrap_or(10).clamp(1, 50);

    let rows = sqlx::query_as::<_, (Uuid, String, Vec<String>, bool, f64)>(
        "SELECT b.id, b.title, \
         (SELECT COALESCE(array_agg(a.name ORDER BY ba.position), '{}') \
          FROM book_authors ba JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id), \
         b.has_cover, (e.embedding <=> ref.embedding)::float8 AS dist \
         FROM book_embeddings ref \
         JOIN book_embeddings e ON e.book_id <> ref.book_id \
         JOIN books b ON b.id = e.book_id \
         WHERE ref.book_id = $1 AND b.library_id = $2 \
         ORDER BY e.embedding <=> ref.embedding LIMIT $3",
    )
    .bind(book_id)
    .bind(library_id)
    .bind(limit)
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(json!({ "results": to_results(rows) })))
}

/// Recommandations : centroïde des livres bien notés (≥ 4) par l'utilisateur,
/// puis plus proches voisins non encore appréciés.
async fn recommendations(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
    Query(lq): Query<LimitQuery>,
) -> Result<Json<Value>, AppError> {
    auth::library_access(&state.pool, &user, library_id).await?;
    let limit = lq.limit.unwrap_or(10).clamp(1, 50);

    let rows = sqlx::query_as::<_, (Uuid, String, Vec<String>, bool, f64)>(
        "WITH liked AS ( \
           SELECT e.embedding::vector AS v FROM appreciations ap \
           JOIN book_embeddings e ON e.book_id = ap.book_id \
           JOIN books b ON b.id = ap.book_id \
           WHERE ap.user_id = $1 AND ap.rating >= 4 AND b.library_id = $2 \
         ), centroid AS ( SELECT avg(v) AS c FROM liked ) \
         SELECT b.id, b.title, \
           (SELECT COALESCE(array_agg(a.name ORDER BY ba.position), '{}') \
            FROM book_authors ba JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id), \
           b.has_cover, (e.embedding::vector <=> centroid.c)::float8 AS dist \
         FROM centroid, book_embeddings e JOIN books b ON b.id = e.book_id \
         WHERE b.library_id = $2 AND centroid.c IS NOT NULL \
           AND NOT EXISTS (SELECT 1 FROM appreciations ap \
                           WHERE ap.user_id = $1 AND ap.book_id = b.id) \
         ORDER BY e.embedding::vector <=> centroid.c LIMIT $3",
    )
    .bind(user.id)
    .bind(library_id)
    .bind(limit)
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(json!({ "results": to_results(rows) })))
}
