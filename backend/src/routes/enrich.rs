//! Lot 4 — enrichissement de métadonnées par IA (admin de bibliothèque).

use axum::extract::{Path, State};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use uuid::Uuid;

use super::AppState;
use crate::ai::{self, AiConfig};
use crate::auth::{self, AuthUser};
use crate::error::AppError;

pub fn routes() -> Router<AppState> {
    Router::new().route("/books/:id/enrich", post(enrich_book))
}

/// Propose (et applique) un résumé et des étiquettes générés par IA.
/// Le résumé n'écrase pas une description existante ; les étiquettes sont ajoutées.
async fn enrich_book(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let (library_id, title, comments) = sqlx::query_as::<_, (Uuid, String, Option<String>)>(
        "SELECT library_id, title, comments FROM books WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(book_id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| AppError::BadRequest("livre introuvable".to_string()))?;

    auth::ensure_library_write(&state.pool, &user, library_id).await?;

    let cfg = AiConfig::resolve(&state.settings).await.ok_or_else(|| {
        AppError::BadRequest(
            "IA non configurée (clé Anthropic : réglage admin ou RAYONNE_ANTHROPIC_API_KEY)"
                .to_string(),
        )
    })?;

    let authors: Vec<String> = sqlx::query_scalar(
        "SELECT a.name FROM book_authors ba JOIN authors a ON a.id = ba.author_id \
         WHERE ba.book_id = $1 ORDER BY ba.position",
    )
    .bind(book_id)
    .fetch_all(&state.pool)
    .await?;

    let enrichment = ai::suggest(&cfg, &title, &authors, comments.as_deref())
        .await
        .map_err(AppError::from)?;

    // Applique le résumé seulement si la description est vide.
    let mut applied_summary = false;
    if comments.as_deref().unwrap_or("").trim().is_empty() {
        if let Some(summary) = &enrichment.summary {
            sqlx::query("UPDATE books SET comments = $2 WHERE id = $1")
                .bind(book_id)
                .bind(summary)
                .execute(&state.pool)
                .await?;
            applied_summary = true;
        }
    }

    // Étiquettes : ajout (upsert + lien).
    let mut added_tags = Vec::new();
    for tag in &enrichment.tags {
        let tag_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tags (library_id, name) VALUES ($1, $2) \
             ON CONFLICT (library_id, name) DO UPDATE SET name = EXCLUDED.name RETURNING id",
        )
        .bind(library_id)
        .bind(tag)
        .fetch_one(&state.pool)
        .await?;
        let inserted = sqlx::query(
            "INSERT INTO book_tags (book_id, tag_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(book_id)
        .bind(tag_id)
        .execute(&state.pool)
        .await?
        .rows_affected();
        if inserted > 0 {
            added_tags.push(tag.clone());
        }
    }

    Ok(Json(json!({
        "model": cfg.model,
        "summary": enrichment.summary,
        "tags": enrichment.tags,
        "applied": { "summary": applied_summary, "added_tags": added_tags },
    })))
}
