mod admin;
mod auth;
mod health;
mod libraries;

use axum::Router;
use sqlx::PgPool;
use std::sync::Arc;

use crate::ratelimit::RateLimiter;
use crate::web;

/// État partagé par les handlers.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub limiter: Arc<RateLimiter>,
}

/// Construit le routeur complet : API sous `/api`, interface web en secours.
pub fn router(pool: PgPool) -> Router {
    let state = AppState {
        pool,
        limiter: Arc::new(RateLimiter::new()),
    };

    let api = Router::new()
        .merge(health::routes())
        .merge(auth::routes())
        .merge(admin::routes())
        .merge(libraries::routes())
        .with_state(state);

    Router::new()
        .nest("/api", api)
        .fallback_service(web::static_service())
}
