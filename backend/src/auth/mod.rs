pub mod bootstrap;

use argon2::password_hash::{
    rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString,
};
use argon2::Argon2;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use rand::RngCore;
use sha2::{Digest, Sha256};
use totp_rs::{Algorithm, Secret, TOTP};

use crate::audit;
use crate::error::AppError;
use crate::routes::AppState;

/// Hache un mot de passe avec Argon2id.
pub fn hash_password(password: &str) -> Result<String, AppError> {
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| AppError::Internal(format!("hachage Argon2 : {e}")))?;
    Ok(hash.to_string())
}

/// Vérifie un mot de passe contre son empreinte Argon2.
pub fn verify_password(password: &str, hash: &str) -> bool {
    match PasswordHash::new(hash) {
        Ok(parsed) => Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok(),
        Err(_) => false,
    }
}

/// Génère un jeton de session opaque (hex de 32 octets aléatoires).
pub fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Empreinte stockée en base pour un jeton (le jeton brut n'est jamais stocké).
pub fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Génère un nouveau secret TOTP encodé en base32.
pub fn new_totp_secret() -> String {
    Secret::generate_secret().to_encoded().to_string()
}

fn build_totp(secret_b32: &str, account: &str) -> Result<TOTP, AppError> {
    let bytes = Secret::Encoded(secret_b32.to_string())
        .to_bytes()
        .map_err(|e| AppError::Internal(format!("secret TOTP invalide : {e:?}")))?;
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

/// Vérifie un code TOTP (tolérance de ±1 pas de 30 s).
pub fn verify_totp(secret_b32: &str, account: &str, code: &str) -> bool {
    match build_totp(secret_b32, account) {
        Ok(totp) => totp.check_current(code).unwrap_or(false),
        Err(_) => false,
    }
}

/// URL `otpauth://` pour l'enrôlement (présentée en QR code côté interface).
pub fn totp_url(secret_b32: &str, account: &str) -> Result<String, AppError> {
    Ok(build_totp(secret_b32, account)?.get_url())
}

/// Utilisateur authentifié, extrait de l'en-tête `Authorization: Bearer <jeton>`.
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub id: uuid::Uuid,
    pub email: String,
    pub is_global_admin: bool,
}

#[derive(sqlx::FromRow)]
struct AuthRow {
    id: uuid::Uuid,
    email: String,
    is_global_admin: bool,
}

#[axum::async_trait]
impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|h| h.strip_prefix("Bearer "))
            .ok_or(AppError::Unauthorized)?;

        let row: Option<AuthRow> = sqlx::query_as(
            r#"
            SELECT u.id, u.email::text AS email, u.is_global_admin
            FROM sessions s
            JOIN users u ON u.id = s.user_id
            WHERE s.token_hash = $1 AND s.expires_at > now()
            "#,
        )
        .bind(token_hash(token))
        .fetch_optional(&state.pool)
        .await?;

        let row = match row {
            Some(r) => r,
            None => {
                // Repli sur un jeton d'API personnel (révocable).
                let hash = token_hash(token);
                let api: Option<AuthRow> = sqlx::query_as(
                    r#"
                    SELECT u.id, u.email::text AS email, u.is_global_admin
                    FROM api_tokens t
                    JOIN users u ON u.id = t.user_id
                    WHERE t.token_hash = $1 AND NOT t.revoked
                    "#,
                )
                .bind(&hash)
                .fetch_optional(&state.pool)
                .await?;
                let r = api.ok_or(AppError::Unauthorized)?;
                audit::detail("api_token", true);
                let _ =
                    sqlx::query("UPDATE api_tokens SET last_used_at = now() WHERE token_hash = $1")
                        .bind(&hash)
                        .execute(&state.pool)
                        .await;
                r
            }
        };
        audit::actor(row.id, &row.email);
        Ok(AuthUser {
            id: row.id,
            email: row.email,
            is_global_admin: row.is_global_admin,
        })
    }
}

/// Vérifie que l'utilisateur est administrateur global.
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

/// Vérifie l'accès en lecture de l'utilisateur à une bibliothèque et renvoie
/// son rôle et son droit de téléchargement. Un administrateur global a tout accès.
pub async fn library_access(
    pool: &sqlx::PgPool,
    user: &AuthUser,
    library_id: uuid::Uuid,
) -> Result<(String, bool), AppError> {
    if user.is_global_admin {
        return Ok(("admin".to_string(), true));
    }
    let row: Option<(String, bool)> = sqlx::query_as(
        "SELECT role::text, can_download FROM library_members WHERE user_id = $1 AND library_id = $2",
    )
    .bind(user.id)
    .bind(library_id)
    .fetch_optional(pool)
    .await?;
    row.ok_or(AppError::Forbidden)
}
