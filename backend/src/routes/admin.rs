use axum::extract::{Path, State};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};

use super::auth::INVITATION_COUNTS;
use super::{mcp, oauth, AppState};
use crate::absent;
use crate::ai::{self, Model, Price, Provider};
use crate::allowance::{self, Limits};
use crate::audit;
use crate::auth::{self, AuthUser, SessionUser};
use crate::embed::Embedder;
use crate::error::AppError;
use crate::mailer::Mailer;
use crate::settings;
use crate::shops::{self, Shop};
use crate::sources::Source;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin/users", post(create_user).get(list_users))
        .route(
            "/admin/invitations",
            post(create_invitation).get(list_invitations),
        )
        .route("/admin/invitations/:id", delete(cancel_invitation))
        .route("/admin/settings", get(get_settings))
        .route("/admin/settings/registration", put(set_registration))
        .route(
            "/admin/settings/ai",
            get(get_ai_settings).put(set_ai_settings),
        )
        .route("/admin/settings/sources", get(get_sources).put(set_sources))
        .route("/admin/settings/absent", get(get_absent).put(set_absent))
        .route("/admin/settings/mcp", get(get_mcp).put(set_mcp))
        .route(
            "/admin/settings/smtp",
            get(get_smtp_settings).put(set_smtp_settings),
        )
}

/// An empty value, or only spaces, removes the setting.
fn opt(v: &str) -> Option<&str> {
    let t = v.trim();
    if t.is_empty() {
        None
    } else {
        Some(t)
    }
}

/// Settings of the AI. Of the keys, it only tells whether they are set.
async fn get_ai_settings(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    Ok(Json(ai_settings(&state.pool, &state.settings).await?))
}

async fn ai_settings(pool: &sqlx::PgPool, s: &settings::Settings) -> Result<Value, AppError> {
    let model = Model::resolve(s).await?;
    let price = match &model {
        Some(model) => ai::price(s, &model.name).await?,
        None => None,
    };
    let embedder = Embedder::resolve(s).await?;
    let embeddings = embedder.map(|e| if e.is_local() { "local" } else { "voyage" });
    Ok(json!({
        "embeddings": embeddings,
        "provider": Provider::chosen(s).await?.name(),
        // Keys and models may also come from the environment.
        "ready": model.is_some(),
        // Of the model in use, in US dollars for a million tokens.
        "price": price,
        // In tokens for a month, or null.
        "limits": Limits::load(s).await?,
        "used": allowance::used_by_server(pool).await?,
        "voyage_key_set": s.is_secret_set(settings::VOYAGE_API_KEY).await?,
        "voyage_model": s.get_text(settings::VOYAGE_MODEL).await?,
        "anthropic_key_set": s.is_secret_set(settings::ANTHROPIC_API_KEY).await?,
        "anthropic_model": s.get_text(settings::ANTHROPIC_MODEL).await?,
        "openai_url": s.get_text(settings::OPENAI_URL).await?,
        "openai_key_set": s.is_secret_set(settings::OPENAI_API_KEY).await?,
        "openai_model": s.get_text(settings::OPENAI_MODEL).await?,
    }))
}

#[derive(Deserialize)]
struct AiSettings {
    /// "anthropic" or "openai".
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    openai_url: Option<String>,
    #[serde(default)]
    openai_api_key: Option<String>,
    #[serde(default)]
    openai_model: Option<String>,
    #[serde(default)]
    voyage_api_key: Option<String>,
    #[serde(default)]
    voyage_model: Option<String>,
    #[serde(default)]
    anthropic_api_key: Option<String>,
    #[serde(default)]
    anthropic_model: Option<String>,
    /// Of the model in use once the rest is changed. Null forgets it.
    #[serde(default, deserialize_with = "given")]
    price: Option<Option<Price>>,
    /// Both of them: null is no limit.
    #[serde(default)]
    limits: Option<Limits>,
}

/// Tells null from a field that is absent.
fn given<'de, D: Deserializer<'de>>(value: D) -> Result<Option<Option<Price>>, D::Error> {
    Option::deserialize(value).map(Some)
}

/// Sets or replaces the keys and models of the AI. An absent field does not change, an
/// empty one is removed. Keys are encrypted and never sent back.
async fn set_ai_settings(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(req): Json<AiSettings>,
) -> Result<Json<Value>, AppError> {
    audit::fields(&[
        ("provider", req.provider.is_some()),
        ("voyage_api_key", req.voyage_api_key.is_some()),
        ("voyage_model", req.voyage_model.is_some()),
        ("anthropic_api_key", req.anthropic_api_key.is_some()),
        ("anthropic_model", req.anthropic_model.is_some()),
        ("openai_url", req.openai_url.is_some()),
        ("openai_api_key", req.openai_api_key.is_some()),
        ("openai_model", req.openai_model.is_some()),
        ("price", req.price.is_some()),
        ("limits", req.limits.is_some()),
    ]);
    auth::ensure_global_admin(&user)?;
    let s = &state.settings;
    // All of it before the first change: what is refused changes nothing.
    if let Some(limits) = req.limits {
        limits.check()?;
    }
    let url = req.openai_url.as_deref().and_then(opt);
    if url.is_some_and(|url| !url.starts_with("http://") && !url.starts_with("https://")) {
        return Err(AppError::rejected(
            "address_invalid",
            "not an http or https address",
        ));
    }
    let provider = match req.provider.as_deref().map(Provider::parse) {
        Some(None) => return Err(AppError::rejected("provider_unknown", "unknown provider")),
        provider => provider.flatten(),
    };
    if let Some(Some(price)) = &req.price {
        let valid = |amount: f64| (0.0..=100_000.0).contains(&amount);
        if !valid(price.input) || !valid(price.output) {
            return Err(AppError::rejected("price_invalid", "invalid price"));
        }
    }

    if let Some(limits) = req.limits {
        limits.save(s).await?;
    }
    if let Some(provider) = provider {
        audit::detail("provider", provider.name());
        s.set_text(settings::AI_PROVIDER, Some(provider.name()))
            .await?;
    }
    if req.openai_url.is_some() {
        s.set_text(settings::OPENAI_URL, url).await?;
    }
    if let Some(v) = req.openai_api_key.as_deref() {
        s.set_secret(settings::OPENAI_API_KEY, opt(v)).await?;
    }
    if let Some(v) = req.openai_model.as_deref() {
        s.set_text(settings::OPENAI_MODEL, opt(v)).await?;
    }
    if let Some(v) = req.voyage_api_key.as_deref() {
        s.set_secret(settings::VOYAGE_API_KEY, opt(v)).await?;
    }
    if let Some(v) = req.voyage_model.as_deref() {
        s.set_text(settings::VOYAGE_MODEL, opt(v)).await?;
    }
    if let Some(v) = req.anthropic_api_key.as_deref() {
        s.set_secret(settings::ANTHROPIC_API_KEY, opt(v)).await?;
    }
    if let Some(v) = req.anthropic_model.as_deref() {
        s.set_text(settings::ANTHROPIC_MODEL, opt(v)).await?;
    }
    if let Some(price) = req.price {
        if let Some(model) = Model::resolve(s).await? {
            ai::set_price(s, &model.name, price).await?;
        }
    }
    Ok(Json(ai_settings(&state.pool, s).await?))
}

/// Which public sources of metadata can be asked.
async fn get_sources(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let s = &state.settings;
    let sources = Source::all(s).await?;
    Ok(Json(json!({
        "open_library": s.get_bool(settings::OPEN_LIBRARY, true).await?,
        "bnf": s.get_bool(settings::BNF, true).await?,
        "dnb": s.get_bool(settings::DNB, true).await?,
        "bne": s.get_bool(settings::BNE, true).await?,
        "grand_comics": s.get_bool(settings::GRAND_COMICS, true).await?,
        "grand_comics_token_set": s.is_secret_set(settings::GRAND_COMICS_TOKEN).await?,
        // Requests that it accepts, null if it is off.
        "grand_comics_quota": match sources.iter().find_map(Source::quota) {
            Some(quota) => json!({
                "most": quota.most,
                "hours": quota.hours,
                "left": quota.left(&state.pool).await?,
            }),
            None => Value::Null,
        },
        // For newspapers and magazines.
        "zdb": s.get_bool(settings::ZDB, true).await?,
        "wikidata": s.get_bool(settings::WIKIDATA, true).await?,
        "google_books_key_set": s.is_secret_set(settings::GOOGLE_BOOKS_KEY).await?,
        // The key may also come from the environment.
        "google_books": sources.iter().any(|source| source.id() == "google_books"),
    })))
}

#[derive(Deserialize)]
struct Sources {
    #[serde(default)]
    open_library: Option<bool>,
    #[serde(default)]
    bnf: Option<bool>,
    #[serde(default)]
    dnb: Option<bool>,
    #[serde(default)]
    bne: Option<bool>,
    #[serde(default)]
    grand_comics: Option<bool>,
    /// Empty to ask without an account.
    #[serde(default)]
    grand_comics_token: Option<String>,
    #[serde(default)]
    zdb: Option<bool>,
    #[serde(default)]
    wikidata: Option<bool>,
    /// Empty to stop using Google Books.
    #[serde(default)]
    google_books_key: Option<String>,
}

async fn set_sources(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(req): Json<Sources>,
) -> Result<Json<Value>, AppError> {
    audit::fields(&[
        ("open_library", req.open_library.is_some()),
        ("bnf", req.bnf.is_some()),
        ("dnb", req.dnb.is_some()),
        ("bne", req.bne.is_some()),
        ("grand_comics", req.grand_comics.is_some()),
        ("grand_comics_token", req.grand_comics_token.is_some()),
        ("zdb", req.zdb.is_some()),
        ("wikidata", req.wikidata.is_some()),
        ("google_books_key", req.google_books_key.is_some()),
    ]);
    auth::ensure_global_admin(&user)?;
    let s = &state.settings;
    for (setting, on) in [
        (settings::OPEN_LIBRARY, req.open_library),
        (settings::BNF, req.bnf),
        (settings::DNB, req.dnb),
        (settings::BNE, req.bne),
        (settings::GRAND_COMICS, req.grand_comics),
        (settings::ZDB, req.zdb),
        (settings::WIKIDATA, req.wikidata),
    ] {
        if let Some(on) = on {
            s.set_bool(setting, on).await?;
        }
    }
    if let Some(token) = req.grand_comics_token.as_deref() {
        s.set_secret(settings::GRAND_COMICS_TOKEN, opt(token))
            .await?;
    }
    if let Some(key) = req.google_books_key.as_deref() {
        s.set_secret(settings::GOOGLE_BOOKS_KEY, opt(key)).await?;
    }
    get_sources(State(state), user).await
}

/// Whether AI assistants can use the server.
async fn get_mcp(State(state): State<AppState>, user: AuthUser) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    Ok(Json(json!({
        "enabled": mcp::is_on(&state).await?,
        "sign_in": oauth::is_wanted(&state).await?,
        // Whether it works, or why not.
        "sign_in_status": oauth::status(&state).await?.name(),
    })))
}

#[derive(Deserialize)]
struct SetMcp {
    enabled: bool,
    /// Unchanged when missing.
    sign_in: Option<bool>,
}

async fn set_mcp(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<SetMcp>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    state.settings.set_bool(settings::MCP, req.enabled).await?;
    let told = |on| if on { "on" } else { "off" };
    audit::detail("state", told(req.enabled));
    if let Some(on) = req.sign_in {
        state.settings.set_bool(settings::MCP_SIGN_IN, on).await?;
        audit::detail("sign_in", told(on));
    }
    get_mcp(State(state), user).await
}

/// Recommendations of books that no library has: how many, and where to find them.
async fn get_absent(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let s = &state.settings;
    let source = Source::for_discovery(s).await?;
    Ok(Json(json!({
        "share": absent::share(s).await?,
        "shops": shops::all(s).await?,
        // Those that can be added without typing their address.
        "known": shops::known(),
        // Without one, no such book is found.
        "source": source.as_ref().map(Source::name),
    })))
}

#[derive(Deserialize)]
struct AbsentSettings {
    /// Percentage of the books recommended.
    #[serde(default)]
    share: Option<usize>,
    /// All of them.
    #[serde(default)]
    shops: Option<Vec<Shop>>,
}

async fn set_absent(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(req): Json<AbsentSettings>,
) -> Result<Json<Value>, AppError> {
    audit::fields(&[
        ("share", req.share.is_some()),
        ("shops", req.shops.is_some()),
    ]);
    auth::ensure_global_admin(&user)?;
    let s = &state.settings;
    if req.share.is_some_and(|share| share > 100) {
        return Err(AppError::rejected("share_invalid", "100 % at most"));
    }
    if let Some(shops) = req.shops {
        shops::set(s, shops).await?;
    }
    if let Some(share) = req.share {
        s.set_text(settings::ABSENT_SHARE, Some(&share.to_string()))
            .await?;
    }
    get_absent(State(state), user).await
}

/// Gives the settings of registration.
async fn get_settings(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let s = &state.settings;
    let mode = s
        .get_text(settings::REGISTRATION_MODE)
        .await?
        .unwrap_or_else(|| "locked".to_string());
    Ok(Json(json!({
        "registration_mode": mode,
        "captcha_enabled": s.get_bool(settings::CAPTCHA_ENABLED, false).await?,
        "captcha_site_key": s.get_text(settings::CAPTCHA_SITE_KEY).await?,
        "captcha_verify_url": s.get_text(settings::CAPTCHA_VERIFY_URL).await?,
        "captcha_secret_set": s.is_secret_set(settings::CAPTCHA_SECRET).await?,
        "recovery_key_set": state.store.is_recoverable(),
    })))
}

#[derive(Deserialize)]
struct RegistrationSettings {
    /// "locked" (default) or "open".
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    captcha_enabled: Option<bool>,
    #[serde(default)]
    captcha_site_key: Option<String>,
    #[serde(default)]
    captcha_verify_url: Option<String>,
    #[serde(default)]
    captcha_secret: Option<String>,
}

/// Refuses a captcha without its keys: nobody could register any more.
async fn check_captcha(s: &settings::Settings, req: &RegistrationSettings) -> Result<(), AppError> {
    let captcha_changes = req.captcha_enabled.is_some()
        || req.captcha_site_key.is_some()
        || req.captcha_secret.is_some();
    // Registration can always be closed, whatever the other settings.
    if !captcha_changes && req.mode.as_deref() != Some("open") {
        return Ok(());
    }
    let enabled = match req.captcha_enabled {
        Some(enabled) => enabled,
        None => s.get_bool(settings::CAPTCHA_ENABLED, false).await?,
    };
    let site_key = match req.captcha_site_key.as_deref() {
        Some(key) => opt(key).is_some(),
        None => s.get_text(settings::CAPTCHA_SITE_KEY).await?.is_some(),
    };
    let secret = match req.captcha_secret.as_deref() {
        Some(key) => opt(key).is_some(),
        None => s.is_secret_set(settings::CAPTCHA_SECRET).await?,
    };
    if enabled && !(site_key && secret) {
        return Err(AppError::rejected(
            "captcha_keys",
            "the captcha needs a site key and a secret key",
        ));
    }
    Ok(())
}

/// Sets the registration mode and the captcha. An absent field does not change. The
/// secret of the captcha is encrypted.
async fn set_registration(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(req): Json<RegistrationSettings>,
) -> Result<Json<Value>, AppError> {
    audit::fields(&[
        ("mode", req.mode.is_some()),
        ("captcha_enabled", req.captcha_enabled.is_some()),
        ("captcha_site_key", req.captcha_site_key.is_some()),
        ("captcha_verify_url", req.captcha_verify_url.is_some()),
        ("captcha_secret", req.captcha_secret.is_some()),
    ]);
    auth::ensure_global_admin(&user)?;
    let s = &state.settings;
    if let Some(mode) = req.mode.as_deref() {
        if !matches!(mode, "locked" | "open") {
            return Err(AppError::rejected(
                "mode_unknown",
                "unknown registration mode",
            ));
        }
    }
    check_captcha(s, &req).await?;
    if let Some(mode) = req.mode.as_deref() {
        audit::detail("mode", mode);
        s.set_text(settings::REGISTRATION_MODE, Some(mode)).await?;
    }
    if let Some(enabled) = req.captcha_enabled {
        s.set_bool(settings::CAPTCHA_ENABLED, enabled).await?;
    }
    if let Some(v) = req.captcha_site_key.as_deref() {
        s.set_text(settings::CAPTCHA_SITE_KEY, opt(v)).await?;
    }
    if let Some(v) = req.captcha_verify_url.as_deref() {
        s.set_text(settings::CAPTCHA_VERIFY_URL, opt(v)).await?;
    }
    if let Some(v) = req.captcha_secret.as_deref() {
        s.set_secret(settings::CAPTCHA_SECRET, opt(v)).await?;
    }
    let mode = s
        .get_text(settings::REGISTRATION_MODE)
        .await?
        .unwrap_or_else(|| "locked".to_string());
    Ok(Json(json!({
        "registration_mode": mode,
        "captcha_enabled": s.get_bool(settings::CAPTCHA_ENABLED, false).await?,
        "captcha_site_key": s.get_text(settings::CAPTCHA_SITE_KEY).await?,
        "captcha_verify_url": s.get_text(settings::CAPTCHA_VERIFY_URL).await?,
        "captcha_secret_set": s.is_secret_set(settings::CAPTCHA_SECRET).await?,
    })))
}

#[derive(Deserialize)]
struct CreateUser {
    #[serde(deserialize_with = "settings::trimmed")]
    email: String,
    password: String,
    #[serde(default)]
    is_global_admin: bool,
}

/// Creates an account, whatever the registration mode.
async fn create_user(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(req): Json<CreateUser>,
) -> Result<Json<Value>, AppError> {
    audit::target("user", None, &req.email);
    audit::detail("global_admin", req.is_global_admin);
    auth::ensure_global_admin(&user)?;
    settings::validate_email(&req.email)?;
    settings::validate_password(&req.password)?;
    let hash = auth::new_hash(&req.password).await?;
    let id: Option<uuid::Uuid> = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, is_global_admin) VALUES ($1, $2, $3) \
         ON CONFLICT (email) DO NOTHING RETURNING id",
    )
    .bind(&req.email)
    .bind(&hash)
    .bind(req.is_global_admin)
    .fetch_optional(&state.pool)
    .await?;

    let id = id.ok_or_else(|| {
        AppError::rejected("email_taken", "this email address already has an account")
    })?;
    audit::target("user", Some(id), &req.email);
    Ok(Json(json!({ "id": id, "email": req.email })))
}

/// Gives the SMTP settings. For the password, only whether it is set.
async fn get_smtp_settings(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let s = &state.settings;
    Ok(Json(json!({
        "smtp_host": s.get_text(settings::SMTP_HOST).await?,
        "smtp_port": s.get_text(settings::SMTP_PORT).await?,
        "smtp_username": s.get_text(settings::SMTP_USERNAME).await?,
        "smtp_from": s.get_text(settings::SMTP_FROM).await?,
        "smtp_password_set": s.is_secret_set(settings::SMTP_PASSWORD).await?,
    })))
}

#[derive(Deserialize)]
struct SmtpSettings {
    #[serde(default)]
    smtp_host: Option<String>,
    #[serde(default)]
    smtp_port: Option<String>,
    #[serde(default)]
    smtp_username: Option<String>,
    #[serde(default)]
    smtp_from: Option<String>,
    #[serde(default)]
    smtp_password: Option<String>,
}

/// Changes the SMTP settings. An absent field does not change, an empty one is removed.
/// The password is encrypted.
async fn set_smtp_settings(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(req): Json<SmtpSettings>,
) -> Result<Json<Value>, AppError> {
    audit::fields(&[
        ("smtp_host", req.smtp_host.is_some()),
        ("smtp_port", req.smtp_port.is_some()),
        ("smtp_username", req.smtp_username.is_some()),
        ("smtp_from", req.smtp_from.is_some()),
        ("smtp_password", req.smtp_password.is_some()),
    ]);
    auth::ensure_global_admin(&user)?;
    let port = req.smtp_port.as_deref().map(str::trim);
    if port.is_some_and(|port| !port.is_empty() && !matches!(port.parse::<u16>(), Ok(1..))) {
        let message = "the port is a number from 1 to 65535";
        return Err(AppError::rejected("port_invalid", message));
    }
    let s = &state.settings;
    if let Some(v) = req.smtp_host.as_deref() {
        s.set_text(settings::SMTP_HOST, opt(v)).await?;
    }
    if let Some(v) = port {
        s.set_text(settings::SMTP_PORT, opt(v)).await?;
    }
    if let Some(v) = req.smtp_username.as_deref() {
        s.set_text(settings::SMTP_USERNAME, opt(v)).await?;
    }
    if let Some(v) = req.smtp_from.as_deref() {
        s.set_text(settings::SMTP_FROM, opt(v)).await?;
    }
    if let Some(v) = req.smtp_password.as_deref() {
        s.set_secret(settings::SMTP_PASSWORD, opt(v)).await?;
    }
    Ok(Json(json!({
        "smtp_host": s.get_text(settings::SMTP_HOST).await?,
        "smtp_port": s.get_text(settings::SMTP_PORT).await?,
        "smtp_username": s.get_text(settings::SMTP_USERNAME).await?,
        "smtp_from": s.get_text(settings::SMTP_FROM).await?,
        "smtp_password_set": s.is_secret_set(settings::SMTP_PASSWORD).await?,
    })))
}

/// Days that an invitation stays once it has ended or was accepted.
const INVITATION_KEPT_DAYS: i32 = 30;

/// Removes old invitations, for as long as the server runs.
pub async fn keep_removing_invitations(pool: sqlx::PgPool) {
    loop {
        if let Err(e) = remove_old_invitations(&pool).await {
            tracing::warn!(error = %e, "removing old invitations");
        }
        tokio::time::sleep(std::time::Duration::from_secs(24 * 3600)).await;
    }
}

async fn remove_old_invitations(pool: &sqlx::PgPool) -> sqlx::Result<u64> {
    let done = sqlx::query(
        "DELETE FROM invitations \
         WHERE COALESCE(accepted_at, expires_at) < now() - make_interval(days => $1)",
    )
    .bind(INVITATION_KEPT_DAYS)
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

#[derive(Deserialize)]
struct CreateInvitation {
    #[serde(deserialize_with = "settings::trimmed")]
    email: String,
    #[serde(default)]
    is_global_admin: bool,
    #[serde(default)]
    library_id: Option<uuid::Uuid>,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    can_download: bool,
    /// Public address of the interface, for the link (such as https://app.example).
    base_url: String,
}

#[derive(sqlx::FromRow)]
struct InvitationRow {
    id: uuid::Uuid,
    expires_at: String,
}

/// Creates an invitation and sends its link by email. Only the hash of the token is
/// stored; the token itself is in the link.
async fn create_invitation(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(req): Json<CreateInvitation>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    settings::validate_email(&req.email)?;
    audit::target("user", None, &req.email);
    audit::detail("global_admin", req.is_global_admin);

    let role = match (&req.library_id, req.role.as_deref()) {
        (Some(_), Some(r)) if matches!(r, "read" | "read_write" | "admin") => Some(r.to_string()),
        (Some(_), _) => return Err(AppError::rejected("role_unknown", "unknown role")),
        (None, _) => None,
    };
    if let (Some(library_id), Some(role)) = (req.library_id, &role) {
        audit::library(library_id);
        audit::detail("role", role.as_str());
        audit::detail("can_download", req.can_download);
        // Only those who administer a library decide who has access to it.
        auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    }

    // The link would lead to a refusal.
    let taken: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE email = $1::citext)")
            .bind(&req.email)
            .fetch_one(&state.pool)
            .await?;
    if taken {
        return Err(AppError::rejected(
            "email_taken",
            "this email address already has an account",
        ));
    }

    let token = auth::generate_token();
    let token_hash = auth::token_hash(&token);
    let mut tx = state.pool.begin().await?;
    // Inviting again corrects the rights: the former link must not give the others.
    sqlx::query("DELETE FROM invitations WHERE email = $1::citext AND accepted_at IS NULL")
        .bind(&req.email)
        .execute(&mut *tx)
        .await?;
    let row: InvitationRow = sqlx::query_as(
        "INSERT INTO invitations \
         (token_hash, email, is_global_admin, library_id, library_role, can_download, \
          invited_by, expires_at) \
         VALUES ($1, $2, $3, $4, $5::library_role, $6, $7, now() + interval '7 days') \
         RETURNING id, expires_at::text AS expires_at",
    )
    .bind(&token_hash)
    .bind(&req.email)
    .bind(req.is_global_admin)
    .bind(req.library_id)
    .bind(role)
    .bind(req.can_download)
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    let accept_url = format!("{}/?invite={}", req.base_url.trim_end_matches('/'), token);
    let subject = "Rayonne — invitation / invitation";
    let body = format!(
        "Vous avez été invité·e à rejoindre Rayonne.\n\
         Ouvrez ce lien pour créer votre compte (valable 7 jours) :\n{accept_url}\n\n\
         You have been invited to join Rayonne.\n\
         Open this link to create your account (valid for 7 days):\n{accept_url}\n"
    );
    let mailer = Mailer::resolve(&state.settings).await?;
    let mut sent = false;
    if let Some(mailer) = &mailer {
        sent = mailer.try_send(&req.email, subject, &body).await;
    }

    Ok(Json(json!({
        "id": row.id,
        "email": req.email,
        "expires_at": row.expires_at,
        "accept_url": accept_url,
        "email_sent": sent,
        "email_failed": mailer.is_some() && !sent,
    })))
}

#[derive(Serialize, sqlx::FromRow)]
struct WaitingInvitation {
    id: uuid::Uuid,
    email: String,
    is_global_admin: bool,
    /// Null when it opens no library.
    role: Option<String>,
    can_download: bool,
    /// Null when the caller has no access to it either.
    library: Option<String>,
    /// Null for the invitations of the server itself.
    invited_by: Option<String>,
    expires_at: String,
    /// Whether its author may still make it: without this, its link does not work.
    works: bool,
}

/// Lists the invitations that were neither accepted nor cancelled, and are not over.
async fn list_invitations(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let rows: Vec<WaitingInvitation> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT i.id, i.email::text AS email, i.is_global_admin, i.library_role::text AS role, \
         i.can_download, l.name AS library, a.email::text AS invited_by, \
         to_json(i.expires_at)#>>'{{}}' AS expires_at, \
         {INVITATION_COUNTS} AS works \
         FROM invitations i LEFT JOIN users a ON a.id = i.invited_by \
         LEFT JOIN libraries l ON l.id = i.library_id AND EXISTS ( \
           SELECT FROM library_members m WHERE m.library_id = l.id AND m.user_id = $1) \
           AND l.id <> ALL($2) \
         WHERE i.accepted_at IS NULL AND i.expires_at > now() \
         ORDER BY i.created_at DESC, i.id"
    )))
    .bind(user.id)
    .bind(&user.hidden)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(json!({ "invitations": rows })))
}

/// Its link stops working at once.
async fn cancel_invitation(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Path(id): Path<uuid::Uuid>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let cancelled: Option<(String, Option<uuid::Uuid>)> = sqlx::query_as(
        "DELETE FROM invitations WHERE id = $1 AND accepted_at IS NULL \
         RETURNING email::text, library_id",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await?;
    let (email, library) = cancelled.ok_or_else(|| {
        AppError::rejected("invitation_not_found", "no such invitation is waiting")
    })?;
    audit::target("user", None, &email);
    if let Some(library) = library {
        audit::library(library);
    }
    Ok(Json(json!({ "status": "cancelled" })))
}

#[derive(Serialize, sqlx::FromRow)]
struct UserListRow {
    id: uuid::Uuid,
    email: String,
    name: Option<String>,
    is_global_admin: bool,
    active: bool,
}

/// Lists all accounts.
async fn list_users(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let rows: Vec<UserListRow> = sqlx::query_as(
        "SELECT id, email::text AS email, name, is_global_admin, deactivated_at IS NULL AS active \
         FROM users ORDER BY created_at",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(json!({ "users": rows })))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;
    use sqlx::PgPool;

    use crate::test_support::{Log, TestApp, Token};

    const REGISTRATION: &str = "/admin/settings/registration";

    async fn global_admin(app: &TestApp) -> Token {
        let admin = app.user().await;
        let id = app.get_json(&admin, "/me").await["id"].clone();
        sqlx::query("UPDATE users SET is_global_admin = true WHERE id::text = $1")
            .bind(id.as_str().unwrap())
            .execute(&app.pool)
            .await
            .unwrap();
        admin
    }

    #[sqlx::test]
    async fn only_a_global_admin_opens_registration(pool: PgPool) {
        let app = TestApp::new(pool);
        let admin = global_admin(&app).await;
        let user = app.user().await;
        let account = |email: &str| json!({ "email": email, "name": "N", "password": "password" });
        let register = "/auth/register";

        let status = app.post(&user, register, account("a@example.org")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let open = json!({ "mode": "open" });
        let status = app.put_json(&user, REGISTRATION, open.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let status = app.put_json(&admin, REGISTRATION, open).await;
        assert_eq!(status, StatusCode::OK);
        let status = app.post(&user, register, account("b@example.org")).await;
        assert_eq!(status, StatusCode::OK);

        let locked = json!({ "mode": "locked" });
        app.put_json(&admin, REGISTRATION, locked).await;
        let status = app.post(&user, register, account("c@example.org")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[sqlx::test]
    async fn addresses_and_ports_are_checked(pool: PgPool) {
        let app = TestApp::new(pool);
        let admin = global_admin(&app).await;
        let smtp = "/admin/settings/smtp";
        for port in ["0", "70000", "x"] {
            let new = json!({ "smtp_host": "mail.example.org", "smtp_port": port });
            let (_, answer) = app.any(&admin, "PUT", smtp, new).await;
            assert_eq!(answer["code"], "port_invalid", "{port}");
        }
        let known = app.get_json(&admin, smtp).await;
        assert_eq!(known["smtp_host"], json!(null));
        let new = json!({ "smtp_port": " 587 " });
        assert_eq!(app.put_json(&admin, smtp, new).await, StatusCode::OK);

        let open = json!({ "mode": "open" });
        app.put_json(&admin, REGISTRATION, open).await;
        let new = json!({ "email": " space@example.org ", "name": "N", "password": "password" });
        app.post(&admin, "/auth/register", new).await;
        let found: i64 =
            sqlx::query_scalar("SELECT count(*) FROM users WHERE email = 'space@example.org'")
                .fetch_one(&app.pool)
                .await
                .unwrap();
        assert_eq!(found, 1);
    }

    #[sqlx::test]
    async fn old_invitations_are_removed(pool: PgPool) {
        sqlx::query(
            "INSERT INTO invitations (email, token_hash, expires_at, accepted_at) VALUES \
             ('a@example.org', 'a', now() + interval '1 day', NULL), \
             ('b@example.org', 'b', now() - interval '20 days', NULL), \
             ('c@example.org', 'c', now() - interval '31 days', NULL), \
             ('d@example.org', 'd', now() - interval '25 days', now() - interval '31 days')",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(super::remove_old_invitations(&pool).await.unwrap(), 2);
        let left: Vec<String> = sqlx::query_scalar("SELECT token_hash FROM invitations ORDER BY 1")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(left, ["a", "b"]);
    }

    #[sqlx::test]
    async fn without_smtp_the_administrator_passes_the_link_on(pool: PgPool) {
        let app = TestApp::new(pool);
        let admin = global_admin(&app).await;
        let (log, guard) = Log::start();
        tracing::info!("the log is kept");

        let new = json!({ "email": "new@example.org", "base_url": "https://books.example.org" });
        let answer = app.post_json(&admin, "/admin/invitations", new).await;
        drop(guard);
        assert_eq!(answer["email_sent"], false);
        let link = answer["accept_url"].as_str().unwrap();
        let (_, token) = link.split_once("?invite=").unwrap();
        let log = log.text();
        assert!(log.contains("the log is kept"));
        assert!(!log.contains(token));
        let invitation = format!("/auth/invitations/{token}");
        assert_eq!(app.get_json(&admin, &invitation).await["valid"], true);
    }

    #[sqlx::test]
    async fn an_api_token_does_not_administer(pool: PgPool) {
        let app = TestApp::new(pool);
        let admin = global_admin(&app).await;
        let token = app.program(&admin, None, None).await;
        // It still reads what its owner can.
        assert_eq!(app.get(&token, "/admin/users").await.0, StatusCode::OK);

        let account = json!({ "email": "a@example.org", "name": "A", "password": "password",
            "is_global_admin": true });
        let invitation = json!({ "email": "b@example.org", "is_global_admin": true,
            "base_url": "https://books.example.org" });
        for (path, body) in [
            ("/admin/users", account),
            ("/admin/invitations", invitation),
        ] {
            let status = app.post(&token, path, body.clone()).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
            let status = app.post(&admin, path, body).await;
            assert_eq!(status, StatusCode::OK, "{path}");
        }
        for name in ["registration", "smtp", "ai", "sources", "absent", "mcp"] {
            let path = format!("/admin/settings/{name}");
            let change = match name {
                "mcp" => json!({ "enabled": false }),
                _ => json!({}),
            };
            let status = app.put_json(&token, &path, change.clone()).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{name}");
            let status = app.put_json(&admin, &path, change).await;
            assert_eq!(status, StatusCode::OK, "{name}");
        }
    }

    #[sqlx::test]
    async fn a_captcha_needs_its_keys(pool: PgPool) {
        let app = TestApp::new(pool);
        let admin = global_admin(&app).await;
        let settings = || app.get_json(&admin, "/admin/settings");
        let put = |change| app.put_json(&admin, REGISTRATION, change);

        for incomplete in [
            json!({ "mode": "open", "captcha_enabled": true }),
            json!({ "mode": "open", "captcha_enabled": true, "captcha_site_key": "k" }),
            json!({ "mode": "open", "captcha_enabled": true, "captcha_site_key": " ", "captcha_secret": "s" }),
        ] {
            assert_eq!(put(incomplete).await, StatusCode::BAD_REQUEST);
        }
        // A refused change is not applied in part.
        let current = settings().await;
        assert_eq!(current["registration_mode"], "locked");
        assert_eq!(current["recovery_key_set"], false);
        assert_eq!(current["captcha_site_key"], json!(null));

        let complete =
            json!({ "captcha_enabled": true, "captcha_site_key": "k", "captcha_secret": "s" });
        assert_eq!(put(complete).await, StatusCode::OK);
        assert_eq!(put(json!({ "mode": "open" })).await, StatusCode::OK);
        // The keys in use cannot be removed.
        let remove = json!({ "captcha_secret": "" });
        assert_eq!(put(remove).await, StatusCode::BAD_REQUEST);
        assert_eq!(settings().await["captcha_secret_set"], true);
        assert_eq!(put(json!({ "mode": "locked" })).await, StatusCode::OK);
    }

    /// Invites someone, and gives the token of the link.
    async fn invite(app: &TestApp, admin: &Token, invitation: serde_json::Value) -> String {
        let sent = app.post_json(admin, "/admin/invitations", invitation).await;
        let link = sent["accept_url"].as_str().unwrap();
        let token = link.strip_prefix("https://books.example.org/?invite=");
        token.unwrap().to_string()
    }

    fn invitation(email: &str) -> serde_json::Value {
        json!({ "email": email, "base_url": "https://books.example.org/" })
    }

    fn acceptance(token: &str) -> serde_json::Value {
        json!({ "token": token, "name": "Ada", "password": "password" })
    }

    #[sqlx::test]
    async fn settings_of_the_ai_that_are_refused_change_nothing(pool: PgPool) {
        let app = TestApp::new(pool);
        let admin = global_admin(&app).await;
        let path = "/admin/settings/ai";
        let before = app.get_json(&admin, path).await;
        for wrong in [
            json!({ "price": { "input": -1.0, "output": 1.0 } }),
            json!({ "provider": "nobody" }),
            json!({ "openai_url": "ftp://example.org" }),
            json!({ "limits": { "user": -1, "server": null } }),
        ] {
            let mut all = json!({ "anthropic_model": "m", "anthropic_api_key": "secret",
                "provider": "openai", "limits": { "user": 5, "server": 6 } });
            let wanted = wrong.as_object().unwrap().clone();
            all.as_object_mut().unwrap().extend(wanted);
            let status = app.put_json(&admin, path, all).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}");
            assert_eq!(app.get_json(&admin, path).await, before, "{wrong}");
        }
    }

    #[sqlx::test]
    async fn keys_are_encrypted_used_at_once_and_never_shown(pool: PgPool) {
        let app = TestApp::new(pool);
        let admin = global_admin(&app).await;
        let user = app.user().await;
        let path = "/admin/settings/ai";
        let keys =
            json!({ "anthropic_api_key": "first-secret", "voyage_api_key": "second-secret" });

        let status = app.put_json(&user, path, keys.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(app.get(&user, path).await.0, StatusCode::FORBIDDEN);
        let before = app.get_json(&admin, path).await;
        assert_eq!(before["ready"], false);
        assert_eq!(before["embeddings"], serde_json::Value::Null);

        assert_eq!(app.put_json(&admin, path, keys).await, StatusCode::OK);
        // The server is still the same one.
        let after = app.get_json(&admin, path).await;
        assert_eq!(after["ready"], true);
        assert_eq!(after["embeddings"], "voyage");
        assert_eq!(after["anthropic_key_set"], true);
        assert!(!after.to_string().contains("-secret"));
        let log = app.get_json(&admin, "/admin/audit").await.to_string();
        assert!(log.contains("voyage_api_key") && !log.contains("-secret"));
        let stored: Vec<(Option<String>, Option<Vec<u8>>)> =
            sqlx::query_as("SELECT value, value_enc FROM app_settings WHERE key LIKE '%_api_key'")
                .fetch_all(&app.pool)
                .await
                .unwrap();
        assert_eq!(stored.len(), 2);
        for (clear, encrypted) in stored {
            assert_eq!(clear, None);
            assert!(!encrypted.unwrap().windows(7).any(|part| part == b"-secret"));
        }

        let none = json!({ "anthropic_api_key": "", "voyage_api_key": "" });
        assert_eq!(app.put_json(&admin, path, none).await, StatusCode::OK);
        assert_eq!(app.get_json(&admin, path).await["ready"], false);
    }

    #[sqlx::test]
    async fn a_price_can_be_removed(pool: PgPool) {
        let app = TestApp::new(pool);
        let admin = global_admin(&app).await;
        let path = "/admin/settings/ai";
        let price = json!({ "input": 3.0, "output": 7.0 });
        let model = json!({
            "anthropic_api_key": "key", "anthropic_model": "mine", "price": price,
        });
        assert_eq!(app.put_json(&admin, path, model).await, StatusCode::OK);
        // Absent, it does not change.
        let same = json!({ "anthropic_model": "mine" });
        assert_eq!(app.put_json(&admin, path, same).await, StatusCode::OK);
        assert_eq!(app.get_json(&admin, path).await["price"], price);
        let none = json!({ "price": null });
        assert_eq!(app.put_json(&admin, path, none).await, StatusCode::OK);
        assert_eq!(
            app.get_json(&admin, path).await["price"],
            serde_json::Value::Null
        );
    }

    #[sqlx::test]
    async fn an_invitation_gives_its_rights_once(pool: PgPool) {
        let app = TestApp::new(pool);
        let admin = global_admin(&app).await;
        let user = app.user().await;
        let nobody = Token(String::new());
        let library = app.library().await;
        let mut wanted = invitation("ada@example.org");
        wanted["library_id"] = json!(library);
        wanted["role"] = json!("read_write");

        let status = app.post(&user, "/admin/invitations", wanted.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // Nor someone who manages the server, but not this library.
        for role in [None, Some("read"), Some("read_write")] {
            if let Some(role) = role {
                app.join(library, &admin, role, true).await;
            }
            let status = app.post(&admin, "/admin/invitations", wanted.clone()).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{role:?}");
        }
        let sent: i64 = sqlx::query_scalar("SELECT count(*) FROM invitations")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert_eq!(sent, 0);
        app.join(library, &admin, "admin", true).await;
        let token = invite(&app, &admin, wanted).await;

        let path = format!("/auth/invitations/{token}");
        let shown = app.get_json(&nobody, &path).await;
        assert_eq!(shown, json!({ "valid": true, "email": "ada@example.org" }));
        let accept = "/auth/accept-invitation";
        let mut short = acceptance(&token);
        short["password"] = json!("short");
        let (_, refused) = app.post_any(&nobody, accept, short).await;
        assert_eq!(refused["code"], "password_too_short");
        // What the database refuses.
        let mut wrong = acceptance(&token);
        wrong["name"] = json!("A\0");
        let status = app.post(&nobody, accept, wrong).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        app.post_json(&nobody, accept, acceptance(&token)).await;

        let account = json!({ "email": "ada@example.org", "password": "password" });
        let session = app.post_json(&nobody, "/auth/login", account).await;
        assert_eq!(session["is_global_admin"], false);
        let ada = Token(session["token"].as_str().unwrap().to_string());
        assert_eq!(app.get_json(&ada, "/me").await["name"], "Ada");
        let libraries = app.get_json(&ada, "/libraries").await;
        assert_eq!(libraries["libraries"][0]["id"], json!(library));
        assert_eq!(libraries["libraries"][0]["role"], "read_write");
        assert_eq!(libraries["libraries"][0]["can_download"], false);

        // Once only.
        let (_, again) = app.post_any(&nobody, accept, acceptance(&token)).await;
        assert_eq!(again["code"], "invitation_invalid");
        assert_eq!(app.get_json(&nobody, &path).await["valid"], false);
        let (_, taken) = app
            .post_any(&admin, "/admin/invitations", invitation("ADA@example.org"))
            .await;
        assert_eq!(taken["code"], "email_taken");
    }

    #[sqlx::test]
    async fn an_invitation_gives_no_more_than_its_author_can(pool: PgPool) {
        let app = TestApp::new(pool);
        let admin = global_admin(&app).await;
        let library = app.library().await;
        app.join(library, &admin, "admin", true).await;
        let mut wanted = invitation("ada@example.org");
        wanted["library_id"] = json!(library);
        wanted["role"] = json!("admin");
        let token = invite(&app, &admin, wanted).await;
        let path = format!("/auth/invitations/{token}");
        let nobody = Token(String::new());

        for (without, with) in [
            (
                "UPDATE users SET deactivated_at = now()",
                "UPDATE users SET deactivated_at = NULL",
            ),
            (
                "UPDATE users SET is_global_admin = false",
                "UPDATE users SET is_global_admin = true",
            ),
            (
                "UPDATE library_members SET role = 'read'",
                "UPDATE library_members SET role = 'admin'",
            ),
        ] {
            sqlx::query(without).execute(&app.pool).await.unwrap();
            assert_eq!(app.get_json(&nobody, &path).await["valid"], false);
            let accept = "/auth/accept-invitation";
            let (_, refused) = app.post_any(&nobody, accept, acceptance(&token)).await;
            assert_eq!(refused["code"], "invitation_invalid", "{without}");
            sqlx::query(with).execute(&app.pool).await.unwrap();
            assert_eq!(app.get_json(&nobody, &path).await["valid"], true);
        }
    }

    #[sqlx::test]
    async fn an_invitation_is_not_tried_for_ever(pool: PgPool) {
        let app = TestApp::new(pool.clone());
        let admin = global_admin(&app).await;
        let nobody = Token(String::new());
        let token = invite(&app, &admin, invitation("ada@example.org")).await;
        // Whatever makes the end of it fail.
        sqlx::query("ALTER TABLE users ADD CONSTRAINT nobody CHECK (name <> 'Ada')")
            .execute(&pool)
            .await
            .unwrap();
        let accept = "/auth/accept-invitation";
        let mut statuses = Vec::new();
        for _ in 0..6 {
            statuses.push(app.post(&nobody, accept, acceptance(&token)).await.as_u16());
        }
        assert_eq!(statuses, [500, 500, 500, 500, 500, 429]);
    }

    #[sqlx::test]
    async fn waiting_invitations_are_listed_and_cancelled(pool: PgPool) {
        let app = TestApp::new(pool);
        let admin = global_admin(&app).await;
        let library = app.library().await;
        app.join(library, &admin, "admin", true).await;
        let list = "/admin/invitations";

        let mut wanted = invitation("ada@example.org");
        wanted["library_id"] = json!(library);
        wanted["role"] = json!("read_write");
        wanted["can_download"] = json!(true);
        let ada = invite(&app, &admin, wanted).await;
        let mut wanted = invitation("eve@example.org");
        wanted["is_global_admin"] = json!(true);
        invite(&app, &admin, wanted).await;
        // Neither those that are over nor those that were accepted.
        invite(&app, &admin, invitation("old@example.org")).await;
        sqlx::query("UPDATE invitations SET expires_at = now() WHERE email = 'old@example.org'")
            .execute(&app.pool)
            .await
            .unwrap();
        let nobody = Token(String::new());
        let used = invite(&app, &admin, invitation("bob@example.org")).await;
        let accept = "/auth/accept-invitation";
        let status = app.post(&nobody, accept, acceptance(&used)).await;
        assert_eq!(status, StatusCode::OK);

        let me = app.get_json(&admin, "/me").await["email"].clone();
        let waiting = app.get_json(&admin, list).await["invitations"].clone();
        assert_eq!(waiting.as_array().unwrap().len(), 2, "{waiting}");
        let (second, first) = (&waiting[0], &waiting[1]);
        assert_eq!(second["email"], "eve@example.org");
        assert_eq!(second["is_global_admin"], true);
        assert_eq!(second["role"], json!(null));
        assert_eq!(first["email"], "ada@example.org");
        assert_eq!(first["role"], "read_write");
        assert_eq!(first["can_download"], true);
        assert!(first["library"].is_string());
        assert_eq!(first["invited_by"], me);
        assert_eq!(first["works"], true);
        assert!(first["expires_at"].is_string());
        // Its link is only shown once.
        assert!(!waiting.to_string().contains(&ada));

        // The name of a library is not for the other administrators of the server.
        let other = global_admin(&app).await;
        let seen = app.get_json(&other, list).await["invitations"][1].clone();
        assert_eq!(seen["library"], json!(null));
        assert_eq!(seen["role"], "read_write");

        // Only a global administrator, who signed in, cancels.
        let path = format!("{list}/{}", first["id"].as_str().unwrap());
        let user = app.user().await;
        assert_eq!(app.get(&user, list).await.0, StatusCode::FORBIDDEN);
        assert_eq!(app.delete(&user, &path).await, StatusCode::FORBIDDEN);
        assert_eq!(app.get(&nobody, list).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(app.delete(&nobody, &path).await, StatusCode::UNAUTHORIZED);
        let program = app.program(&admin, None, None).await;
        assert_eq!(app.delete(&program, &path).await, StatusCode::FORBIDDEN);

        let link = format!("/auth/invitations/{ada}");
        assert_eq!(app.get_json(&nobody, &link).await["valid"], true);
        // Another administrator than its author can do it too.
        assert_eq!(app.delete(&other, &path).await, StatusCode::OK);
        assert_eq!(app.get_json(&nobody, &link).await["valid"], false);
        let (_, refused) = app.post_any(&nobody, accept, acceptance(&ada)).await;
        assert_eq!(refused["code"], "invitation_invalid");
        let (_, again) = app.delete_json(&admin, &path, json!({})).await;
        assert_eq!(again["code"], "invitation_not_found");

        let logged: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM audit_log WHERE action = 'account.invite_cancel' \
             AND outcome = 'success' AND target = 'ada@example.org'",
        )
        .fetch_one(&app.pool)
        .await
        .unwrap();
        assert_eq!(logged, 1);

        // Its author can no longer make it: it is still there, and says so.
        sqlx::query("UPDATE users SET is_global_admin = false WHERE email = $1::citext")
            .bind(me.as_str().unwrap())
            .execute(&app.pool)
            .await
            .unwrap();
        let left = app.get_json(&other, list).await["invitations"].clone();
        assert_eq!(left.as_array().unwrap().len(), 1);
        assert_eq!(left[0]["works"], false);
    }

    #[sqlx::test]
    async fn old_invitations_are_refused(pool: PgPool) {
        let app = TestApp::new(pool);
        let admin = global_admin(&app).await;
        let nobody = Token(String::new());
        let mut first = invitation("eve@example.org");
        first["is_global_admin"] = json!(true);
        let first = invite(&app, &admin, first).await;
        // The second one replaces it.
        let second = invite(&app, &admin, invitation("eve@example.org")).await;
        let accept = "/auth/accept-invitation";
        let (_, answer) = app.post_any(&nobody, accept, acceptance(&first)).await;
        assert_eq!(answer["code"], "invitation_invalid");

        sqlx::query("UPDATE invitations SET expires_at = now() - interval '1 second'")
            .execute(&app.pool)
            .await
            .unwrap();
        let (_, answer) = app.post_any(&nobody, accept, acceptance(&second)).await;
        assert_eq!(answer["code"], "invitation_invalid");
        let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert_eq!(users, 1);
    }
}
