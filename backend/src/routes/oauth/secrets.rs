//! The secrets of an assistant that someone connected: a code, once, then tokens that change
//! all the time. The connection itself is an API token, with its limits: see `tokens.rs`.

use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::audit;
use crate::auth;
use crate::error::AppError;

const CODE_SECONDS: i32 = 60;
pub const ACCESS_SECONDS: i32 = 3600;
/// A connection that is not used for as long is over.
pub const REFRESH_DAYS: i32 = 90;
/// An answer can be lost on the network: the same refresh token works again for as long, if
/// nobody has used those that it gave.
const LOST_SECONDS: i32 = 60;

pub struct Given {
    pub access: String,
    pub refresh: String,
    pub seconds: i64,
    pub rights: Vec<String>,
}

/// What an assistant brings with its code.
pub struct Proof<'a> {
    pub client: &'a str,
    pub redirect_uri: &'a str,
    pub verifier: &'a str,
}

/// Makes the code of a new connection.
pub async fn code(
    db: &mut PgConnection,
    connection: Uuid,
    redirect_uri: &str,
    challenge: &str,
) -> sqlx::Result<String> {
    let code = auth::generate_token();
    sqlx::query(
        "INSERT INTO oauth_secrets (secret_hash, token_id, kind, redirect_uri, challenge, expires_at) \
         VALUES ($1, $2, 'code', $3, $4, now() + make_interval(secs => $5))",
    )
    .bind(auth::token_hash(&code))
    .bind(connection)
    .bind(redirect_uri)
    .bind(challenge)
    .bind(f64::from(CODE_SECONDS))
    .execute(db)
    .await?;
    Ok(code)
}

#[derive(sqlx::FromRow)]
struct Secret {
    connection: Uuid,
    client_id: String,
    name: String,
    owner: Uuid,
    rights: Vec<String>,
    /// Whether the connection works.
    alive: bool,
    redirect_uri: Option<String>,
    challenge: Option<String>,
    over: bool,
    used: bool,
    /// So little ago that the answer may have been lost.
    just_used: bool,
}

/// Finds a secret. Until the end of the transaction, nobody else can use its connection.
async fn open(db: &mut PgConnection, kind: &str, secret: &str) -> sqlx::Result<Option<Secret>> {
    sqlx::query_as(
        "SELECT t.id AS connection, t.client_id, t.name, t.user_id AS owner, t.rights, \
         NOT t.revoked AND u.deactivated_at IS NULL \
           AND (t.expires_at IS NULL OR t.expires_at > now()) AS alive, \
         s.redirect_uri, s.challenge, s.expires_at <= now() AS over, s.used_at IS NOT NULL AS used, \
         COALESCE(s.used_at > clock_timestamp() - make_interval(secs => $3), false) AS just_used \
         FROM oauth_secrets s JOIN api_tokens t ON t.id = s.token_id JOIN users u ON u.id = t.user_id \
         WHERE s.secret_hash = $1 AND s.kind = $2 FOR UPDATE OF t, s",
    )
    .bind(auth::token_hash(secret))
    .bind(kind)
    .bind(f64::from(LOST_SECONDS))
    .fetch_optional(db)
    .await
}

/// The connection of a secret, to count its requests.
pub async fn connection(pool: &PgPool, secret: &str) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar("SELECT token_id FROM oauth_secrets WHERE secret_hash = $1")
        .bind(auth::token_hash(secret))
        .fetch_optional(pool)
        .await
}

/// Gives the first tokens for a code. None if the assistant must ask the person again.
pub async fn exchange(
    pool: &PgPool,
    code: &str,
    proof: Proof<'_>,
) -> Result<Option<Given>, AppError> {
    let mut tx = pool.begin().await?;
    let Some(found) = open(&mut tx, "code", code).await? else {
        return Ok(None);
    };
    if !found.alive {
        return Ok(None);
    }
    if found.used {
        // Someone stole it, and it cannot be told who.
        end(&mut tx, &found).await?;
        tx.commit().await?;
        tell_end(pool, &found).await?;
        return Ok(None);
    }
    let is_proved = found.client_id == proof.client
        && found.redirect_uri.as_deref() == Some(proof.redirect_uri)
        && found.challenge == super::challenge(proof.verifier);
    if found.over || !is_proved {
        return Ok(None);
    }
    let given = give(&mut tx, code, found).await?;
    tx.commit().await?;
    Ok(Some(given))
}

/// Gives other tokens for a refresh token, which does not work any more. None as above.
pub async fn refresh(pool: &PgPool, token: &str, client: &str) -> Result<Option<Given>, AppError> {
    let mut tx = pool.begin().await?;
    let Some(found) = open(&mut tx, "refresh", token).await? else {
        return Ok(None);
    };
    if !found.alive {
        return Ok(None);
    }
    if found.used {
        // Used after this one: those that it gave arrived.
        let went_on: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM oauth_secrets later, oauth_secrets this \
             WHERE this.secret_hash = $1 AND later.token_id = this.token_id \
             AND later.kind = 'refresh' AND later.used_at > this.used_at)",
        )
        .bind(auth::token_hash(token))
        .fetch_one(&mut *tx)
        .await?;
        if !found.just_used || went_on {
            end(&mut tx, &found).await?;
            tx.commit().await?;
            tell_end(pool, &found).await?;
            return Ok(None);
        }
    }
    if found.over || found.client_id != client {
        return Ok(None);
    }
    let given = give(&mut tx, token, found).await?;
    tx.commit().await?;
    Ok(Some(given))
}

/// Replaces a secret by an access token and a refresh token.
async fn give(db: &mut PgConnection, used: &str, found: Secret) -> sqlx::Result<Given> {
    if !found.used {
        // Two refresh tokens wait when an answer was lost: only one of them goes on.
        sqlx::query(
            "UPDATE oauth_secrets \
             SET used_at = CASE WHEN secret_hash = $2 THEN clock_timestamp() ELSE now() END \
             WHERE token_id = $1 AND used_at IS NULL AND (secret_hash = $2 OR kind = 'refresh')",
        )
        .bind(found.connection)
        .bind(auth::token_hash(used))
        .execute(&mut *db)
        .await?;
    }
    sqlx::query(
        "DELETE FROM oauth_secrets WHERE token_id = $1 AND expires_at < now() - interval '1 day'",
    )
    .bind(found.connection)
    .execute(&mut *db)
    .await?;
    let access = format!("rayonne_access_{}", auth::generate_token());
    let refresh = format!("rayonne_refresh_{}", auth::generate_token());
    let mut seconds = 0;
    for (kind, secret, during) in [
        ("access", &access, i64::from(ACCESS_SECONDS)),
        ("refresh", &refresh, i64::from(REFRESH_DAYS) * 24 * 3600),
    ] {
        // Not after the end that the person chose.
        let left: i64 = sqlx::query_scalar(
            "INSERT INTO oauth_secrets (secret_hash, token_id, kind, expires_at) \
             SELECT $1, id, $3, LEAST(expires_at, now() + make_interval(secs => $4)) \
             FROM api_tokens WHERE id = $2 \
             RETURNING ceil(extract(epoch FROM expires_at - now()))::bigint",
        )
        .bind(auth::token_hash(secret))
        .bind(found.connection)
        .bind(kind)
        .bind(during as f64)
        .fetch_one(&mut *db)
        .await?;
        if kind == "access" {
            seconds = left;
        }
    }
    Ok(Given {
        access,
        refresh,
        seconds,
        rights: found.rights,
    })
}

async fn end(db: &mut PgConnection, found: &Secret) -> sqlx::Result<()> {
    sqlx::query("UPDATE api_tokens SET revoked = true WHERE id = $1")
        .bind(found.connection)
        .execute(db)
        .await?;
    Ok(())
}

async fn tell_end(pool: &PgPool, found: &Secret) -> sqlx::Result<()> {
    tracing::warn!(connection = %found.connection, "a secret was used twice: connection ended");
    let details: Value = json!({ "api_token": found.name, "reason": "used_twice" });
    let owner = Some(found.owner);
    let mut db = pool.acquire().await?;
    audit::ended(&mut db, "assistant.stop", "success", None, owner, details).await
}

/// The connection of an access token that is not over.
pub async fn connected(pool: &PgPool, access: &str) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar(
        "SELECT token_id FROM oauth_secrets \
         WHERE secret_hash = $1 AND kind = 'access' AND expires_at > now()",
    )
    .bind(auth::token_hash(access))
    .fetch_optional(pool)
    .await
}

/// Forgets connections that cannot come back: nobody used their code, or they were not used
/// for too long.
pub async fn forget(pool: &PgPool) -> sqlx::Result<u64> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM oauth_secrets WHERE expires_at < now() - interval '1 day'")
        .execute(&mut *tx)
        .await?;
    let done = sqlx::query(
        "DELETE FROM api_tokens t WHERE client_id IS NOT NULL \
         AND created_at < now() - interval '1 day' \
         AND NOT EXISTS (SELECT FROM oauth_secrets s WHERE s.token_id = t.id)",
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(done.rows_affected())
}
