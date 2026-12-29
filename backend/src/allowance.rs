//! Limits what the language model may use each month, for each user and for the
//! whole server.
//!
//! The most that a question can take is set aside before it is asked, and what it
//! did not take is given back. Questions asked together cannot go over the limits.

use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::ai::Usage;
use crate::error::AppError;
use crate::settings::{self, Settings};

/// In tokens for a calendar month, in UTC. None is no limit.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    pub user: Option<i64>,
    pub server: Option<i64>,
}

impl Default for Limits {
    /// About a thousand books for a user, and five thousand for the server.
    fn default() -> Self {
        Self {
            user: Some(2_000_000),
            server: Some(10_000_000),
        }
    }
}

impl Limits {
    pub async fn load(s: &Settings) -> Result<Self, AppError> {
        let Some(text) = s.get_text(settings::AI_LIMITS).await? else {
            return Ok(Self::default());
        };
        serde_json::from_str(&text)
            .map_err(|e| AppError::Internal(format!("limits of the AI: {e}")))
    }

    /// Refuses what cannot be a limit.
    pub fn check(self) -> Result<(), AppError> {
        if [self.user, self.server]
            .iter()
            .flatten()
            .any(|&limit| limit < 0)
        {
            return Err(AppError::rejected("bad_request", "negative limit"));
        }
        Ok(())
    }

    pub async fn save(self, s: &Settings) -> Result<(), AppError> {
        self.check()?;
        let text = json!(self).to_string();
        s.set_text(settings::AI_LIMITS, Some(&text)).await
    }
}

fn reached() -> AppError {
    let message = "the monthly limit of the AI is reached";
    AppError::Rejected("ai_limit", message.to_string())
}

const MONTH: &str = "date_trunc('month', now() AT TIME ZONE 'UTC')::date";

/// What a user, or the server for None, has used this month.
async fn used(db: &mut PgConnection, user: Option<Uuid>) -> Result<i64, AppError> {
    let sql = format!(
        "SELECT tokens FROM ai_usage WHERE month = {MONTH} AND user_id IS NOT DISTINCT FROM $1"
    );
    let tokens = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(user)
        .fetch_optional(db)
        .await?;
    Ok(tokens.unwrap_or(0))
}

pub async fn used_by_server(pool: &PgPool) -> Result<i64, AppError> {
    used(&mut *pool.acquire().await?, None).await
}

async fn left_in(
    db: &mut PgConnection,
    limits: Limits,
    user: Option<Uuid>,
) -> Result<Option<i64>, AppError> {
    let mut left = match limits.server {
        Some(limit) => Some(limit - used(db, None).await?),
        None => None,
    };
    if let (Some(limit), Some(_)) = (limits.user, user) {
        let own = limit - used(db, user).await?;
        left = Some(left.map_or(own, |left| left.min(own)));
    }
    Ok(left.map(|left| left.max(0)))
}

/// Tokens that a user can still use this month. None is no limit.
pub async fn left(pool: &PgPool, limits: Limits, user: Uuid) -> Result<Option<i64>, AppError> {
    left_in(&mut *pool.acquire().await?, limits, Some(user)).await
}

/// Refuses what could not ask anything.
pub async fn ensure_some_left(pool: &PgPool, limits: Limits, user: Uuid) -> Result<(), AppError> {
    match left(pool, limits, user).await? {
        Some(0) => Err(reached()),
        _ => Ok(()),
    }
}

/// Who a question is counted for. Without a user, only the server.
#[derive(Clone, Copy)]
pub struct Payer<'a> {
    pub pool: &'a PgPool,
    pub user: Option<Uuid>,
}

/// Tokens set aside for a question. Stays counted if it is lost, as when the
/// question is interrupted: it may have been paid for.
#[must_use]
pub struct Reserved<'a> {
    payer: Payer<'a>,
    /// Kept in case the question goes on past the end of the month.
    month: String,
    tokens: i64,
}

impl<'a> Payer<'a> {
    pub async fn reserve(self, limits: Limits, tokens: i64) -> Result<Reserved<'a>, AppError> {
        let mut tx = self.pool.begin().await?;
        // One at a time, or two could take the same tokens.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('rayonne ai_usage'))")
            .execute(&mut *tx)
            .await?;
        let left = left_in(&mut tx, limits, self.user).await?;
        if left.is_some_and(|left| left < tokens) {
            return Err(reached());
        }
        let month: String =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT {MONTH}::text")))
                .fetch_one(&mut *tx)
                .await?;
        self.add(&mut tx, &month, tokens).await?;
        tx.commit().await?;
        Ok(Reserved {
            payer: self,
            month,
            tokens,
        })
    }

    async fn add(self, db: &mut PgConnection, month: &str, tokens: i64) -> Result<(), AppError> {
        // The account may have been deleted in the meantime.
        sqlx::query(
            "INSERT INTO ai_usage AS a (month, user_id, tokens) \
             SELECT $1::date, id, $3 FROM ( \
               SELECT id FROM users WHERE id = $2 UNION ALL SELECT NULL) payers \
             ON CONFLICT (month, user_id) DO UPDATE SET tokens = GREATEST(0, a.tokens + $3)",
        )
        .bind(month)
        .bind(self.user)
        .bind(tokens)
        .execute(db)
        .await?;
        Ok(())
    }
}

impl Reserved<'_> {
    /// Counts what the question really took.
    pub async fn settle(self, usage: Usage) -> Result<(), AppError> {
        let difference = usage.input + usage.output - self.tokens;
        let mut db = self.payer.pool.acquire().await?;
        self.payer.add(&mut db, &self.month, difference).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestApp;

    fn code<T>(result: Result<T, AppError>) -> &'static str {
        match result {
            Err(AppError::Rejected(code, _)) => code,
            Err(e) => panic!("{e:?}"),
            Ok(_) => "",
        }
    }

    async fn user(app: &TestApp) -> Uuid {
        let who = app.user().await;
        let id = app.get_json(&who, "/me").await["id"].clone();
        id.as_str().unwrap().parse().unwrap()
    }

    #[sqlx::test]
    async fn users_and_the_server_have_their_limits(pool: PgPool) {
        let app = TestApp::new(pool.clone());
        let limits = Limits {
            user: Some(100),
            server: Some(150),
        };
        let (ada, bob) = (user(&app).await, user(&app).await);
        let pay = |user| Payer {
            pool: &pool,
            user: Some(user),
        };
        let usage = |input, output| Usage { input, output };

        let reserved = pay(ada).reserve(limits, 80).await.unwrap();
        // Counted while the question is being asked.
        assert_eq!(left(&pool, limits, ada).await.unwrap(), Some(20));
        assert_eq!(code(pay(ada).reserve(limits, 21).await), "ai_limit");
        reserved.settle(usage(30, 20)).await.unwrap();
        assert_eq!(left(&pool, limits, ada).await.unwrap(), Some(50));

        // An answer can take more than expected.
        let reserved = pay(bob).reserve(limits, 60).await.unwrap();
        reserved.settle(usage(60, 30)).await.unwrap();
        // Bob has 10 left, and so has the server.
        assert_eq!(left(&pool, limits, bob).await.unwrap(), Some(10));
        assert_eq!(left(&pool, limits, ada).await.unwrap(), Some(10));
        assert_eq!(code(pay(ada).reserve(limits, 11).await), "ai_limit");
        let nobody = Payer {
            pool: &pool,
            user: None,
        };
        nobody
            .reserve(limits, 10)
            .await
            .unwrap()
            .settle(usage(10, 0))
            .await
            .unwrap();
        assert_eq!(code(ensure_some_left(&pool, limits, ada).await), "ai_limit");

        // Deleting an account gives nothing back to the server.
        sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(bob)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(used_by_server(&pool).await.unwrap(), 150);

        let none = Limits {
            user: None,
            server: None,
        };
        assert_eq!(left(&pool, none, ada).await.unwrap(), None);
        assert!(pay(ada).reserve(none, 1_000_000).await.is_ok());
        // Another month starts from nothing.
        sqlx::query("UPDATE ai_usage SET month = month - interval '1 month'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(left(&pool, limits, ada).await.unwrap(), Some(100));
    }

    #[sqlx::test]
    async fn questions_asked_together_stay_within_the_limit(pool: PgPool) {
        let app = TestApp::new(pool.clone());
        let ada = user(&app).await;
        let limits = Limits {
            user: Some(100),
            server: None,
        };
        let payer = Payer {
            pool: &pool,
            user: Some(ada),
        };
        let asked = (0..20).map(|_| payer.reserve(limits, 30));
        let asked = futures_util::future::join_all(asked).await;
        assert_eq!(asked.iter().filter(|r| r.is_ok()).count(), 3);
    }
}
