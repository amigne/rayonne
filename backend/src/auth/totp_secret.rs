//! Protects the secrets of authenticator apps with the master key. The format is
//! in `docs/encryption.md`.

use anyhow::{Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::sealed::{self, Key};

/// Base32, as secrets were stored at first, has neither lower case nor colons.
const PREFIX: &str = "v1:";
const LABEL: &[u8] = b"rayonne totp secret v1 ";

/// Only opens for the same account: copied to another one, it is of no use.
fn associated(user: Uuid) -> Vec<u8> {
    [LABEL, user.as_bytes()].concat()
}

pub fn seal(master: &Key, user: Uuid, secret: &str) -> Result<String> {
    let bytes = sealed::seal_value(master, &associated(user), secret.as_bytes())?;
    Ok(format!("{PREFIX}{}", BASE64.encode(bytes)))
}

pub fn open(master: &Key, user: Uuid, stored: &str) -> Result<String> {
    let text = stored.strip_prefix(PREFIX).context("not encrypted")?;
    let bytes = BASE64.decode(text).context("not in base64")?;
    let secret = sealed::open_value(master, &associated(user), &bytes)?;
    Ok(String::from_utf8(secret)?)
}

#[derive(sqlx::FromRow)]
struct Stored {
    id: Uuid,
    email: String,
    totp_secret: Option<String>,
    totp_pending_secret: Option<String>,
}

const STORED: &str = "SELECT id, email::text AS email, totp_secret, totp_pending_secret \
     FROM users WHERE totp_secret IS NOT NULL OR totp_pending_secret IS NOT NULL \
     ORDER BY email";

async fn save(db: &mut PgConnection, row: &Stored) -> Result<()> {
    sqlx::query("UPDATE users SET totp_secret = $2, totp_pending_secret = $3 WHERE id = $1")
        .bind(row.id)
        .bind(&row.totp_secret)
        .bind(&row.totp_pending_secret)
        .execute(db)
        .await?;
    Ok(())
}

/// Encrypts the secrets that are not yet. All of them, or none if it stops.
pub async fn protect(pool: &PgPool, master: &Key) -> Result<usize> {
    change(pool, |user, stored| {
        if stored.starts_with(PREFIX) {
            return Ok(None);
        }
        seal(master, user, stored).map(Some)
    })
    .await
}

/// Encrypts the secrets with another key. All of them, or none if it stops.
pub async fn rotate(pool: &PgPool, old: &Key, new: &Key) -> Result<usize> {
    change(pool, |user, stored| {
        if open(new, user, stored).is_ok() {
            return Ok(None);
        }
        let secret = if stored.starts_with(PREFIX) {
            // What neither key opens was lost before, and stays as it is.
            let Ok(secret) = open(old, user, stored) else {
                return Ok(None);
            };
            secret
        } else {
            stored.to_string()
        };
        seal(new, user, &secret).map(Some)
    })
    .await
}

/// Replaces the secrets for which `new` gives another value, and counts the
/// accounts concerned.
async fn change(
    pool: &PgPool,
    new: impl Fn(Uuid, &str) -> Result<Option<String>>,
) -> Result<usize> {
    let mut changed = 0;
    let mut tx = pool.begin().await?;
    let rows: Vec<Stored> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{STORED} FOR UPDATE")))
        .fetch_all(&mut *tx)
        .await?;
    for mut row in rows {
        let mut done = true;
        for secret in [&mut row.totp_secret, &mut row.totp_pending_secret] {
            let Some(stored) = secret else { continue };
            let value =
                new(row.id, stored).with_context(|| format!("second factor of {}", row.email))?;
            if let Some(value) = value {
                *stored = value;
                done = false;
            }
        }
        if !done {
            save(&mut tx, &row).await?;
            changed += 1;
        }
    }
    tx.commit().await?;
    Ok(changed)
}

/// Accounts whose second factor this master key cannot read.
pub async fn lost(pool: &PgPool, master: &Key) -> Result<Vec<String>> {
    let rows: Vec<Stored> = sqlx::query_as(STORED).fetch_all(pool).await?;
    let lost = rows.into_iter().filter(|row| {
        let secret = row.totp_secret.as_deref();
        secret.is_some_and(|s| s.starts_with(PREFIX) && open(master, row.id, s).is_err())
    });
    Ok(lost.map(|row| row.email).collect())
}

/// How many accounts have an encrypted secret, and how many of them this key cannot read.
pub async fn readable(pool: &PgPool, master: &Key) -> Result<(usize, usize)> {
    let rows: Vec<Stored> = sqlx::query_as(STORED).fetch_all(pool).await?;
    let secret = |row: &Stored| row.totp_secret.clone();
    let all = rows.iter().filter_map(secret);
    let all = all.filter(|secret| secret.starts_with(PREFIX)).count();
    Ok((all, lost(pool, master).await?.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: Key = [7; 32];
    const NEW: Key = [8; 32];
    const SECRET: &str = "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP";

    async fn account(pool: &PgPool, email: &str, on: Option<&str>, pending: Option<&str>) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO users (email, password_hash, totp_secret, totp_pending_secret) \
             VALUES ($1, '', $2, $3) RETURNING id",
        )
        .bind(email)
        .bind(on)
        .bind(pending)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn stored(pool: &PgPool, user: Uuid) -> [Option<String>; 2] {
        let (on, pending) =
            sqlx::query_as("SELECT totp_secret, totp_pending_secret FROM users WHERE id = $1")
                .bind(user)
                .fetch_one(pool)
                .await
                .unwrap();
        [on, pending]
    }

    #[test]
    fn a_secret_opens_for_its_account_and_key_only() {
        let (ada, bob) = (Uuid::new_v4(), Uuid::new_v4());
        let sealed = seal(&OLD, ada, SECRET).unwrap();
        assert!(!sealed.contains(SECRET));
        assert_ne!(sealed, seal(&OLD, ada, SECRET).unwrap());
        assert_eq!(open(&OLD, ada, &sealed).unwrap(), SECRET);
        assert!(open(&OLD, bob, &sealed).is_err());
        assert!(open(&NEW, ada, &sealed).is_err());
        for wrong in [SECRET, "", "v1:", "v1:AAAA", "v1:?"] {
            assert!(open(&OLD, ada, wrong).is_err(), "{wrong}");
        }
    }

    /// What `docs/encryption.md` describes, made by another program.
    #[test]
    fn the_format_does_not_change() {
        let user = Uuid::from_bytes([1; 16]);
        let sealed = include_str!("../../testdata/totp-secret-v1.txt").trim();
        assert_eq!(open(&OLD, user, sealed).unwrap(), SECRET);
    }

    #[sqlx::test]
    async fn older_secrets_are_encrypted_once(pool: PgPool) {
        let ada = account(&pool, "ada@example.org", Some(SECRET), None).await;
        let bob = account(&pool, "bob@example.org", None, Some(SECRET)).await;
        let eve = account(&pool, "eve@example.org", None, None).await;
        // Done already, as when an older server has been running since.
        let sealed = seal(&OLD, ada, SECRET).unwrap();
        let done = account(&pool, "done@example.org", Some(&sealed), None).await;

        assert_eq!(protect(&pool, &OLD).await.unwrap(), 2);
        let [on, pending] = stored(&pool, ada).await;
        assert_eq!(open(&OLD, ada, &on.unwrap()).unwrap(), SECRET);
        assert_eq!(pending, None);
        let [on, pending] = stored(&pool, bob).await;
        assert_eq!(on, None);
        assert_eq!(open(&OLD, bob, &pending.unwrap()).unwrap(), SECRET);
        assert_eq!(stored(&pool, eve).await, [None, None]);
        assert_eq!(stored(&pool, done).await, [Some(sealed), None]);
        assert_eq!(protect(&pool, &OLD).await.unwrap(), 0);
    }

    #[sqlx::test]
    async fn the_master_key_can_be_changed(pool: PgPool) {
        let ada = account(&pool, "ada@example.org", None, None).await;
        let sealed = seal(&OLD, ada, SECRET).unwrap();
        sqlx::query("UPDATE users SET totp_secret = $1")
            .bind(sealed)
            .execute(&pool)
            .await
            .unwrap();
        // This one was never encrypted.
        let bob = account(&pool, "bob@example.org", Some(SECRET), Some(SECRET)).await;

        assert_eq!(lost(&pool, &NEW).await.unwrap(), ["ada@example.org"]);
        // Lost with an older key, one of them while it was being set up.
        let eve = account(&pool, "eve@example.org", None, None).await;
        let lost_before = seal(&[9; 32], eve, SECRET).unwrap();
        sqlx::query("UPDATE users SET totp_secret = $1, totp_pending_secret = $1 WHERE id = $2")
            .bind(&lost_before)
            .bind(eve)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(rotate(&pool, &OLD, &NEW).await.unwrap(), 2);
        assert_eq!(rotate(&pool, &OLD, &NEW).await.unwrap(), 0);
        for user in [ada, bob] {
            let [on, _] = stored(&pool, user).await;
            assert_eq!(open(&NEW, user, &on.unwrap()).unwrap(), SECRET);
        }
        assert_eq!(lost(&pool, &NEW).await.unwrap(), ["eve@example.org"]);
        let kept = Some(lost_before);
        assert_eq!(stored(&pool, eve).await, [kept.clone(), kept]);
    }
}
