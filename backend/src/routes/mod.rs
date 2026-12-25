mod accounts;
mod admin;
mod annotations;
mod appreciations;
mod audit;
mod auth;
mod batches;
mod books;
mod catalogues;
pub mod edit;
mod export;
mod health;
mod libraries;
mod names;
mod opds;
pub mod openapi;
mod personal;
mod proposals;
mod reader;
mod recommendations;
mod search;
mod second_factor;
mod tokens;
mod trash;

use axum::http::{header, HeaderValue};
use axum::{middleware, Router};
use sqlx::PgPool;
use std::sync::Arc;
use tower_http::set_header::SetResponseHeader;

use crate::calibre_dir::CalibreDir;
use crate::comic::ComicCache;
use crate::ratelimit::RateLimiter;
use crate::settings::Settings;
use crate::sources::Pace;
use crate::storage::EncryptedStore;
use crate::web;

/// État partagé par les handlers.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub limiter: Arc<RateLimiter>,
    pub store: Arc<EncryptedStore>,
    pub settings: Arc<Settings>,
    pub comics: Arc<ComicCache>,
    pub exports: Arc<export::Exports>,
    /// Spaces the requests to Open Library out.
    pub pace: Arc<Pace>,
    /// Taille maximale d'un upload de livre, en octets (pour les messages d'erreur).
    pub max_upload_bytes: usize,
    /// Folder allowed for Calibre imports by server path, if enabled.
    pub calibre_dir: Option<CalibreDir>,
}

/// Construit le routeur complet : API sous `/api`, interface web en secours.
pub fn router(
    pool: PgPool,
    store: Arc<EncryptedStore>,
    settings: Arc<Settings>,
    pace: Arc<Pace>,
    max_upload_bytes: usize,
    calibre_dir: Option<CalibreDir>,
) -> Router {
    let state = AppState {
        pool,
        limiter: Arc::new(RateLimiter::new()),
        store,
        settings,
        comics: Arc::default(),
        exports: Arc::default(),
        pace,
        max_upload_bytes,
        calibre_dir,
    };

    let api = Router::new()
        .merge(health::routes())
        .merge(auth::routes())
        .merge(accounts::routes())
        .merge(admin::routes())
        .merge(audit::routes())
        .merge(libraries::routes())
        .merge(books::routes(max_upload_bytes))
        .merge(catalogues::routes())
        .merge(edit::routes())
        .merge(trash::routes())
        .merge(reader::routes())
        .merge(recommendations::routes())
        .merge(annotations::routes())
        .merge(appreciations::routes())
        .merge(personal::routes())
        .merge(tokens::routes())
        .merge(opds::routes())
        .merge(openapi::routes())
        .merge(search::routes())
        .merge(second_factor::routes())
        .merge(proposals::routes())
        .merge(batches::routes())
        .merge(names::routes())
        .merge(export::routes())
        .fallback(crate::error::no_route)
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            crate::audit::record,
        ))
        .layer(middleware::map_response(crate::error::with_code))
        .with_state(state);

    // L'interface est une SPA : `index.html` ne doit pas rester figé dans le
    // cache du navigateur (sinon un déploiement n'est pas visible tant que le
    // cache n'est pas vidé). On le sert en `no-cache` (revalidation à chaque
    // visite) ; les assets, nommés par hachage, restent cacheables.
    let static_service = SetResponseHeader::overriding(
        web::static_service(),
        header::CACHE_CONTROL,
        |res: &axum::http::Response<_>| {
            let is_html = res
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("text/html"));
            is_html.then(|| HeaderValue::from_static("no-cache"))
        },
    );

    Router::new()
        .nest("/api", api)
        .fallback_service(static_service)
}
