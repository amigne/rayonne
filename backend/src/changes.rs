//! What changed in the libraries since a moment, for the programs that keep a copy of them.
//! Triggers write it in `book_changes`.

use std::time::Duration;

use serde::Serialize;
use sqlx::PgPool;
use tokio::sync::OwnedSemaphorePermit;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::comic::ComicCache;
use crate::error::AppError;
use crate::records::{self, Record};

/// How long the server remembers that a book has left a library.
pub const KEPT_DAYS: i32 = 90;

/// Where a program is in the changes. Times are in microseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cursor {
    /// The copy of the program had everything until then. Books gone before are of no
    /// interest to it.
    from: i64,
    /// The last change that it received.
    at: i64,
    book: Uuid,
}

/// The year 10000: the database cannot count much further.
const LAST: i64 = 253_402_300_800_000_000;

impl Cursor {
    fn read(text: &str) -> Option<Self> {
        let mut parts = text.splitn(3, '.');
        let mut next = || parts.next();
        let time = |text: &str| text.parse().ok().filter(|time| (0..LAST).contains(time));
        Some(Self {
            from: time(next()?)?,
            at: time(next()?)?,
            book: next()?.parse().ok()?,
        })
    }

    fn write(self) -> String {
        format!("{}.{}.{}", self.from, self.at, self.book.simple())
    }
}

#[derive(Serialize)]
pub struct Change {
    pub id: Uuid,
    pub library_id: Uuid,
    /// It is not in this library any more: `book` is then null.
    pub deleted: bool,
    pub book: Option<Record>,
}

#[derive(Serialize)]
pub struct Changes {
    pub changes: Vec<Change>,
    /// Others follow at once.
    pub more: bool,
    /// Where to go on from.
    pub next: String,
    /// In memory, until the answer is sent.
    #[serde(skip)]
    pub room: OwnedSemaphorePermit,
}

/// The oldest change first, and each book once, as it is now.
pub async fn read(
    pool: &PgPool,
    comics: &ComicCache,
    user: &AuthUser,
    libraries: &[Uuid],
    since: Option<&str>,
    limit: i64,
) -> Result<Changes, AppError> {
    // The changes of the transactions that go on are not visible yet, and are then dated
    // before others that are: wait for them. A query of its own, so that the next one sees
    // all those that have ended since.
    let end: i64 = sqlx::query_scalar(
        "SELECT (extract(epoch FROM LEAST(now(), (SELECT min(xact_start) FROM pg_stat_activity \
         WHERE datname = current_database() AND backend_xid IS NOT NULL))) * 1000000)::int8",
    )
    .fetch_one(pool)
    .await?;
    let start = match since {
        None => Cursor {
            from: end,
            at: i64::MIN,
            book: Uuid::nil(),
        },
        Some(text) => match Cursor::read(text) {
            Some(cursor) => cursor,
            None => {
                let at = moment(pool, text).await?;
                Cursor {
                    from: at,
                    at,
                    book: Uuid::nil(),
                }
            }
        },
    };
    let kept = i64::from(KEPT_DAYS) * 86_400_000_000;
    if start.from < end - kept {
        return Err(AppError::rejected(
            "changes_expired",
            "too long ago: read all the books again, without `since`",
        ));
    }
    // One more, to know whether others follow.
    let mut rows: Vec<(Uuid, Uuid, i64, bool)> = sqlx::query_as(
        "SELECT c.book_id, c.library_id, (extract(epoch FROM c.changed_at) * 1000000)::int8, c.gone \
         FROM book_changes c WHERE c.library_id = ANY($1) \
         AND c.changed_at < to_timestamp(0) + $2 * interval '1 microsecond' \
         AND ($3 = $7 OR (c.changed_at, c.book_id) > \
           (to_timestamp(0) + NULLIF($3, $7) * interval '1 microsecond', $4)) \
         AND (NOT c.gone OR c.changed_at >= to_timestamp(0) + $5 * interval '1 microsecond') \
         ORDER BY c.changed_at, c.book_id, c.gone DESC LIMIT $6",
    )
    .bind(libraries)
    .bind(end)
    .bind(start.at)
    .bind(start.book)
    .bind(start.from)
    .bind(limit + 1)
    .bind(i64::MIN)
    .fetch_all(pool)
    .await?;
    let mut more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    // As many as can be read together.
    let books: Vec<Uuid> = rows.iter().map(|row| row.0).collect();
    let mut bytes = 0;
    for (i, weight) in records::weights(pool, &books)
        .await?
        .into_iter()
        .enumerate()
    {
        if i > 0 && bytes + weight > records::MAX_BYTES {
            rows.truncate(i);
            more = true;
            break;
        }
        bytes += weight;
    }
    let room = comics.list_room(user.who(), bytes).await?;
    let next = match rows.last() {
        Some((book, _, at, _)) if more => Cursor {
            from: start.from,
            at: *at,
            book: *book,
        },
        _ => Cursor {
            from: end.max(start.from),
            at: end.max(start.at),
            book: if end >= start.at {
                Uuid::nil()
            } else {
                start.book
            },
        },
    };
    let present: Vec<Uuid> = rows.iter().filter(|r| !r.3).map(|r| r.0).collect();
    let mut records = records::read(pool, user, &present)
        .await?
        .into_iter()
        .peekable();
    let mut changes = Vec::with_capacity(rows.len());
    for (id, library_id, _, gone) in rows {
        // It may have gone between the two readings: this is told already.
        let book = records.next_if(|record| !gone && record.id == id);
        let book = book.filter(|record| record.library_id == library_id);
        changes.push(Change {
            id,
            library_id,
            deleted: book.is_none(),
            book,
        });
    }
    Ok(Changes {
        changes,
        more,
        next: next.write(),
        room,
    })
}

/// A moment that someone wrote.
async fn moment(pool: &PgPool, text: &str) -> Result<i64, AppError> {
    let is_time = text.len() >= 10 && text.starts_with(|c: char| c.is_ascii_digit());
    let read = sqlx::query_scalar("SELECT (extract(epoch FROM $1::timestamptz) * 1000000)::int8")
        .bind(text)
        .fetch_one(pool)
        .await;
    match read {
        Ok(at) if is_time && at < LAST => Ok(at),
        Err(e) if e.as_database_error().is_none() => Err(e.into()),
        _ => Err(AppError::malformed(
            "since: neither a time in ISO 8601 nor the `next` of an answer",
        )),
    }
}

/// Forgets the books that left long ago, once in a while.
pub async fn keep_forgetting(pool: PgPool) {
    loop {
        if let Err(e) = forget(&pool).await {
            tracing::warn!(error = %e, "forgetting old changes");
        }
        tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
    }
}

/// Those in the trash stay, since they can come back.
pub async fn forget(pool: &PgPool) -> sqlx::Result<u64> {
    let done = sqlx::query(
        "DELETE FROM book_changes c WHERE c.gone \
         AND c.changed_at < now() - make_interval(days => $1) AND NOT EXISTS \
         (SELECT FROM books b WHERE b.id = c.book_id AND b.library_id = c.library_id)",
    )
    // One more day: a program that is in time must not miss any.
    .bind(KEPT_DAYS + 1)
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}
