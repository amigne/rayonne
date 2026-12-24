//! Semantic search, state of the index, similar books and recommendations.

use axum::extract::{Path, Query, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::books::book_library;
use super::AppState;
use crate::auth::{self, AuthUser};
use crate::embed::{self, Embedder};
use crate::error::AppError;
use crate::vectors;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/libraries/:id/index", get(index_state).post(index_library))
        .route("/libraries/:id/search", get(search))
        .route("/libraries/:id/recommendations", get(recommendations))
        .route("/books/:id/similar", get(similar))
}

#[derive(sqlx::FromRow)]
struct IndexCounts {
    books: i64,
    books_done: i64,
    files: i64,
    texts_done: i64,
    vectors_done: i64,
    failures: i64,
}

/// Progress and problems of the background work on a library.
async fn index_state(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    let counts: IndexCounts = sqlx::query_as(
        "SELECT \
           (SELECT count(*) FROM books WHERE library_id = $1 AND deleted_at IS NULL) AS books, \
           (SELECT count(*) FROM books b JOIN book_embeddings e ON e.book_id = b.id \
            WHERE b.library_id = $1 AND b.deleted_at IS NULL) AS books_done, \
           count(*) AS files, \
           count(*) FILTER (WHERE f.text_key = f.object_key) AS texts_done, \
           count(*) FILTER (WHERE f.text_key = f.object_key \
             AND (f.vectors_key = f.text_key OR f.text_error IS NOT NULL)) AS vectors_done, \
           count(*) FILTER (WHERE f.text_error IS NOT NULL OR f.vectors_error IS NOT NULL) \
             AS failures \
         FROM book_formats f JOIN books b ON b.id = f.book_id \
         WHERE b.library_id = $1 AND b.deleted_at IS NULL AND f.object_key IS NOT NULL \
         AND f.format IN ('EPUB', 'PDF')",
    )
    .bind(library_id)
    .fetch_one(&state.pool)
    .await?;
    let failures: Vec<(Uuid, String, String, String)> = sqlx::query_as(
        "SELECT b.id, b.title, f.format, COALESCE(f.text_error, f.vectors_error) \
         FROM book_formats f JOIN books b ON b.id = f.book_id \
         WHERE b.library_id = $1 AND b.deleted_at IS NULL \
         AND (f.text_error IS NOT NULL OR f.vectors_error IS NOT NULL) \
         ORDER BY b.title, f.format LIMIT 100",
    )
    .bind(library_id)
    .fetch_all(&state.pool)
    .await?;
    let error: Option<String> = sqlx::query_scalar("SELECT error FROM embedding_space")
        .fetch_one(&state.pool)
        .await?;
    let embedder = Embedder::resolve(&state.settings).await?;

    let failures: Vec<Value> = failures
        .into_iter()
        .map(|(id, title, format, error)| {
            json!({ "id": id, "title": title, "format": format, "error": error })
        })
        .collect();
    Ok(Json(json!({
        "model": embedder.as_ref().map(|e| &e.model),
        "dimensions": embedder.as_ref().map(|e| e.dimensions),
        // Passages are only given to a local model.
        "passages": embedder.as_ref().is_some_and(Embedder::is_local),
        "error": embedder.as_ref().and(error),
        "books": { "done": counts.books_done, "total": counts.books },
        "texts": { "done": counts.texts_done, "total": counts.files },
        "vectors": { "done": counts.vectors_done, "total": counts.files },
        "failure_count": counts.failures,
        "failures": failures,
    })))
}

#[derive(Deserialize)]
struct IndexRequest {
    /// Start from scratch, instead of trying again what failed.
    #[serde(default)]
    all: bool,
}

/// Queues the files that failed, or the whole library.
async fn index_library(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
    Json(request): Json<IndexRequest>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    let mut tx = state.pool.begin().await?;
    if request.all {
        sqlx::query(
            "DELETE FROM book_embeddings e USING books b \
             WHERE b.id = e.book_id AND b.library_id = $1",
        )
        .bind(library_id)
        .execute(&mut *tx)
        .await?;
    }
    // Locks the files first, like the background work.
    sqlx::query(
        "UPDATE book_formats f SET vectors_key = NULL, vectors_error = NULL, text_error = NULL, \
         text_key = CASE WHEN $2 OR f.text_error IS NOT NULL THEN NULL ELSE f.text_key END \
         FROM books b WHERE b.id = f.book_id AND b.library_id = $1 \
         AND ($2 OR f.text_error IS NOT NULL OR f.vectors_error IS NOT NULL)",
    )
    .bind(library_id)
    .bind(request.all)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM passage_embeddings e USING books b \
         WHERE b.id = e.book_id AND b.library_id = $1 AND ($2 OR e.embedding IS NULL)",
    )
    .bind(library_id)
    .bind(request.all)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "ok": true })))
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

/// Books whose description or passages are closest to the meaning of the query.
async fn search(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
    Query(sq): Query<SearchQuery>,
) -> Result<Json<Value>, AppError> {
    auth::library_access(&state.pool, &user, library_id).await?;
    let limit = sq.limit.unwrap_or(20).clamp(1, 100);
    let query = sq.q.trim();
    if query.is_empty() {
        return Ok(Json(json!({ "results": [] })));
    }
    let embedder = Embedder::resolve(&state.settings)
        .await?
        .ok_or_else(|| AppError::BadRequest("recherche par le sens non configurée".to_string()))?;
    let vector = embed::to_pg(&embedder.query(query).await?);

    let mut tx = state.pool.begin().await?;
    if !vectors::hold_space(&mut tx, &embedder).await? {
        // The model was just changed: there are no vectors to compare with yet.
        return Ok(Json(json!({ "results": [], "model": embedder.model })));
    }
    // Go on through the index until enough passages of this library are found.
    sqlx::query(
        "SELECT set_config('hnsw.iterative_scan', 'relaxed_order', true), \
         set_config('hnsw.ef_search', '200', true)",
    )
    .execute(&mut *tx)
    .await?;
    let rows = sqlx::query_as::<_, (Uuid, String, Vec<String>, bool, f64)>(
        "WITH near_books AS MATERIALIZED ( \
           SELECT e.book_id, e.embedding <=> $2::halfvec AS dist \
           FROM book_embeddings e JOIN books b ON b.id = e.book_id \
           WHERE b.library_id = $1 AND b.deleted_at IS NULL \
           ORDER BY e.embedding <=> $2::halfvec LIMIT $3 \
         ), near_passages AS MATERIALIZED ( \
           SELECT e.book_id, e.embedding <=> $2::halfvec AS dist \
           FROM passage_embeddings e JOIN books b ON b.id = e.book_id \
           WHERE b.library_id = $1 AND b.deleted_at IS NULL AND e.embedding IS NOT NULL \
           ORDER BY e.embedding <=> $2::halfvec LIMIT 200 \
         ), best AS ( \
           SELECT book_id, min(dist) AS dist \
           FROM (TABLE near_books UNION ALL TABLE near_passages) n GROUP BY book_id \
         ) SELECT b.id, b.title, \
         ARRAY(SELECT a.name FROM book_authors ba JOIN authors a ON a.id = ba.author_id \
               WHERE ba.book_id = b.id ORDER BY ba.position), \
         b.has_cover, best.dist \
         FROM best JOIN books b ON b.id = best.book_id ORDER BY best.dist, b.id LIMIT $3",
    )
    .bind(library_id)
    .bind(vector)
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(Json(
        json!({ "results": to_results(rows), "model": embedder.model }),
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
         WHERE ref.book_id = $1 AND b.library_id = $2 AND b.deleted_at IS NULL \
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
           WHERE ap.user_id = $1 AND ap.rating >= 4 AND ap.criterion = 'overall' \
             AND b.library_id = $2 \
             AND b.deleted_at IS NULL \
         ), centroid AS ( SELECT avg(v) AS c FROM liked ) \
         SELECT b.id, b.title, \
           (SELECT COALESCE(array_agg(a.name ORDER BY ba.position), '{}') \
            FROM book_authors ba JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id), \
           b.has_cover, (e.embedding::vector <=> centroid.c)::float8 AS dist \
         FROM centroid, book_embeddings e JOIN books b ON b.id = e.book_id \
         WHERE b.library_id = $2 AND b.deleted_at IS NULL AND centroid.c IS NOT NULL \
           AND NOT EXISTS (SELECT 1 FROM appreciations ap \
                           WHERE ap.user_id = $1 AND ap.book_id = b.id \
                             AND ap.criterion <> 'ebook') \
         ORDER BY e.embedding::vector <=> centroid.c LIMIT $3",
    )
    .bind(user.id)
    .bind(library_id)
    .bind(limit)
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(json!({ "results": to_results(rows) })))
}
