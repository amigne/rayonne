//! Counts the requests to a source that only accepts so many, for the whole server.
//!
//! They are counted in the database: a restart does not forget them. Automatic work
//! leaves some for people who ask about one document.

use sqlx::PgPool;

use super::Failure;

#[derive(Clone, Copy)]
pub struct Quota {
    access: &'static str,
    /// Requests that the source accepts in a period.
    pub most: i64,
    /// Those of them that automatic work does not use.
    kept: i64,
    /// Length of the period.
    pub hours: i32,
}

/// The clock of the source is not ours, and requests take time to reach it.
const MARGIN_SECONDS: f64 = 60.0;
/// Free requests from which automatic work starts again, enough for a document.
const ENOUGH: i64 = 6;
/// Without a word from the source on how long to wait.
const PAUSE_SECONDS: i64 = 3600;
const MAX_PAUSE_SECONDS: i64 = 2 * 86_400;

/// Those of the Grand Comics Database, by address or by account.
pub const ANONYMOUS: Quota = Quota {
    access: "grand_comics",
    most: 30,
    kept: 10,
    hours: 1,
};
pub const WITH_TOKEN: Quota = Quota {
    access: "grand_comics_token",
    most: 2000,
    kept: 200,
    hours: 24,
};

impl Quota {
    /// Requests that can still be sent now.
    pub async fn left(&self, pool: &PgPool) -> sqlx::Result<i64> {
        let sent: Option<i64> = sqlx::query_scalar(
            "SELECT count(*) FROM source_requests \
             WHERE access = $1 AND at > clock_timestamp() - make_interval(hours => $2, secs => $3) \
             HAVING NOT EXISTS (SELECT FROM source_pauses \
               WHERE access = $1 AND until > clock_timestamp())",
        )
        .bind(self.access)
        .bind(self.hours)
        .bind(MARGIN_SECONDS)
        .fetch_optional(pool)
        .await?;
        Ok(sent.map_or(0, |sent| (self.most - sent).max(0)))
    }

    /// Whether automatic work can ask about another document.
    pub async fn has_room(&self, pool: &PgPool) -> sqlx::Result<bool> {
        Ok(self.left(pool).await? >= self.kept + ENOUGH)
    }

    /// Automatic requests in a day, at most.
    pub fn automatic_in_a_day(&self) -> i64 {
        (self.most - self.kept) * 24 / i64::from(self.hours)
    }

    /// Counts a request that is about to be sent, if it can be. Requests come one at a
    /// time.
    pub(super) async fn take(&self, pool: &PgPool, by_hand: bool) -> Result<(), Failure> {
        let kept = if by_hand { 0 } else { self.kept };
        if self.left(pool).await? <= kept {
            return Err(Failure::Limit);
        }
        sqlx::query("DELETE FROM source_requests WHERE at < clock_timestamp() - interval '2 days'")
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO source_requests (access) VALUES ($1)")
            .bind(self.access)
            .execute(pool)
            .await?;
        Ok(())
    }

    /// Asks nothing more for a while, as the source wants.
    pub(super) async fn pause(&self, pool: &PgPool, seconds: Option<i64>) -> sqlx::Result<()> {
        let seconds = seconds
            .unwrap_or(PAUSE_SECONDS)
            .clamp(60, MAX_PAUSE_SECONDS);
        sqlx::query(
            "INSERT INTO source_pauses (access, until) \
             VALUES ($1, clock_timestamp() + make_interval(secs => $2)) \
             ON CONFLICT (access) DO UPDATE SET until = EXCLUDED.until",
        )
        .bind(self.access)
        .bind(seconds as f64)
        .execute(pool)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test]
    async fn automatic_work_leaves_requests_for_people(pool: PgPool) {
        let quota = Quota {
            access: "test",
            most: 8,
            kept: 2,
            hours: 1,
        };
        assert!(quota.has_room(&pool).await.unwrap());
        for _ in 0..6 {
            quota.take(&pool, false).await.unwrap();
        }
        assert!(!quota.has_room(&pool).await.unwrap());
        assert!(matches!(
            quota.take(&pool, false).await,
            Err(Failure::Limit)
        ));
        for _ in 0..2 {
            quota.take(&pool, true).await.unwrap();
        }
        assert!(matches!(quota.take(&pool, true).await, Err(Failure::Limit)));
        assert_eq!(quota.left(&pool).await.unwrap(), 0);

        // The next period, a little later than an hour.
        let older = |minutes: i32| {
            sqlx::query("UPDATE source_requests SET at = now() - make_interval(mins => $1)")
                .bind(minutes)
                .execute(&pool)
        };
        older(60).await.unwrap();
        assert_eq!(quota.left(&pool).await.unwrap(), 0);
        older(62).await.unwrap();
        assert_eq!(quota.left(&pool).await.unwrap(), 8);

        quota.pause(&pool, Some(120)).await.unwrap();
        assert!(matches!(quota.take(&pool, true).await, Err(Failure::Limit)));
    }
}
