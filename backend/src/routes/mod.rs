mod accounts;
mod admin;
pub mod annotations;
mod appreciations;
mod audit;
mod auth;
mod batches;
pub mod books;
mod catalogues;
mod cleaning;
mod completion;
mod contents;
mod covers;
pub mod edit;
mod edits;
mod export;
mod health;
mod hidden;
mod issues;
mod libraries;
mod many;
pub mod mcp;
mod modules;
mod moves;
mod names;
mod oauth;
mod opds;
pub mod openapi;
pub mod passwords;
mod personal;
mod proposals;
mod reader;
mod recommendations;
mod scans;
mod search;
mod second_factor;
mod tokens;
pub mod trash;
pub mod v1;

pub use admin::keep_removing_invitations;

use axum::http::{header, HeaderValue};
use axum::{middleware, Router};
use sqlx::PgPool;
use std::sync::Arc;
use std::time::Duration;
use tower_http::set_header::SetResponseHeader;

use crate::calibre_dir::CalibreDir;
use crate::comic::ComicCache;
use crate::config::Programs;
use crate::ratelimit::{RateLimiter, TokenRate};
use crate::settings::Settings;
use crate::sources::Pace;
use crate::storage::EncryptedStore;
use crate::web;

/// Characters that a token reads in an hour: some books. A library is not copied that way.
const TEXT_EACH_HOUR: f64 = 3_000_000.0;
/// Enough to see that someone tries addresses at random.
pub const UNKNOWN_EACH_HOUR: f64 = 60.0;

/// Far more than someone types.
const PASSWORDS_EACH_MINUTE: u32 = 20;

/// What all handlers share.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    /// Of the checks of passwords.
    pub limiter: Arc<RateLimiter>,
    /// Of the addresses without an account.
    pub unknown_limiter: Arc<RateLimiter>,
    /// Checks of the password of each account, right ones too: they take processors.
    pub password_rate: Arc<TokenRate>,
    /// Apart, so that they cannot make those above be forgotten.
    pub registrations: Arc<RateLimiter>,
    /// Entries of the audit log about sign-ins to accounts that do not exist.
    pub unknown_rate: Arc<TokenRate>,
    /// Of the API tokens.
    pub token_rate: Arc<TokenRate>,
    /// Characters of documents that each of them reads.
    pub text_rate: Arc<TokenRate>,
    /// Of those who connect an assistant.
    pub sign_in_rate: Arc<TokenRate>,
    pub clients: Arc<oauth::Clients>,
    /// The address of the server, if it was given.
    pub address: Option<String>,
    /// Websites whose pages may use the API.
    pub origins: Vec<HeaderValue>,
    pub store: Arc<EncryptedStore>,
    pub settings: Arc<Settings>,
    pub comics: Arc<ComicCache>,
    pub exports: Arc<export::Exports>,
    pub nextcloud: Arc<crate::nextcloud::Agreements>,
    /// Spaces the requests to Open Library out.
    pub pace: Arc<Pace>,
    /// Largest size of an upload, in bytes, for the error messages.
    pub max_upload_bytes: usize,
    /// Folder allowed for Calibre imports by server path, if enabled.
    pub calibre_dir: Option<CalibreDir>,
}

/// Bytes in requests that anyone can send: they stay in memory until they are whole.
const MAX_SMALL_BODY: usize = 16 * 1024;

/// Builds the whole router: the API below `/api`, the web interface elsewhere.
pub fn router(
    pool: PgPool,
    store: Arc<EncryptedStore>,
    settings: Arc<Settings>,
    pace: Arc<Pace>,
    max_upload_bytes: usize,
    calibre_dir: Option<CalibreDir>,
    programs: Programs,
) -> Router {
    let comics = Arc::new(ComicCache::with(pool.clone()));
    let state = AppState {
        pool,
        limiter: Arc::new(RateLimiter::new()),
        unknown_limiter: Arc::new(RateLimiter::new()),
        password_rate: Arc::new(TokenRate::new(PASSWORDS_EACH_MINUTE)),
        registrations: Arc::new(RateLimiter::new()),
        unknown_rate: Arc::new(TokenRate::of(UNKNOWN_EACH_HOUR, Duration::from_secs(3600))),
        token_rate: Arc::new(TokenRate::new(programs.per_minute)),
        text_rate: Arc::new(TokenRate::of(TEXT_EACH_HOUR, Duration::from_secs(3600))),
        sign_in_rate: Arc::new(TokenRate::new(oauth::REQUESTS_EACH_MINUTE)),
        clients: Arc::new(oauth::Clients::new(programs.assistants)),
        address: programs.address,
        origins: programs.origins.clone(),
        store,
        settings,
        comics,
        exports: Arc::default(),
        nextcloud: Arc::default(),
        pace,
        max_upload_bytes,
        calibre_dir,
    };

    let api = Router::new()
        .merge(health::routes())
        .merge(issues::routes())
        .merge(contents::routes())
        .merge(covers::routes())
        .merge(auth::routes())
        .merge(accounts::routes())
        .merge(passwords::routes())
        .merge(admin::routes())
        .merge(audit::routes())
        .merge(libraries::routes())
        .merge(hidden::routes())
        .merge(books::routes(max_upload_bytes))
        .merge(catalogues::routes())
        .merge(edit::routes())
        .merge(trash::routes())
        .merge(moves::routes())
        .merge(many::routes())
        .merge(edits::routes())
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
        .merge(modules::routes())
        .merge(proposals::routes())
        .merge(batches::routes())
        .merge(cleaning::routes())
        .merge(completion::routes())
        .merge(scans::routes())
        .merge(names::routes())
        .merge(export::routes())
        .merge(mcp::router(&state))
        .merge(oauth::routes(&state))
        .fallback(crate::error::no_route)
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            crate::audit::record,
        ))
        .route_layer(middleware::from_fn(crate::auth::share::keep))
        .layer(middleware::map_response(crate::error::with_code))
        .with_state(state.clone());

    // Browsers must ask for `index.html` again at each visit (`no-cache`), or they
    // would not see a new version. The other files have a hash in their names, and can
    // be kept.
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

    let well_known = oauth::well_known()
        .layer(middleware::map_response(crate::error::with_code))
        .with_state(state.clone());

    web::protect(
        Router::new()
            .merge(well_known)
            .nest("/api/v1", v1::router(state, programs.origins))
            .nest("/api", api)
            .fallback_service(static_service),
    )
}
