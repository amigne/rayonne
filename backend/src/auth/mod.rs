pub mod bootstrap;

use argon2::password_hash::{
    rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString,
};
use argon2::Argon2;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use rand::RngCore;
use sha2::{Digest, Sha256};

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

        let row = row.ok_or(AppError::Unauthorized)?;
        Ok(AuthUser {
            id: row.id,
            email: row.email,
            is_global_admin: row.is_global_admin,
        })
    }
}
