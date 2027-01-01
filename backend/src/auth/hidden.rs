//! Libraries that someone hides from their own screen, until they give their password again.
//!
//! A session does not reach them, like those of others: [`AuthUser::only_libraries`] leaves them
//! out, and so does all that uses it. Programs cannot give a password: they never reach them.

use uuid::Uuid;

use super::AuthUser;

/// A page says every half minute what it has open. Browsers slow down those that are not on
/// screen, down to once a minute.
const SILENCE: &str = "150 seconds";

/// Whether the session `s` shows the library of the member `m`, which is hidden.
fn is_shown() -> String {
    format!(
        "(COALESCE(s.shown_until > now(), false) OR s.shown_until IS NOT NULL AND EXISTS ( \
           SELECT FROM session_pages p WHERE p.token_hash = s.token_hash \
           AND p.library_id = m.library_id AND p.seen_at > now() - interval '{SILENCE}'))"
    )
}

/// Columns of a query with a user `u` and maybe their session `s`: what they do not reach
/// now, and the others if there are any of them.
pub(super) fn columns(with_session: bool) -> String {
    let is_hidden = match with_session {
        true => format!("m.hidden AND NOT {}", is_shown()),
        false => "m.hidden".to_string(),
    };
    format!(
        "ARRAY(SELECT m.library_id FROM library_members m WHERE m.user_id = u.id \
           AND {is_hidden}) AS hidden, \
         CASE WHEN EXISTS (SELECT FROM library_members m WHERE m.user_id = u.id AND {is_hidden}) \
           THEN ARRAY(SELECT m.library_id FROM library_members m WHERE m.user_id = u.id \
             AND NOT ({is_hidden})) END AS reached"
    )
}

/// What a session or a token leaves out, with [`columns`].
#[derive(sqlx::FromRow)]
pub(super) struct Reach {
    hidden: Vec<Uuid>,
    reached: Option<Vec<Uuid>>,
}

impl Reach {
    pub fn limit(self, user: &mut AuthUser) {
        user.hidden = self.hidden;
        let of_token = user.limits.as_ref().and_then(|l| l.libraries.clone());
        user.reached = match (of_token, self.reached) {
            (Some(own), Some(reached)) => {
                Some(own.into_iter().filter(|id| reached.contains(id)).collect())
            }
            (own, reached) => own.or(reached),
        };
    }
}

/// What the interface knows of the hidden libraries of someone.
#[derive(Debug, PartialEq, sqlx::FromRow, serde::Serialize)]
pub struct State {
    /// How long they stay shown.
    pub minutes: i16,
    /// Before they hide again, or null if they are hidden. Nobody has to have any.
    pub seconds_left: Option<i32>,
    /// Those that are shown now.
    pub libraries: Vec<Uuid>,
}

pub async fn state(pool: &sqlx::PgPool, user: &AuthUser) -> sqlx::Result<State> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT u.hidden_minutes AS minutes, CASE WHEN s.shown_until > now() \
           THEN ceil(extract(epoch FROM s.shown_until - now()))::int END AS seconds_left, \
         ARRAY(SELECT m.library_id FROM library_members m WHERE m.user_id = u.id \
           AND m.hidden AND {} ORDER BY 1) AS libraries \
         FROM users u JOIN sessions s ON s.user_id = u.id WHERE u.id = $1 AND s.token_hash = $2",
        is_shown()
    )))
    .bind(user.id)
    .bind(&user.session)
    .fetch_one(pool)
    .await
}

/// The password was given: this session shows them for a while.
pub async fn show(pool: &sqlx::PgPool, user: &AuthUser) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE sessions s SET shown_until = now() + make_interval(mins => u.hidden_minutes) \
         FROM users u WHERE u.id = s.user_id AND s.token_hash = $1",
    )
    .bind(&user.session)
    .execute(pool)
    .await?;
    Ok(())
}

/// Hides them at once, whatever the pages of this session have open.
pub async fn hide(pool: &sqlx::PgPool, user: &AuthUser) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE sessions SET shown_until = NULL WHERE token_hash = $1")
        .bind(&user.session)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM session_pages WHERE token_hash = $1")
        .bind(&user.session)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// What a page has open: a library, or a book of one. Only one that is still shown can stay
/// so. Tells whether it is hidden otherwise.
pub async fn open(
    pool: &sqlx::PgPool,
    user: &AuthUser,
    page: Uuid,
    (library, book): (Option<Uuid>, Option<Uuid>),
) -> sqlx::Result<bool> {
    let kept = sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO session_pages (token_hash, page, library_id) \
         SELECT s.token_hash, $2, m.library_id FROM sessions s \
         JOIN library_members m ON m.user_id = s.user_id AND m.hidden \
         AND m.library_id = COALESCE((SELECT library_id FROM books WHERE id = $4), $3) \
         WHERE s.token_hash = $1 AND {} \
         ON CONFLICT (token_hash, page) DO UPDATE SET library_id = EXCLUDED.library_id, \
         seen_at = now()",
        is_shown()
    )))
    .bind(&user.session)
    .bind(page)
    .bind(library)
    .bind(book)
    .execute(pool)
    .await?
    .rows_affected();
    // Those of pages that were closed go too.
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM session_pages WHERE token_hash = $1 \
         AND (page = $2 AND $3 OR seen_at < now() - interval '{SILENCE}')"
    )))
    .bind(&user.session)
    .bind(page)
    .bind(kept == 0)
    .execute(pool)
    .await?;
    Ok(kept > 0)
}

/// Whether a session shows a library, or none if it is over. For links, which bring no session.
pub async fn is_reached(pool: &sqlx::PgPool, session: &str, library: Uuid) -> sqlx::Result<bool> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT EXISTS (SELECT FROM sessions s JOIN library_members m ON m.user_id = s.user_id \
           AND m.library_id = $2 WHERE s.token_hash = $1 AND s.expires_at > now() \
           AND (NOT m.hidden OR {}))",
        is_shown()
    )))
    .bind(session)
    .bind(library)
    .fetch_one(pool)
    .await
}
