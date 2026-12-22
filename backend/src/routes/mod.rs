mod admin;
mod annotations;
mod auth;
mod books;
mod enrich;
mod health;
mod libraries;
mod opds;
mod openapi;
mod search;
mod tokens;

use axum::Router;
use sqlx::PgPool;
use std::sync::Arc;

use crate::embed::Embedder;
use crate::ratelimit::RateLimiter;
use crate::settings::Settings;
use crate::storage::EncryptedStore;
use crate::web;

/// État partagé par les handlers.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub limiter: Arc<RateLimiter>,
    pub store: Arc<EncryptedStore>,
    pub embedder: Arc<Embedder>,
    pub settings: Arc<Settings>,
}

/// Construit le routeur complet : API sous `/api`, interface web en secours.
pub fn router(
    pool: PgPool,
    store: Arc<EncryptedStore>,
    embedder: Arc<Embedder>,
    settings: Arc<Settings>,
) -> Router {
    let state = AppState {
        pool,
        limiter: Arc::new(RateLimiter::new()),
        store,
        embedder,
        settings,
    };

    let api = Router::new()
        .merge(health::routes())
        .merge(auth::routes())
        .merge(admin::routes())
        .merge(libraries::routes())
        .merge(books::routes())
        .merge(annotations::routes())
        .merge(tokens::routes())
        .merge(opds::routes())
        .merge(openapi::routes())
        .merge(search::routes())
        .merge(enrich::routes())
        .with_state(state);

    Router::new()
        .nest("/api", api)
        .fallback_service(web::static_service())
}
