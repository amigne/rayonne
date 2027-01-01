pub mod bootstrap;
pub mod hidden;
pub mod rights;
pub mod share;
pub mod totp_secret;

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use argon2::password_hash::{
    rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString,
};
use argon2::Argon2;
use axum::extract::{FromRequestParts, MatchedPath};
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use rand::RngCore;
use sha2::{Digest, Sha256};
use tokio::sync::{Semaphore, SemaphorePermit};
use totp_rs::{Algorithm, Secret, TOTP};

use crate::audit;
use crate::error::AppError;
use crate::routes::AppState;

use rights::{Access, Limits, Right};

/// How long someone waits while the server checks the passwords of others.
const PASSWORD_WAIT: Duration = Duration::from_secs(10);

/// For whom the server works on a password.
#[derive(Clone, Copy)]
enum For {
    /// Those who have an account, an invitation or a link.
    Known,
    /// Anyone. There is no end to them: they must not take the places of the others.
    Strangers,
}

/// Works on a password away from the threads that serve requests, on some of the processors.
async fn on_password<T: Send + 'static>(
    whom: For,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, AppError> {
    let place = tokio::time::timeout(PASSWORD_WAIT, PLACES[whom as usize].acquire()).await;
    let place = place.map_err(|_| AppError::TooManyRequests)?;
    let place = place.map_err(|e| AppError::Internal(e.to_string()))?;
    in_place(place, work).await
}

static PLACES: LazyLock<[Semaphore; 2]> = LazyLock::new(|| {
    let processors = std::thread::available_parallelism().map_or(1, |n| n.get());
    [2, 4].map(|part| Semaphore::new((processors / part).max(1)))
});

/// How long the last work on a password took, in milliseconds.
static LAST_WORK: AtomicU64 = AtomicU64::new(50);

async fn in_place<T: Send + 'static>(
    place: SemaphorePermit<'static>,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, AppError> {
    let done = tokio::task::spawn_blocking(move || {
        // Until the end, even if nobody waits for it any more.
        let _place = place;
        let start = Instant::now();
        let done = work();
        LAST_WORK.store(start.elapsed().as_millis() as u64, Ordering::Relaxed);
        done
    });
    done.await.map_err(|e| AppError::Internal(e.to_string()))
}

/// Hashes a password with Argon2id.
pub async fn new_hash(password: &str) -> Result<String, AppError> {
    let password = password.to_string();
    on_password(For::Known, move || hash_password(&password)).await?
}

/// Same as [`new_hash`], for someone who has nothing yet.
pub async fn new_hash_of_stranger(password: &str) -> Result<String, AppError> {
    let password = password.to_string();
    on_password(For::Strangers, move || hash_password(&password)).await?
}

/// See [`verify_password`].
pub async fn is_password(password: &str, hash: &str) -> Result<bool, AppError> {
    let (password, hash) = (password.to_string(), hash.to_string());
    on_password(For::Known, move || verify_password(&password, &hash)).await
}

/// See [`check_password`].
pub async fn is_password_of(password: &str, hash: Option<&str>) -> Result<bool, AppError> {
    let (password, hash) = (password.to_string(), hash.map(str::to_string));
    if hash.is_some() {
        return on_password(For::Known, move || {
            check_password(&password, hash.as_deref())
        })
        .await;
    }
    // As long as the others wait at this moment, but without keeping the place.
    let turn = PLACES[For::Known as usize].acquire();
    let turn = tokio::time::timeout(PASSWORD_WAIT, turn).await;
    drop(turn.map_err(|_| AppError::TooManyRequests)?);
    let Ok(place) = PLACES[For::Strangers as usize].try_acquire() else {
        // The answer is known. Waiting for a place, or refusing for lack of one, would tell
        // that this address has no account.
        tokio::time::sleep(Duration::from_millis(LAST_WORK.load(Ordering::Relaxed))).await;
        return Ok(false);
    };
    in_place(place, move || check_password(&password, None)).await
}

/// Same as [`new_hash`], for commands and tests.
pub fn hash_password(password: &str) -> Result<String, AppError> {
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| AppError::Internal(format!("Argon2 hash : {e}")))?;
    Ok(hash.to_string())
}

/// Checks a password against its hash.
fn verify_password(password: &str, hash: &str) -> bool {
    #[cfg(test)]
    tests::VERIFIED.with_borrow_mut(|hashes| hashes.push(hash.to_string()));
    match PasswordHash::new(hash) {
        Ok(parsed) => Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok(),
        Err(_) => false,
    }
}

/// A hash like those of the accounts, of a password that nobody knows.
static NO_ACCOUNT: LazyLock<String> =
    LazyLock::new(|| hash_password(&generate_token()).expect("hash of a random password"));

/// Checks the password of an account, or of none: the work is the same.
fn check_password(password: &str, hash: Option<&str>) -> bool {
    // Made at the first call whatever the account, and only then.
    let no_account = NO_ACCOUNT.as_str();
    let matches = verify_password(password, hash.unwrap_or(no_account));
    matches && hash.is_some()
}

/// Makes a token (32 random bytes in hexadecimal).
pub fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// What is stored of a token, never the token itself.
pub fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Makes a TOTP secret, in base32.
pub fn new_totp_secret() -> String {
    Secret::generate_secret().to_encoded().to_string()
}

fn build_totp(secret_b32: &str, account: &str) -> Result<TOTP, AppError> {
    let bytes = Secret::Encoded(secret_b32.to_string())
        .to_bytes()
        .map_err(|e| AppError::Internal(format!("invalid TOTP secret: {e:?}")))?;
    TOTP::new(
        Algorithm::SHA1,
        6,
        1,
        30,
        bytes,
        Some("Rayonne".to_string()),
        account.to_string(),
    )
    .map_err(|e| AppError::Internal(format!("initialisation TOTP : {e}")))
}

/// The period of 30 seconds a code belongs to. The previous and the next ones
/// are accepted too, since clocks differ.
pub fn totp_step(secret_b32: &str, code: &str) -> Option<i64> {
    let totp = build_totp(secret_b32, "").ok()?;
    let now = totp_now();
    let step = (now.saturating_sub(1)..=now + 1).find(|s| totp.generate(s * 30) == code)?;
    i64::try_from(step).ok()
}

fn totp_now() -> u64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.map_or(0, |d| d.as_secs()) / 30
}

/// The code of the current period, or of a later one.
#[cfg(test)]
pub fn totp_code(secret_b32: &str, later: u64) -> String {
    let totp = build_totp(secret_b32, "").unwrap();
    totp.generate((totp_now() + later) * 30)
}

/// The `otpauth://` address that the QR code holds.
pub fn totp_url(secret_b32: &str, account: &str) -> Result<String, AppError> {
    Ok(build_totp(secret_b32, account)?.get_url())
}

/// Who is signed in, from the header `Authorization: Bearer <token>`.
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub id: uuid::Uuid,
    pub email: String,
    pub is_global_admin: bool,
    /// Of the API token that a program sent. None for someone who signed in.
    pub limits: Option<Limits>,
    /// Hash of the token of their session, for someone who signed in.
    pub session: Option<String>,
    /// The libraries that they hide, and that are not shown now. For them, these do not exist.
    pub hidden: Vec<uuid::Uuid>,
    /// See [`Self::only_libraries`].
    reached: Option<Vec<uuid::Uuid>>,
}

impl AuthUser {
    /// Whose share of the server they use: their programs have another one.
    pub fn who(&self) -> share::Who {
        (self.id, self.limits.is_some())
    }

    /// Names them in the entry of the audit log.
    pub fn told(&self) {
        audit::actor(self.id, &self.email);
        if let Some(limits) = &self.limits {
            audit::detail("api_token", limits.name.as_str());
        }
    }

    pub fn has(&self, right: Right) -> bool {
        let rights = self.limits.as_ref().and_then(|l| l.rights.as_ref());
        rights.is_none_or(|rights| rights.contains(&right))
    }

    /// Requires a right that depends on what is asked, besides that of the route.
    pub fn ensure(&self, right: Right) -> Result<(), AppError> {
        match self.has(right) {
            true => Ok(()),
            false => Err(AppError::MissingRight(right.name())),
        }
    }

    /// The only libraries that the token reaches, or that are not hidden now. None if all those
    /// of its owner are reached. For queries: `$1::uuid[] IS NULL OR library_id = ANY($1)`.
    pub fn only_libraries(&self) -> Option<&[uuid::Uuid]> {
        self.reached.as_deref()
    }
}

#[derive(sqlx::FromRow)]
struct AuthRow {
    id: uuid::Uuid,
    email: String,
    is_global_admin: bool,
}

#[derive(sqlx::FromRow)]
struct SessionRow {
    #[sqlx(flatten)]
    user: AuthRow,
    #[sqlx(flatten)]
    reach: hidden::Reach,
}

/// Finds who a session token belongs to.
async fn session_user(pool: &sqlx::PgPool, token: &str) -> Result<Option<AuthUser>, AppError> {
    let hash = token_hash(token);
    let row: Option<SessionRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT u.id, u.email::text AS email, u.is_global_admin, {} \
         FROM sessions s JOIN users u ON u.id = s.user_id \
         WHERE s.token_hash = $1 AND s.expires_at > now() AND u.deactivated_at IS NULL",
        hidden::columns(true)
    )))
    .bind(&hash)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| {
        let mut user = row.user.signed_in();
        user.session = Some(hash);
        row.reach.limit(&mut user);
        user
    }))
}

#[derive(sqlx::FromRow)]
struct TokenRow {
    #[sqlx(flatten)]
    owner: AuthRow,
    token: uuid::Uuid,
    name: String,
    rights: Option<Vec<String>>,
    libraries: Option<Vec<uuid::Uuid>>,
    #[sqlx(flatten)]
    reach: hidden::Reach,
}

/// Finds who a personal API token belongs to, unless it is over. Refuses what the token
/// has no right to do.
async fn api_token_user(
    state: &AppState,
    token: &str,
    parts: &mut Parts,
) -> Result<Option<AuthUser>, AppError> {
    /// The request has been counted: several parts of a route may ask who sends it.
    #[derive(Clone)]
    struct Counted;

    let pool = &state.pool;
    let hash = token_hash(token);
    let Some(row) = valid_token(pool, Some(&hash), None).await? else {
        return Ok(None);
    };
    if parts.extensions.insert(Counted).is_none() {
        spend(state, row.token)?;
    }
    used(pool, row.token).await;
    let user = row.limited();
    let path = parts.extensions.get::<MatchedPath>();
    let access = path.and_then(|path| {
        let path = path.as_str();
        rights::access(&parts.method, rights::below_api(path))
    });
    if access == Some(Access::Person) {
        return Err(AppError::Forbidden);
    }
    if let Some(right) = user
        .limits
        .as_ref()
        .and_then(|limits| limits.missing(access))
    {
        return Err(AppError::MissingRight(right));
    }
    Ok(Some(user))
}

/// Remembers when a token was used, to the minute: programs send many requests at once.
async fn used(pool: &sqlx::PgPool, token: uuid::Uuid) {
    let _ = sqlx::query(
        "UPDATE api_tokens SET last_used_at = now() WHERE id = $1 \
         AND (last_used_at IS NULL OR last_used_at < now() - interval '1 minute')",
    )
    .bind(token)
    .execute(pool)
    .await;
}

/// Counts a request against what a token can send, however it came: by itself or with a link.
fn spend(state: &AppState, token: uuid::Uuid) -> Result<(), AppError> {
    let rate = state.token_rate.spend(&token.to_string());
    rate.map_err(AppError::TooFast)
}

/// Counts a request of an assistant that someone connected, as those of the other tokens.
pub async fn count(state: &AppState, connection: uuid::Uuid) -> Result<(), AppError> {
    spend(state, connection)?;
    used(&state.pool, connection).await;
    Ok(())
}

/// The token that has this hash or this identifier, unless it is over.
async fn valid_token(
    pool: &sqlx::PgPool,
    hash: Option<&str>,
    id: Option<uuid::Uuid>,
) -> sqlx::Result<Option<TokenRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT u.id, u.email::text AS email, u.is_global_admin, t.id AS token, t.name, t.rights, \
         CASE WHEN NOT t.all_libraries THEN ARRAY(SELECT l.library_id \
           FROM api_token_libraries l WHERE l.token_id = t.id ORDER BY 1) END AS libraries, {} \
         FROM api_tokens t JOIN users u ON u.id = t.user_id \
         WHERE (t.token_hash = $1 OR t.id = $2) AND NOT t.revoked AND u.deactivated_at IS NULL \
         AND (t.expires_at IS NULL OR t.expires_at > now())",
        hidden::columns(false)
    )))
    .bind(hash)
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Who a token belongs to, with what it can do now. None if it is over.
pub async fn token_owner(pool: &sqlx::PgPool, id: uuid::Uuid) -> sqlx::Result<Option<AuthUser>> {
    let row = valid_token(pool, None, Some(id)).await?;
    Ok(row.map(TokenRow::limited))
}

/// Refuses someone whose account, session or token has ended since they asked, or whose token has
/// fewer rights: a file can take long to come.
pub async fn still(pool: &sqlx::PgPool, user: &AuthUser) -> Result<(), AppError> {
    let is_same = match &user.limits {
        Some(limits) => {
            let row = valid_token(pool, None, Some(limits.token)).await?;
            let now = row.and_then(|row| row.limited().limits);
            now.is_some_and(|now| now.rights == limits.rights && now.libraries == limits.libraries)
        }
        None => {
            sqlx::query_scalar(
                "SELECT EXISTS (SELECT FROM users WHERE id = $1 AND deactivated_at IS NULL) \
                 AND ($2::text IS NULL OR EXISTS (SELECT FROM sessions \
                      WHERE token_hash = $2 AND user_id = $1 AND expires_at > now()))",
            )
            .bind(user.id)
            .bind(&user.session)
            .fetch_one(pool)
            .await?
        }
    };
    match is_same {
        true => Ok(()),
        false => Err(AppError::Unauthorized),
    }
}

/// Checks the rights again while something long is sent.
pub struct Again {
    often: Duration,
    checked: Instant,
    next: Instant,
}

impl Again {
    /// Without an answer of the database, what was allowed goes on for this long.
    const UNKNOWN: Duration = Duration::from_secs(600);
    const RETRY: Duration = Duration::from_secs(10);

    pub fn every(often: Duration) -> Self {
        let now = Instant::now();
        Self {
            often,
            checked: now,
            next: now + often,
        }
    }

    /// Runs `check` if it is time to. Only a refusal, or a database that is absent for long,
    /// stops what is sent.
    pub async fn check(
        &mut self,
        check: impl Future<Output = Result<(), AppError>>,
    ) -> Result<(), AppError> {
        if Instant::now() < self.next {
            return Ok(());
        }
        match check.await {
            Ok(()) => *self = Self::every(self.often),
            Err(AppError::Database(e)) if self.checked.elapsed() < self.often + Self::UNKNOWN => {
                tracing::warn!(error = %e, "the rights of a reader could not be checked again");
                self.next = Instant::now() + Self::RETRY.min(self.often);
            }
            Err(refusal) => return Err(refusal),
        }
        Ok(())
    }
}

/// Refuses who can no longer read a library, as [`still`], but other libraries of a token do not
/// matter. A library that is hidden again after its few minutes does not stop what was asked for
/// meanwhile. Returns whether its files can be downloaded.
pub async fn still_reads(
    pool: &sqlx::PgPool,
    user: &AuthUser,
    library: uuid::Uuid,
) -> Result<bool, AppError> {
    let can_download = match &user.limits {
        Some(limits) => {
            let now = token_owner(pool, limits.token).await?;
            let now = now.ok_or(AppError::Unauthorized)?;
            if now.limits.as_ref().map(|l| &l.rights) != Some(&limits.rights) {
                return Err(AppError::Unauthorized);
            }
            library_access(pool, &now, library).await?.1
        }
        None => {
            still(pool, user).await?;
            library_access(pool, user, library).await?.1
        }
    };
    Ok(can_download)
}

impl TokenRow {
    fn limited(self) -> AuthUser {
        let mut user = self.owner.signed_in();
        let rights = self.rights.as_ref();
        user.limits = Some(Limits {
            token: self.token,
            rights: rights.map(|names| names.iter().filter_map(|n| Right::from_name(n)).collect()),
            libraries: self.libraries,
            name: self.name,
        });
        self.reach.limit(&mut user);
        user.told();
        user
    }
}

impl AuthRow {
    fn signed_in(self) -> AuthUser {
        audit::actor(self.id, &self.email);
        AuthUser {
            id: self.id,
            email: self.email,
            is_global_admin: self.is_global_admin,
            limits: None,
            session: None,
            hidden: Vec::new(),
            reached: None,
        }
    }
}

/// What follows the scheme in the `Authorization` header.
pub fn authorization<'a>(parts: &'a Parts, scheme: &str) -> Option<&'a str> {
    let header = parts.headers.get(axum::http::header::AUTHORIZATION)?;
    let (found, value) = header.to_str().ok()?.split_once(' ')?;
    found.eq_ignore_ascii_case(scheme).then_some(value.trim())
}

#[axum::async_trait]
impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        let token = authorization(parts, "Bearer").ok_or(AppError::Unauthorized)?;
        let token = token.to_string();
        let user = match session_user(&state.pool, &token).await? {
            Some(user) => Some(user),
            None => api_token_user(state, &token, parts).await?,
        };
        let user = user.ok_or(AppError::Unauthorized)?;
        if share::take(parts, &user).await? {
            still(&state.pool, &user).await?;
        }
        Ok(user)
    }
}

/// Someone who signed in, not a program with an API token. Otherwise, whoever
/// steals a token could make others, which would outlive it.
pub struct SessionUser(pub AuthUser);

#[axum::async_trait]
impl FromRequestParts<AppState> for SessionUser {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        let token = authorization(parts, "Bearer").ok_or(AppError::Unauthorized)?;
        let token = token.to_string();
        if let Some(user) = session_user(&state.pool, &token).await? {
            if share::take(parts, &user).await? {
                still(&state.pool, &user).await?;
            }
            return Ok(Self(user));
        }
        match api_token_user(state, &token, parts).await? {
            Some(_) => Err(AppError::Forbidden),
            None => Err(AppError::Unauthorized),
        }
    }
}

/// A user, or their reading application: these only know how to send a name and
/// a password, which is then an API token.
///
/// Only for what such applications read. Browsers remember these passwords and
/// send them by themselves, even when another site makes the request.
pub struct ReaderUser(pub AuthUser);

#[axum::async_trait]
impl FromRequestParts<AppState> for ReaderUser {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        if let Some(basic) = authorization(parts, "Basic").map(basic_password) {
            let user = match basic {
                Some(token) => api_token_user(state, &token, parts).await,
                None => Ok(None),
            };
            let user = user.map_err(IntoResponse::into_response)?;
            let user = user.ok_or_else(ask_password)?;
            let waited = share::take(parts, &user).await;
            if waited.map_err(IntoResponse::into_response)? {
                let still = still(&state.pool, &user).await;
                still.map_err(IntoResponse::into_response)?;
            }
            return Ok(Self(user));
        }
        match AuthUser::from_request_parts(parts, state).await {
            Ok(user) => Ok(Self(user)),
            // The web interface sends its token. If it has expired, the browser
            // must not ask for a password.
            Err(AppError::Unauthorized) if authorization(parts, "Bearer").is_none() => {
                Err(ask_password())
            }
            Err(e) => Err(e.into_response()),
        }
    }
}

fn basic_password(value: &str) -> Option<String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(value)
        .ok()?;
    let text = String::from_utf8(bytes).ok()?;
    Some(text.split_once(':')?.1.to_string())
}

fn ask_password() -> Response {
    let ask = [(
        axum::http::header::WWW_AUTHENTICATE,
        "Basic realm=\"Rayonne\", charset=\"UTF-8\"",
    )];
    (ask, AppError::Unauthorized).into_response()
}

/// Requires a global administrator.
pub fn ensure_global_admin(user: &AuthUser) -> Result<(), AppError> {
    if user.is_global_admin {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// Requires the right to manage the library: members, settings, import, export
/// and indexing.
pub async fn ensure_library_admin(
    pool: &sqlx::PgPool,
    user: &AuthUser,
    library_id: uuid::Uuid,
) -> Result<(), AppError> {
    ensure_role(pool, user, library_id, &["admin"]).await
}

/// Requires the right to change the books of the library.
pub async fn ensure_library_write(
    pool: &sqlx::PgPool,
    user: &AuthUser,
    library_id: uuid::Uuid,
) -> Result<(), AppError> {
    ensure_role(pool, user, library_id, &["read_write", "admin"]).await
}

async fn ensure_role(
    pool: &sqlx::PgPool,
    user: &AuthUser,
    library_id: uuid::Uuid,
    allowed: &[&str],
) -> Result<(), AppError> {
    let (role, _can_download) = library_access(pool, user, library_id).await?;
    if allowed.contains(&role.as_str()) {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// Requires access to a library, and gives the role of the user and whether they can
/// download. Only the members of a library have rights on it: a global administrator
/// manages the server, not the libraries of others. A token has no more rights than its
/// owner at this moment.
pub async fn library_access(
    pool: &sqlx::PgPool,
    user: &AuthUser,
    library_id: uuid::Uuid,
) -> Result<(String, bool), AppError> {
    if !user
        .only_libraries()
        .is_none_or(|reached| reached.contains(&library_id))
    {
        return Err(AppError::Forbidden);
    }
    let row: Option<(String, bool)> = sqlx::query_as(
        "SELECT role::text, can_download FROM library_members WHERE user_id = $1 AND library_id = $2",
    )
    .bind(user.id)
    .bind(library_id)
    .fetch_optional(pool)
    .await?;
    let (role, can_download) = row.ok_or(AppError::Forbidden)?;
    Ok((role, can_download && user.has(Right::Download)))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    thread_local! {
        /// Hashes that passwords were compared with.
        pub static VERIFIED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    fn cost(hash: &str) -> String {
        let hash = PasswordHash::new(hash).unwrap();
        let length = hash.hash.unwrap().len();
        let (algorithm, version) = (hash.algorithm, hash.version);
        format!("{algorithm} {version:?} {} {length}", hash.params)
    }

    #[sqlx::test]
    async fn rights_that_ended_during_a_wait_are_seen(pool: sqlx::PgPool) {
        let app = crate::test_support::TestApp::new(pool.clone());
        let libraries = [app.library().await, app.library().await];
        let owner = app.member(libraries[0], "read_write", true).await;
        app.join(libraries[1], &owner, "read_write", true).await;
        app.program(&owner, Some(&["catalogue", "add"]), Some(&libraries))
            .await;
        let id = sqlx::query_scalar("SELECT id FROM api_tokens")
            .fetch_one(&pool)
            .await
            .unwrap();
        let program = token_owner(&pool, id).await.unwrap().unwrap();
        let mut person = program.clone();
        person.limits = None;
        still(&pool, &program).await.unwrap();
        still(&pool, &person).await.unwrap();
        for change in [
            "UPDATE api_tokens SET rights = '{catalogue}'",
            "UPDATE api_tokens SET rights = '{catalogue,add}', revoked = true",
            "UPDATE users SET deactivated_at = now()",
        ] {
            sqlx::query(change).execute(&pool).await.unwrap();
            assert!(still(&pool, &program).await.is_err(), "{change}");
        }
        assert!(still(&pool, &person).await.is_err());
    }

    #[sqlx::test]
    async fn a_session_closed_during_a_wait_is_seen(pool: sqlx::PgPool) {
        let app = crate::test_support::TestApp::new(pool.clone());
        let token = app.user().await;
        let user = session_user(&pool, &token.0).await.unwrap().unwrap();
        still(&pool, &user).await.unwrap();
        for change in [
            "UPDATE sessions SET expires_at = now()",
            "DELETE FROM sessions",
        ] {
            sqlx::query(change).execute(&pool).await.unwrap();
            assert!(still(&pool, &user).await.is_err(), "{change}");
        }
    }

    #[tokio::test]
    async fn strangers_do_not_take_the_places_of_the_others() {
        let (end, ended) = std::sync::mpsc::channel::<()>();
        let ended = std::sync::Arc::new(std::sync::Mutex::new(ended));
        let wait = || {
            let ended = ended.clone();
            on_password(For::Strangers, move || ended.lock().unwrap().recv().is_ok())
        };
        let all: Vec<_> = (0..256).map(|_| tokio::spawn(wait())).collect();
        tokio::task::yield_now().await;
        assert!(on_password(For::Known, || true).await.unwrap());
        // Nor does this tell that an address has no account.
        let start = Instant::now();
        assert!(!is_password_of("password", None).await.unwrap());
        assert!(start.elapsed() < PASSWORD_WAIT / 2);
        drop(end);
        for one in all {
            one.await.unwrap().ok();
        }
    }

    #[test]
    fn checking_no_account_is_the_same_work() {
        let hash = hash_password("password").unwrap();
        assert!(check_password("password", Some(&hash)));
        assert!(!check_password("Password", Some(&hash)));
        assert!(!check_password("password", None));

        let verified = VERIFIED.take();
        assert_eq!(verified.len(), 3);
        assert_ne!(verified[2], hash);
        assert_eq!(cost(&verified[2]), cost(&hash));
    }
}
