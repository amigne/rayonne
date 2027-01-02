//! Audit log: who did what, when, and with what outcome. See `docs/audit.md`.
//!
//! [`record`] goes around every route. It writes one entry for each request that
//! [`action`] names, refused and failed ones included. Handlers add what only
//! they know, such as a title, with the functions below. Passwords, tokens and
//! the values of settings must never be given to them.

use std::future::Future;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use axum::extract::{MatchedPath, RawPathParams, Request, State};
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value};
use sqlx::{PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use crate::auth::{rights, AuthUser};
use crate::error::AppError;
use crate::ratelimit::TokenRate;
use crate::routes::AppState;

pub const DEFAULT_RETENTION_DAYS: u32 = 365;

/// The action behind a route, if it is recorded.
///
/// Not recorded: what users write for themselves (reading positions, notes,
/// ratings), and reading or downloading books.
fn action(method: &Method, path: &str) -> Option<&'static str> {
    Some(match (method.as_str(), path) {
        ("POST", "/auth/login") => "session.open",
        ("POST", "/auth/logout") => "session.close",
        ("POST", "/me/sessions/end") => "session.end_others",
        ("POST", "/me/password") => "account.password",
        ("POST", "/admin/users/:id/password-link") => "account.password_link",
        ("POST", "/auth/password") => "account.password_choose",
        ("POST", "/auth/register") => "account.create",
        ("POST", "/auth/accept-invitation") => "account.join",
        ("POST", "/auth/totp/verify") => "account.second_factor",
        ("POST", "/auth/totp/disable") => "account.second_factor_off",
        ("POST", "/auth/totp/recovery-codes") => "account.recovery_codes",
        ("PATCH", "/me") => "account.rename",
        ("GET", "/me/export") => "account.export",
        ("POST", "/admin/users") => "account.create",
        ("PATCH", "/admin/users/:id") => "account.change",
        ("DELETE", "/admin/users/:id") => "account.delete",
        ("POST", "/admin/invitations") => "account.invite",
        ("DELETE", "/admin/invitations/:id") => "account.invite_cancel",
        ("PUT", "/admin/settings/registration") => "settings.registration",
        ("PUT", "/admin/settings/ai") => "settings.ai",
        ("PUT", "/admin/settings/sources") => "settings.sources",
        ("POST", "/admin/settings/modules") => "settings.module_add",
        ("PATCH", "/admin/settings/modules/:id") => "settings.module_change",
        ("DELETE", "/admin/settings/modules/:id") => "settings.module_remove",
        ("PUT", "/admin/settings/absent") => "settings.absent",
        ("PUT", "/admin/settings/smtp") => "settings.smtp",
        ("PUT", "/admin/settings/mcp") => "settings.mcp",
        ("POST", "/tokens") => "token.create",
        ("PATCH", "/tokens/:id") => "token.change",
        ("DELETE", "/tokens/:id") => "token.revoke",
        ("POST", "/oauth/decision") => "assistant.connect",
        ("POST", "/libraries") => "library.create",
        ("POST", "/libraries/:id/import") => "library.import",
        ("POST", "/libraries/:id/import/resume") => "library.import_resume",
        ("POST", "/libraries/:id/import/stop") => "library.import_stop",
        ("POST", "/libraries/:id/export") => "library.export",
        ("POST", "/libraries/:id/cleaning") => "library.clean",
        ("POST", "/libraries/:id/cleaning/stop") => "library.clean_stop",
        ("POST", "/libraries/:id/members") => "member.set",
        ("DELETE", "/libraries/:id/members/:user_id") => "member.remove",
        ("POST", "/libraries/:id/names/merge") => "library.merge",
        ("POST", "/libraries/:id/batches") => "batch.start",
        ("POST", "/batches/:id/stop") => "batch.stop",
        ("POST", "/batches/:id/retry") => "batch.retry",
        ("DELETE", "/batches/:id") => "batch.discard",
        ("PUT", "/libraries/:id/scans") => "library.scans",
        ("POST", "/libraries/:id/scans") => "library.read_scans",
        ("POST", "/libraries/:id/scans/stop") => "library.read_scans_stop",
        ("PUT", "/libraries/:id/completion") => "library.completion",
        ("POST", "/libraries/:id/completion") => "library.complete",
        ("POST", "/libraries/:id/completion/stop") => "library.complete_stop",
        ("POST", "/libraries/:id/completion/undo") => "library.complete_undo",
        ("POST", "/libraries/:id/books/confirm") => "book.confirm",
        ("POST", "/books/:id/confirm") => "book.confirm",
        ("POST", "/books/:id/completion/undo") => "book.complete_undo",
        ("POST", "/libraries/:id/books") => "book.add",
        ("PATCH", "/books" | "/books/:id") => "book.edit",
        ("POST", "/libraries/:id/books/edit" | "/edits/:id/undo") => "book.edit",
        ("PUT", "/libraries/:id/books/type") => "book.type",
        ("PUT", "/books/:id/articles") => "book.edit",
        ("PUT", "/books/:id/cover") => "book.cover",
        ("POST", "/books/:id/cover/previous") => "book.cover",
        ("POST", "/books/:id/formats") => "book.format",
        ("POST", "/books/:id/move" | "/libraries/:id/books/move") => "book.move",
        ("DELETE", "/books/:id/formats/:format") => "book.format_remove",
        ("POST", "/books/trash" | "/books/:id/trash" | "/libraries/:id/books/trash") => {
            "book.trash"
        }
        ("POST", "/books/:id/restore" | "/libraries/:id/books/restore") => "book.restore",
        ("DELETE", "/books/:id") => "book.delete",
        // Only what programs receive with a link.
        ("GET", "/links/:ticket") => "book.download",
        ("POST", "/links/:ticket") => "book.add",
        _ => return None,
    })
}

#[derive(Clone, Default)]
struct Entry {
    skipped: bool,
    /// See [`attempt`].
    attempt: bool,
    /// Replaces the one of the route.
    action: Option<&'static str>,
    actor: Option<(Uuid, String)>,
    library: Option<Uuid>,
    /// Where a book went. Its library gets an entry too.
    moved_to: Option<Uuid>,
    /// What was done to each of several books, instead of this entry.
    each: Vec<(&'static str, Entry)>,
    /// Whether there were several, even if nothing changed for any of them.
    is_several: bool,
    target_kind: Option<&'static str>,
    target_id: Option<Uuid>,
    target: Option<String>,
    details: Map<String, Value>,
}

tokio::task_local! {
    static ENTRY: Arc<Mutex<Entry>>;
}

/// Changes the entry of the current request, if it has one.
fn with(change: impl FnOnce(&mut Entry)) {
    let _ = ENTRY.try_with(|entry| change(&mut entry.lock().unwrap()));
}

/// Does something to one book among several, which gets an entry of its own.
pub async fn each<T>(
    pool: &PgPool,
    book: Uuid,
    action: impl Future<Output = Result<T, AppError>>,
) -> Result<T, AppError> {
    let Ok(all) = ENTRY.try_with(|entry| entry.clone()) else {
        return action.await;
    };
    let mut entry = all.lock().unwrap().clone();
    entry.each.clear();
    let entry = Arc::new(Mutex::new(entry));
    let done = ENTRY.scope(entry.clone(), async {
        locate(pool, "books", book).await?;
        action.await
    });
    let done = done.await;
    let entry = std::mem::take(&mut *entry.lock().unwrap());
    let outcome = match &done {
        Ok(_) => "success",
        Err(e) if is_refused(e) => "refused",
        Err(_) => "failed",
    };
    let mut all = all.lock().unwrap();
    all.is_several = true;
    if !entry.skipped {
        all.each.push((outcome, entry));
    }
    drop(all);
    done
}

fn is_refused(e: &AppError) -> bool {
    matches!(
        e,
        AppError::Forbidden | AppError::MissingRight(_) | AppError::NoDownload
    )
}

/// Does something that has no route of its own, with its entry. As with [`record`], both are
/// completed even if nobody waits for them any more.
pub async fn act<T: Send + 'static>(
    pool: PgPool,
    action: &'static str,
    user: AuthUser,
    (place, id): (&'static str, Uuid),
    work: impl Future<Output = Result<T, AppError>> + Send + 'static,
) -> Result<T, AppError> {
    let entry = Arc::new(Mutex::new(Entry::default()));
    let (kept, entry_kept) = (pool.clone(), entry.clone());
    let work = async move {
        user.told();
        locate(&pool, place, id).await?;
        let done = work.await;
        let status = match &done {
            Ok(_) => StatusCode::OK,
            Err(e) if is_refused(e) => StatusCode::FORBIDDEN,
            Err(_) => StatusCode::BAD_REQUEST,
        };
        save(&pool, action, status).await;
        done
    };
    match tokio::spawn(ENTRY.scope(entry, work)).await {
        Ok(done) => done,
        Err(e) => {
            let status = StatusCode::INTERNAL_SERVER_ERROR;
            ENTRY
                .scope(entry_kept, async { save(&kept, action, status).await })
                .await;
            Err(AppError::Internal(format!("{action} was interrupted: {e}")))
        }
    }
}

/// Nothing happened that is worth an entry.
pub fn skip() {
    with(|e| e.skipped = true);
}

/// Someone who is not signed in tried an account. Other requests from nobody have no entry,
/// since anyone could otherwise fill the log. Only call it within a limit.
pub fn attempt() {
    with(|e| e.attempt = true);
}

/// The request turned out to be another action than its route tells.
pub fn action_is(action: &'static str) {
    with(|e| e.action = Some(action));
}

pub fn actor(id: Uuid, email: &str) {
    with(|e| e.actor = Some((id, email.to_string())));
}

pub fn library(id: Uuid) {
    with(|e| e.library = Some(id));
}

/// The book went to this library. Neither entry names the other library, which those who
/// read them may not see.
pub fn moved_to(id: Uuid) {
    with(|e| e.moved_to = Some(id));
}

/// What the action is about, by the name people know it.
pub fn target(kind: &'static str, id: Option<Uuid>, name: &str) {
    with(|e| {
        e.target_kind = Some(kind);
        e.target_id = id;
        // Names come from users and files.
        e.target = Some(name.chars().filter(|c| *c != '\0').take(300).collect());
    });
}

pub fn detail(key: &str, value: impl Into<Value>) {
    let mut value = value.into();
    clean(&mut value);
    with(|e| {
        e.details.insert(key.to_string(), value);
    });
}

/// Takes out the only character that PostgreSQL refuses, for the entry to be there anyway.
fn clean(value: &mut Value) {
    match value {
        Value::String(text) => text.retain(|c| c != '\0'),
        Value::Array(values) => values.iter_mut().for_each(clean),
        Value::Object(values) => values.values_mut().for_each(clean),
        _ => {}
    }
}

pub fn no_detail(key: &str) {
    with(|e| {
        e.details.remove(key);
    });
}

/// The names of the fields that a request changes, without their values.
pub fn fields(present: &[(&str, bool)]) {
    let names: Vec<&str> = present
        .iter()
        .filter(|(_, p)| *p)
        .map(|(n, _)| *n)
        .collect();
    detail("fields", names);
}

/// Middleware of the whole API.
pub async fn record(
    State(state): State<AppState>,
    path: MatchedPath,
    params: RawPathParams,
    request: Request,
    next: Next,
) -> Response {
    let path = path.as_str();
    let path = rights::below_api(path);
    let Some(action) = action(request.method(), path) else {
        return next.run(request).await;
    };
    let id = params
        .iter()
        .find(|(name, _)| *name == "id")
        .and_then(|(_, id)| id.parse().ok());
    let place = path.split('/').nth(1).unwrap_or_default().to_string();

    // A task of its own: if the client goes away, the action and its entry are
    // still completed together.
    let entry = Arc::new(Mutex::new(Entry::default()));
    let (pool, entry_kept) = (state.pool.clone(), entry.clone());
    let work = async move {
        if let Some(id) = id {
            if let Err(e) = locate(&state.pool, &place, id).await {
                return AppError::from(e).into_response();
            }
        }
        let response = next.run(request).await;
        save(&state.pool, action, response.status()).await;
        response
    };
    match tokio::spawn(ENTRY.scope(entry, work)).await {
        Ok(response) => response,
        Err(e) => {
            tracing::error!(action, error = %e, "a request was interrupted");
            let status = StatusCode::INTERNAL_SERVER_ERROR;
            ENTRY
                .scope(entry_kept, async { save(&pool, action, status).await })
                .await;
            status.into_response()
        }
    }
}

/// What the action is about, by its identifier.
pub async fn about_book(pool: &PgPool, id: Uuid) -> Result<(), sqlx::Error> {
    locate(pool, "books", id).await
}

/// Names the library and the book before the action, which may delete them.
async fn locate(pool: &PgPool, place: &str, id: Uuid) -> Result<(), sqlx::Error> {
    match place {
        "books" => {
            let book: Option<(Uuid, String)> =
                sqlx::query_as("SELECT library_id, title FROM books WHERE id = $1")
                    .bind(id)
                    .fetch_optional(pool)
                    .await?;
            if let Some((library_id, title)) = book {
                library(library_id);
                target("book", Some(id), &title);
            }
        }
        "libraries" => {
            let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM libraries WHERE id = $1")
                .bind(id)
                .fetch_optional(pool)
                .await?;
            exists.into_iter().for_each(library);
        }
        _ => {}
    }
    Ok(())
}

/// Entries of one person about what was refused or failed.
const MAX_UNDONE: u32 = 600;
/// Of each of their details.
const MAX_UNDONE_BYTES: usize = 4096;
static UNDONE: LazyLock<TokenRate> =
    LazyLock::new(|| TokenRate::of(MAX_UNDONE.into(), Duration::from_secs(3600)));

async fn save(pool: &PgPool, action: &str, status: StatusCode) {
    let entry = ENTRY.with(|entry| std::mem::take(&mut *entry.lock().unwrap()));
    let action = entry.action.unwrap_or(action);
    let outcome = match status {
        s if s.is_success() => "success",
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => {
            "refused"
        }
        _ => "failed",
    };
    let known = entry.actor.is_some() || entry.attempt;
    if entry.skipped || !known {
        return;
    }
    let mut entries = vec![entry];
    if let Some(library) = entries[0].moved_to {
        entries[0].details.insert("move".to_string(), "out".into());
        let mut there = entries[0].clone();
        there.library = Some(library);
        there.details.insert("move".to_string(), "in".into());
        entries.push(there);
    }
    // None if nothing changed for any of them.
    let several = std::mem::take(&mut entries[0].each);
    let entries: Vec<_> = match entries[0].is_several {
        false => entries.into_iter().map(|entry| (outcome, entry)).collect(),
        true => several,
    };
    for (outcome, mut entry) in entries {
        // Nobody can fill the log, or hide something in it, with what does not work.
        let actor = entry.actor.as_ref().filter(|_| outcome != "success");
        if let Some((id, _)) = actor {
            if UNDONE.spend(&id.to_string()).is_err() {
                tracing::warn!(action, outcome, actor = %id, "too many audit entries");
                continue;
            }
            // What was sent has not been checked.
            let fits = |value: &Value| value.to_string().len() <= MAX_UNDONE_BYTES;
            entry.details.retain(|_, value| fits(value));
        }
        if let Err(e) = insert(pool, action, outcome, entry).await {
            // The action is done: failing the request would not undo it.
            tracing::error!(action, outcome, error = %e, "audit entry not written");
        }
    }
}

async fn insert(
    db: impl PgExecutor<'_>,
    action: &str,
    outcome: &str,
    entry: Entry,
) -> Result<(), sqlx::Error> {
    let (actor_id, actor) = entry.actor.unzip();
    sqlx::query(
        "INSERT INTO audit_log \
         (actor_id, actor, action, outcome, library_id, target_kind, target_id, target, details) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(actor_id)
    .bind(actor)
    .bind(action)
    .bind(outcome)
    .bind(entry.library)
    .bind(entry.target_kind)
    .bind(entry.target_id)
    .bind(entry.target)
    .bind(sqlx::types::Json(entry.details))
    .execute(db)
    .await?;
    Ok(())
}

/// Records a link to choose a password, made by a command.
pub async fn password_link(pool: &PgPool, email: &str) -> Result<(), sqlx::Error> {
    let mut details = Map::new();
    details.insert("source".to_string(), "command".into());
    let id = sqlx::query_scalar("SELECT id FROM users WHERE email = $1::citext")
        .bind(email)
        .fetch_optional(pool)
        .await?;
    let entry = Entry {
        target_kind: Some("user"),
        target_id: id,
        target: Some(email.to_string()),
        details,
        ..Entry::default()
    };
    insert(pool, "account.password_link", "success", entry).await
}

/// Records the account made from the configuration when the server starts.
pub async fn first_admin(pool: &PgPool, id: Uuid, email: &str) -> Result<(), sqlx::Error> {
    let mut details = Map::new();
    details.insert("global_admin".to_string(), true.into());
    details.insert("source".to_string(), "configuration".into());
    let entry = Entry {
        target_kind: Some("user"),
        target_id: Some(id),
        target: Some(email.to_string()),
        details,
        ..Entry::default()
    };
    insert(pool, "account.create", "success", entry).await
}

/// Records what the server did by itself to a book.
pub async fn automatic(
    pool: &PgPool,
    action: &str,
    library: Uuid,
    (book, title): (Uuid, &str),
    details: Value,
) -> Result<(), sqlx::Error> {
    let entry = Entry {
        library: Some(library),
        target_kind: Some("book"),
        target_id: Some(book),
        target: Some(title.chars().take(300).collect()),
        details: details.as_object().cloned().unwrap_or_default(),
        ..Entry::default()
    };
    insert(pool, action, "success", entry).await
}

/// Records the end of what someone started, which goes on without them.
pub async fn ended(
    db: &mut PgConnection,
    action: &str,
    outcome: &str,
    library: Option<Uuid>,
    user: Option<Uuid>,
    details: Value,
) -> Result<(), sqlx::Error> {
    let email: Option<String> = sqlx::query_scalar("SELECT email::text FROM users WHERE id = $1")
        .bind(user)
        .fetch_optional(&mut *db)
        .await?;
    let entry = Entry {
        actor: user.zip(email),
        library,
        details: details.as_object().cloned().unwrap_or_default(),
        ..Entry::default()
    };
    insert(db, action, outcome, entry).await
}

/// Removes old entries, for as long as the server runs.
pub async fn keep_retention(pool: PgPool, days: u32) {
    loop {
        match remove_old(&pool, days).await {
            Ok(0) => {}
            Ok(removed) => tracing::info!(removed, days, "old audit entries removed"),
            Err(e) => tracing::warn!(error = %e, "removing old audit entries"),
        }
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}

async fn remove_old(pool: &PgPool, days: u32) -> Result<u64, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('rayonne.audit_retention', 'on', true)")
        .execute(&mut *tx)
        .await?;
    let removed = sqlx::query("DELETE FROM audit_log WHERE at < now() - make_interval(days => $1)")
        .bind(i32::try_from(days).unwrap_or(i32::MAX))
        .execute(&mut *tx)
        .await?
        .rows_affected();
    tx.commit().await?;
    Ok(removed)
}

/// How long entries are kept. Set where the server runs rather than in the
/// interface: an administrator must not be able to erase their own traces.
pub fn retention_days() -> anyhow::Result<u32> {
    match std::env::var("RAYONNE_AUDIT_RETENTION_DAYS") {
        Ok(text) if !text.trim().is_empty() => match text.trim().parse() {
            Ok(days) if days > 0 => Ok(days),
            _ => anyhow::bail!("RAYONNE_AUDIT_RETENTION_DAYS: a number of days expected"),
        },
        _ => Ok(DEFAULT_RETENTION_DAYS),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::test_support::{TestApp, Token};

    /// Changes that have no entry, on purpose.
    const NOT_RECORDED: &[(&str, &str)] = &[
        // Changes nothing.
        ("POST", "/oauth/request"),
        // Each hour. The end of a connection writes its own entry.
        ("POST", "/oauth/token"),
        // Each tool that changes something writes its own entry.
        ("POST", "/mcp"),
        // Personal data. Admins must not learn what people read or write.
        ("PUT", "/books/:id/position"),
        ("PUT", "/books/:id/status"),
        ("PUT", "/books/:id/reader-settings"),
        ("POST", "/books/:id/annotations"),
        ("PUT", "/annotations/:id"),
        ("DELETE", "/annotations/:id"),
        ("PUT", "/books/:id/appreciation"),
        ("DELETE", "/books/:id/appreciation"),
        ("PUT", "/books/:id/dismissal"),
        ("DELETE", "/books/:id/dismissal"),
        ("PUT", "/recommendations/absent/:source/:id/dismissal"),
        ("DELETE", "/recommendations/absent/:source/:id/dismissal"),
        ("POST", "/catalogues"),
        ("PUT", "/catalogues/:id"),
        ("DELETE", "/catalogues/:id"),
        ("PUT", "/me/display"),
        ("PUT", "/me/hidden"),
        ("POST", "/me/hidden/show"),
        ("POST", "/me/hidden/hide"),
        ("POST", "/me/hidden/open"),
        ("PUT", "/libraries/:id/hidden"),
        ("DELETE", "/libraries/:id/hidden"),
        ("POST", "/views"),
        ("DELETE", "/views/:id"),
        // Only prepares a file to download.
        ("POST", "/books/:id/formats/:format/text"),
        // Only asks the module what it is.
        ("POST", "/admin/settings/modules/test"),
        // Only shows an image. It is recorded once it replaces the cover.
        ("POST", "/books/:id/covers/address"),
        // Only prepares a second factor.
        ("POST", "/auth/totp/setup"),
        // Computes the same data again.
        ("POST", "/libraries/:id/index"),
        ("POST", "/recommendations/absent"),
        // Only prepares an import.
        ("POST", "/libraries/:id/import/nextcloud"),
        ("DELETE", "/libraries/:id/import/nextcloud/:ticket"),
        // Changes nothing. What is accepted is recorded as an edit.
        ("POST", "/books/:id/proposals"),
        ("DELETE", "/books/:id/proposals"),
        ("POST", "/libraries/:id/batches/estimate"),
        // Only tells what the books have.
        ("POST", "/libraries/:id/books/shared"),
        // Only tells which ones the filters keep.
        ("POST", "/libraries/:id/books/ids"),
        // Only hides a suggestion.
        ("POST", "/libraries/:id/names/distinct"),
    ];

    #[sqlx::test]
    async fn what_does_not_work_does_not_fill_the_log(pool: PgPool) {
        let (one, other) = (Uuid::new_v4(), Uuid::new_v4());
        for id in [one, other] {
            sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, 'x')")
                .bind(id)
                .bind(format!("{id}@example.org"))
                .execute(&pool)
                .await
                .unwrap();
        }
        let pool = &pool;
        let done = |id: Uuid, status| {
            let entry = Entry {
                actor: Some((id, "someone".to_string())),
                ..Entry::default()
            };
            ENTRY.scope(Arc::new(Mutex::new(entry)), async move {
                save(pool, "account.create", status).await
            })
        };
        // What is too long is left out.
        let mut long = Entry {
            actor: Some((other, "someone".to_string())),
            ..Entry::default()
        };
        long.details
            .insert("fields".to_string(), "a".repeat(5000).into());
        long.details.insert("books".to_string(), 1.into());
        let work = async { save(pool, "book.edit", StatusCode::FORBIDDEN).await };
        ENTRY.scope(Arc::new(Mutex::new(long)), work).await;
        let kept: Value = sqlx::query_scalar("SELECT details FROM audit_log")
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(kept, json!({ "books": 1 }));
        for _ in 0..MAX_UNDONE + 5 {
            done(one, StatusCode::FORBIDDEN).await;
        }
        done(one, StatusCode::OK).await;
        // Several books, of which some are not there.
        let of_one = || Entry {
            actor: Some((one, "someone".to_string())),
            ..Entry::default()
        };
        let several = Entry {
            each: vec![("failed", of_one()), ("success", of_one())],
            is_several: true,
            ..of_one()
        };
        let several = Arc::new(Mutex::new(several));
        let work = async { save(pool, "book.edit", StatusCode::OK).await };
        ENTRY.scope(several, work).await;
        done(other, StatusCode::FORBIDDEN).await;
        let count =
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM audit_log WHERE actor_id = $1");
        let of = |id: Uuid| count.bind(id).fetch_one(pool);
        assert_eq!(of(one).await.unwrap(), i64::from(MAX_UNDONE) + 2);
        let count =
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM audit_log WHERE actor_id = $1");
        assert_eq!(count.bind(other).fetch_one(pool).await.unwrap(), 2);
    }

    #[test]
    fn every_change_is_recorded_or_left_out_on_purpose() {
        let internal = crate::routes::openapi::spec();
        let contract = crate::routes::v1::spec::spec();
        let mut changes = 0;
        let paths = [&internal, &contract].map(|spec| spec["paths"].as_object().unwrap());
        for (path, operations) in paths.into_iter().flatten() {
            let path = path.replace('{', ":").replace('}', "");
            for method in operations.as_object().unwrap().keys() {
                let method = method.to_uppercase();
                if method == "GET" {
                    continue;
                }
                changes += 1;
                let recorded = action(&method.parse().unwrap(), &path).is_some();
                let left_out = NOT_RECORDED.contains(&(&method, &path));
                assert!(recorded != left_out, "{method} {path}");
            }
        }
        assert!(changes > 30, "{changes}");
    }

    type Line = (Option<String>, String, String, Option<String>, Value);

    /// Entries after `skip` ones, as (actor, action, outcome, target, details).
    async fn entries(app: &TestApp, skip: i64) -> Vec<Line> {
        sqlx::query_as::<_, (_, _, _, _, sqlx::types::Json<Value>)>(
            "SELECT actor, action, outcome, target, details FROM audit_log \
             ORDER BY id OFFSET $1",
        )
        .bind(skip)
        .fetch_all(&app.pool)
        .await
        .unwrap()
        .into_iter()
        .map(|(actor, action, outcome, target, details)| {
            (actor, action, outcome, target, details.0)
        })
        .collect()
    }

    async fn email(app: &TestApp, who: &Token) -> (String, String) {
        let me = app.get_json(who, "/me").await;
        let text = |v: &Value| v.as_str().unwrap().to_string();
        (text(&me["id"]), text(&me["email"]))
    }

    #[sqlx::test]
    async fn sign_ins_are_recorded_without_what_was_typed(pool: PgPool) {
        let app = TestApp::new(pool.clone());
        let hash = crate::auth::hash_password("right password").unwrap();
        sqlx::query("INSERT INTO users (email, password_hash) VALUES ('ada@example.org', $1)")
            .bind(hash)
            .execute(&pool)
            .await
            .unwrap();
        let nobody = Token(String::new());
        let login = |email: &str, password: &str| json!({ "email": email, "password": password });
        for body in [
            login("my-secret-password", "x"),
            login("ada@example.org", "wrong password"),
            login("ada@example.org", "right password"),
        ] {
            app.post(&nobody, "/auth/login", body).await;
        }
        let ada = || Some("ada@example.org".to_string());
        let line = |actor, outcome: &str, target, details| {
            let (action, outcome) = ("session.open".to_string(), outcome.to_string());
            (actor, action, outcome, target, details)
        };
        assert_eq!(
            entries(&app, 0).await,
            [
                line(
                    None,
                    "refused",
                    None,
                    json!({ "reason": "unknown_account" })
                ),
                line(None, "refused", ada(), json!({ "reason": "password" })),
                line(ada(), "success", ada(), json!({})),
            ]
        );
        // With a second factor, the password alone does not open a session.
        sqlx::query("UPDATE users SET totp_secret = $1")
            .bind("JBSWY3DPEHPK3PXP".repeat(2))
            .execute(&pool)
            .await
            .unwrap();
        app.post(
            &nobody,
            "/auth/login",
            login("ada@example.org", "right password"),
        )
        .await;
        let last = entries(&app, 3).await;
        assert_eq!(last.len(), 1);
        assert_eq!((&*last[0].1, &last[0].0), ("session.password", &None));
        assert_eq!(last[0].4, json!({}));

        // Once blocked, more attempts do not fill the log.
        for _ in 0..30 {
            app.post(&nobody, "/auth/login", login("ada@example.org", "no"))
                .await;
        }
        assert!(entries(&app, 0).await.len() < 20);
        let before = entries(&app, 0).await.len();
        // Neither do requests from people who are not signed in.
        app.post(&nobody, "/libraries", json!({ "name": "x" }))
            .await;
        assert_eq!(entries(&app, 0).await.len(), before);
    }

    #[sqlx::test]
    async fn changes_are_recorded_with_their_outcome(pool: PgPool) {
        let app = TestApp::new(pool.clone());
        let library = app.library().await;
        let book = app.book(library, "EPUB", b"x").await;
        sqlx::query("UPDATE books SET title = 'Old title'")
            .execute(&pool)
            .await
            .unwrap();
        let admin = app.member(library, "admin", false).await;
        let reader = app.member(library, "read", false).await;
        let global = app.user().await;
        let (reader_id, reader_email) = email(&app, &reader).await;
        let (global_id, _) = email(&app, &global).await;
        sqlx::query("UPDATE users SET is_global_admin = true WHERE id = $1::uuid")
            .bind(global_id)
            .execute(&pool)
            .await
            .unwrap();

        let path = format!("/books/{book}");
        let edit = json!({ "title": "New title", "tags": ["a"] });
        app.patch(&reader, &path, edit.clone()).await;
        app.patch(&admin, &path, edit).await;
        app.post(&admin, &format!("{path}/trash"), json!({})).await;
        app.delete(&admin, &path).await;
        let members = format!("/libraries/{library}/members");
        let member = json!({ "user_id": reader_id, "role": "read_write" });
        app.post(&admin, &members, member).await;
        app.delete(&admin, &format!("{members}/{reader_id}")).await;
        let secret = json!({ "smtp_host": "mail.example.org", "smtp_password": "hunter2" });
        app.put_json(&global, "/admin/settings/smtp", secret).await;
        let token = json!({ "name": "Phone", "rights": ["catalogue"] });
        app.post(&global, "/tokens", token).await;
        let report = json!({ "path": "/nowhere" });
        app.post(&admin, &format!("/libraries/{library}/import"), report)
            .await;
        let import = json!({ "path": "/nowhere", "commit": true });
        app.post(&admin, &format!("/libraries/{library}/import"), import)
            .await;

        let all = entries(&app, 0).await;
        let seen: Vec<(&str, &str, Option<&str>)> = all
            .iter()
            .map(|(_, action, outcome, target, _)| (&**action, &**outcome, target.as_deref()))
            .collect();
        assert_eq!(
            seen,
            [
                ("book.edit", "refused", Some("Old title")),
                ("book.edit", "success", Some("Old title")),
                ("book.trash", "success", Some("New title")),
                ("book.delete", "success", Some("New title")),
                ("member.set", "success", Some(reader_email.as_str())),
                ("member.remove", "success", Some(reader_email.as_str())),
                ("settings.smtp", "success", None),
                ("token.create", "success", Some("Phone")),
                ("library.import", "failed", None),
            ]
        );
        assert_eq!(all[0].0.as_ref(), Some(&reader_email));
        assert_eq!(all[1].4, json!({ "fields": ["title", "tags"] }));
        assert_eq!(all[4].4["role"], "read_write");
        assert_eq!(
            all[6].4,
            json!({ "fields": ["smtp_host", "smtp_password"] })
        );
        let text = format!("{all:?}");
        for secret in ["hunter2", "mail.example.org", "rayonne_", "/nowhere"] {
            assert!(!text.contains(secret), "{secret}");
        }

        // Each admin sees what is theirs.
        let of_library = format!("/libraries/{library}/audit");
        let seen = app.get_json(&admin, &of_library).await;
        assert_eq!(seen["entries"].as_array().unwrap().len(), 7);
        assert_eq!(seen["entries"][0]["action"], "library.import");
        assert!(!seen.to_string().contains("smtp"), "{seen}");
        assert_eq!(app.get(&reader, &of_library).await.0, StatusCode::FORBIDDEN);
        let status = app.get(&admin, "/admin/audit").await.0;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let other = app.member(app.library().await, "admin", false).await;
        assert_eq!(app.get(&other, &of_library).await.0, StatusCode::FORBIDDEN);

        let count = |list: Value| list["entries"].as_array().unwrap().len();
        for (query, expected) in [
            ("", 9),
            ("action=book", 4),
            ("action=boo", 0),
            ("action=book.edit&outcome=refused", 1),
            ("q=NEW+title", 2),
        ] {
            let list = app
                .get_json(&global, &format!("/admin/audit?{query}"))
                .await;
            assert_eq!(count(list), expected, "{query}");
        }
    }

    #[sqlx::test]
    async fn entries_only_leave_after_the_retention_period(pool: PgPool) {
        sqlx::query(
            "INSERT INTO audit_log (at, action, outcome) \
             SELECT now() - make_interval(days => d), 'day ' || d, 'success' \
             FROM unnest(ARRAY[5, 29, 31, 400]) d",
        )
        .execute(&pool)
        .await
        .unwrap();
        for change in [
            "UPDATE audit_log SET actor = 'x'",
            "DELETE FROM audit_log",
            "TRUNCATE audit_log",
        ] {
            assert!(
                sqlx::query(change).execute(&pool).await.is_err(),
                "{change}"
            );
        }
        assert_eq!(remove_old(&pool, 30).await.unwrap(), 2);
        let left: Vec<String> = sqlx::query_scalar("SELECT action FROM audit_log ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(left, ["day 5", "day 29"]);
        assert!(sqlx::query("DELETE FROM audit_log")
            .execute(&pool)
            .await
            .is_err());
    }

    #[sqlx::test]
    async fn strangers_cannot_fill_the_log(pool: PgPool) {
        let app = TestApp::new(pool);
        let nobody = Token(String::new());
        for i in 0..3 {
            let status = app
                .post(&Token(format!("made-up-{i}")), "/auth/logout", json!({}))
                .await;
            assert_eq!(status, StatusCode::OK);
        }
        app.post(&nobody, "/auth/logout", json!({})).await;
        let login = |email: String| json!({ "email": email, "password": "x" });
        let long = login(format!("{}@example.org", "a".repeat(300)));
        let refused = app.post(&nobody, "/auth/login", long).await;
        assert_eq!(refused, StatusCode::UNAUTHORIZED);
        // What does not reach the account.
        for (path, body) in [
            ("/auth/login", json!({})),
            ("/auth/login", login("a\0@example.org".to_string())),
            ("/me/sessions/end", json!({ "password": "x" })),
            ("/me/password", json!({})),
        ] {
            assert!(!app.post(&nobody, path, body).await.is_success(), "{path}");
        }
        assert_eq!(entries(&app, 0).await.len(), 0);

        let most = crate::routes::UNKNOWN_EACH_HOUR as usize;
        for i in 0..most + 10 {
            app.post(&nobody, "/auth/login", login(format!("a{i}@example.org")))
                .await;
        }
        assert!((most..=most + 5).contains(&entries(&app, 0).await.len()));
    }
}
