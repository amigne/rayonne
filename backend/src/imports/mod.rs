//! Imports of Calibre libraries, in the background and one book at a time.
//!
//! An import is a row of the table `imports`: what it has done, and how to go on. The
//! page that started it can be closed, and the server stopped. [`job`] does the work,
//! from any [`place`].

pub mod job;
pub mod place;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::types::Json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::AppError;
use crate::storage::EncryptedStore;
use crate::webdav::WebDavSource;

/// How to connect to the source. Encrypted in the database, and deleted when the import
/// ends.
#[derive(Serialize, Deserialize)]
pub struct Access {
    pub username: String,
    pub password: String,
    /// Address of the Nextcloud that has to delete this app password.
    pub nextcloud: Option<String>,
}

fn purpose(import: Uuid) -> String {
    format!("rayonne import {import}")
}

impl Access {
    fn seal(&self, store: &EncryptedStore, import: Uuid) -> Result<Vec<u8>, AppError> {
        let text = serde_json::to_vec(self).map_err(anyhow::Error::from)?;
        Ok(store.seal_secret(&purpose(import), &text)?)
    }

    fn open(store: &EncryptedStore, import: Uuid, sealed: &[u8]) -> anyhow::Result<Self> {
        let text = store.open_secret(&purpose(import), sealed)?;
        Ok(serde_json::from_slice(&text)?)
    }
}

/// Encrypts the access of the imports with another master key. Those that neither key opens
/// were lost before, and stay as they are.
pub async fn change_master(
    pool: &PgPool,
    old: &crate::sealed::Key,
    new: &crate::sealed::Key,
) -> anyhow::Result<usize> {
    use crate::sealed::{open_value, seal_value};
    let all: Vec<(Uuid, Vec<u8>)> =
        sqlx::query_as("SELECT id, access FROM imports WHERE access IS NOT NULL")
            .fetch_all(pool)
            .await?;
    let mut changed = 0;
    for (id, sealed) in all {
        let purpose = purpose(id);
        if open_value(new, purpose.as_bytes(), &sealed).is_ok() {
            continue;
        }
        let Ok(secret) = open_value(old, purpose.as_bytes(), &sealed) else {
            continue;
        };
        sqlx::query("UPDATE imports SET access = $2 WHERE id = $1")
            .bind(id)
            .bind(seal_value(new, purpose.as_bytes(), &secret)?)
            .execute(pool)
            .await?;
        changed += 1;
    }
    Ok(changed)
}

/// Where to import from, with the access if it needs one.
pub struct Origin {
    pub source: &'static str,
    pub address: Option<String>,
    pub folder: String,
    pub access: Option<Access>,
}

impl Origin {
    pub fn folder(folder: &str) -> Self {
        Self {
            source: "server",
            address: None,
            folder: folder.to_string(),
            access: None,
        }
    }

    /// `nextcloud` is the address of the Nextcloud, if it is one.
    pub fn web_dav(source: WebDavSource, nextcloud: Option<String>) -> Self {
        let mut address = source.url;
        if let Ok(mut url) = reqwest::Url::parse(&address) {
            // People can write their password there. It is not what connects.
            if url.set_password(None).is_ok() && url.set_username("").is_ok() {
                address = url.into();
            }
        }
        Self {
            source: match nextcloud {
                Some(_) => "nextcloud",
                None => "webdav",
            },
            address: Some(address),
            folder: source.remote_path,
            access: Some(Access {
                username: source.username,
                password: source.password,
                nextcloud,
            }),
        }
    }
}

fn running() -> AppError {
    AppError::rejected(
        "import_running",
        "you or this library have an import in progress",
    )
}

/// Starts an import. With `again`, it only gets the files that this other one could not
/// have.
pub async fn start(
    pool: &PgPool,
    store: &EncryptedStore,
    library: Uuid,
    user: Uuid,
    origin: Origin,
    again: Option<Uuid>,
) -> Result<Uuid, AppError> {
    let id = Uuid::new_v4();
    let access = match &origin.access {
        Some(access) => Some(access.seal(store, id)?),
        None => None,
    };
    let mut tx = pool.begin().await?;
    let added = sqlx::query(
        "INSERT INTO imports (id, library_id, user_id, source, address, folder, access, \
         only_problems) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(library)
    .bind(user)
    .bind(origin.source)
    .bind(&origin.address)
    .bind(&origin.folder)
    .bind(access)
    .bind(again.is_some())
    .execute(&mut *tx)
    .await;
    match added {
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => return Err(running()),
        added => added?,
    };
    if let Some(other) = again {
        sqlx::query(
            "UPDATE import_problems SET import_id = $1, final = false WHERE import_id = $2",
        )
        .bind(id)
        .bind(other)
        .execute(&mut *tx)
        .await?;
    }
    // Only the last one is shown. Others can still have an app password to delete.
    sqlx::query(
        "DELETE FROM imports WHERE library_id = $1 AND id <> $2 AND access IS NULL \
         AND state NOT IN ('running', 'needs_access')",
    )
    .bind(library)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// The last import of a library.
#[derive(sqlx::FromRow)]
pub struct Last {
    pub id: Uuid,
    pub user_id: Option<Uuid>,
    pub source: String,
    pub address: Option<String>,
    pub folder: String,
    pub state: String,
    /// Files that it could not have.
    pub problems: i64,
}

pub async fn last(pool: &PgPool, library: Uuid) -> sqlx::Result<Option<Last>> {
    sqlx::query_as(
        "SELECT id, user_id, source, address, folder, state, \
         (SELECT count(*) FROM import_problems p WHERE p.import_id = i.id) AS problems \
         FROM imports i WHERE library_id = $1 ORDER BY started_at DESC LIMIT 1",
    )
    .bind(library)
    .fetch_optional(pool)
    .await
}

/// Gives a new access to an import whose source refuses the first one.
pub async fn give_access(
    pool: &PgPool,
    store: &EncryptedStore,
    import: Uuid,
    access: &Access,
) -> Result<bool, AppError> {
    let changed = sqlx::query(
        "UPDATE imports SET access = $2, state = 'running', resume_at = now(), problem = NULL, \
         failures = 0, refusals = 0 WHERE id = $1 AND state = 'needs_access'",
    )
    .bind(import)
    .bind(access.seal(store, import)?)
    .execute(pool)
    .await?;
    Ok(changed.rows_affected() > 0)
}

/// Tries again at once.
pub async fn hurry(pool: &PgPool, import: Uuid) -> sqlx::Result<()> {
    // A source that asked to wait is not hurried.
    sqlx::query(
        "UPDATE imports SET resume_at = now() WHERE id = $1 AND state = 'running' \
         AND problem IS DISTINCT FROM 'source_limit'",
    )
    .bind(import)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn stop(pool: &PgPool, library: Uuid) -> sqlx::Result<bool> {
    let stopped = sqlx::query(
        "UPDATE imports SET stop = true, state = 'running', resume_at = now() \
         WHERE library_id = $1 AND state IN ('running', 'needs_access')",
    )
    .bind(library)
    .execute(pool)
    .await?;
    Ok(stopped.rows_affected() > 0)
}

/// Imports that this person can see: the last one of this library, or those in progress
/// in all of theirs.
pub async fn views(
    pool: &PgPool,
    user: &AuthUser,
    library: Option<Uuid>,
) -> sqlx::Result<Vec<Value>> {
    let time = |column: &str| {
        format!("to_char(i.{column} AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')")
    };
    // What is left takes as long as what was done, once this says something.
    let sql = format!(
        "SELECT jsonb_build_object( \
           'id', i.id, 'library_id', i.library_id, 'library', l.name, \
           'mine', i.user_id IS NOT DISTINCT FROM $1, 'by', u.email, \
           'source', i.source, 'address', i.address, 'folder', i.folder, \
           'state', i.state, 'stopping', i.stop, 'only_problems', i.only_problems, \
           'problem', i.problem, \
           'resume_at', CASE WHEN i.state = 'running' AND i.problem <> 'import_turn' THEN {resume} END, \
           'title', i.title, \
           'books', jsonb_build_object('done', i.books_done, 'total', i.books_total), \
           'bytes', jsonb_build_object('done', d.bytes, 'total', i.bytes_total), \
           'left_seconds', CASE WHEN i.state = 'running' AND i.seconds >= 60 AND d.bytes > 0 \
              AND (d.bytes * 20 >= i.bytes_total OR i.seconds >= 600) \
              THEN round((i.bytes_total - d.bytes) * i.seconds / d.bytes) END, \
           'outcome', i.outcome, \
           'problems', (SELECT count(*) FROM import_problems p WHERE p.import_id = i.id), \
           'files', CASE WHEN i.finished_at IS NULL THEN '[]' ELSE ( \
              SELECT COALESCE(jsonb_agg(f), '[]') FROM ( \
                SELECT p.title, p.format, p.book_id, p.reason FROM import_problems p \
                WHERE p.import_id = i.id ORDER BY p.title, p.format LIMIT 500) f) END, \
           'access', CASE WHEN i.access_left THEN 'left' \
              WHEN i.finished_at IS NOT NULL AND i.access IS NOT NULL THEN 'leaving' END, \
           'started_at', {started}, 'finished_at', {finished}) \
         FROM imports i JOIN libraries l ON l.id = i.library_id \
         JOIN library_members m ON m.library_id = l.id AND m.user_id = $1 AND m.role = 'admin' \
         LEFT JOIN users u ON u.id = i.user_id \
         CROSS JOIN LATERAL (SELECT least(i.bytes_total, i.bytes_done + i.bytes_current) \
           AS bytes) d \
         WHERE ($3::uuid[] IS NULL OR l.id = ANY($3)) AND CASE WHEN $2::uuid IS NULL THEN i.state IN ('running', 'needs_access') \
           ELSE i.id = (SELECT id FROM imports WHERE library_id = $2 \
             ORDER BY started_at DESC LIMIT 1) END \
         ORDER BY i.started_at",
        resume = time("resume_at"),
        started = time("started_at"),
        finished = time("finished_at"),
    );
    let rows: Vec<Json<Value>> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(user.id)
        .bind(library)
        .bind(user.only_libraries())
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(|Json(view)| view).collect())
}
