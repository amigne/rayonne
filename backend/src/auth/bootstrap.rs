use sqlx::PgPool;

use super::hash_password;
use crate::settings;

/// Creates the first global administrator from the environment, if there is none yet: an
/// account that was removed since does not come back. Without `RAYONNE_ADMIN_EMAIL` and `RAYONNE_ADMIN_PASSWORD`, no account is
/// created.
pub async fn ensure_admin(pool: &PgPool) -> anyhow::Result<()> {
    // docker-compose.yml gives empty values when they are not set.
    let read = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    let (Some(email), Some(password)) =
        (read("RAYONNE_ADMIN_EMAIL"), read("RAYONNE_ADMIN_PASSWORD"))
    else {
        tracing::info!(
            "no RAYONNE_ADMIN_EMAIL and RAYONNE_ADMIN_PASSWORD: no first administrator created"
        );
        return Ok(());
    };

    create(pool, email.trim(), &password).await
}

async fn create(pool: &PgPool, email: &str, password: &str) -> anyhow::Result<()> {
    let is_there =
        "SELECT EXISTS (SELECT FROM users WHERE is_global_admin AND deactivated_at IS NULL)";
    if sqlx::query_scalar(is_there).fetch_one(pool).await? {
        tracing::info!("there is an administrator already");
        return Ok(());
    }
    // Later, nothing would tell why this account cannot sign in.
    settings::validate_email(email)
        .map_err(|_| anyhow::anyhow!("RAYONNE_ADMIN_EMAIL is not an email address"))?;
    settings::validate_password(password)
        .map_err(|_| anyhow::anyhow!("RAYONNE_ADMIN_PASSWORD needs at least 8 characters"))?;
    let hash = hash_password(password).map_err(|e| anyhow::anyhow!("{e:?}"))?;

    let id: Option<uuid::Uuid> = sqlx::query_scalar(
        r#"
        INSERT INTO users (email, password_hash, is_global_admin)
        SELECT $1, $2, true
        WHERE NOT EXISTS (SELECT FROM users WHERE is_global_admin AND deactivated_at IS NULL)
        ON CONFLICT (email) DO NOTHING
        RETURNING id
        "#,
    )
    .bind(email)
    .bind(&hash)
    .fetch_optional(pool)
    .await?;

    if let Some(id) = id {
        crate::audit::first_admin(pool, id, email).await?;
        tracing::info!(%email, "first administrator created");
    } else {
        tracing::info!(%email, "there is an administrator already, or this account exists");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test]
    async fn the_first_administrator_does_not_come_back(pool: PgPool) {
        let emails = async || -> Vec<String> {
            sqlx::query_scalar("SELECT email::text FROM users ORDER BY email")
                .fetch_all(&pool)
                .await
                .unwrap()
        };
        let first = "first@example.org";
        assert!(create(&pool, "first", "password").await.is_err());
        assert!(create(&pool, first, "short").await.is_err());
        create(&pool, first, "password").await.unwrap();
        // The settings of before do nothing any more.
        create(&pool, "first", "short").await.unwrap();
        assert_eq!(emails().await, [first]);

        // Someone else took over, and removed this account.
        sqlx::query("UPDATE users SET email = 'next@example.org'")
            .execute(&pool)
            .await
            .unwrap();
        create(&pool, first, "password").await.unwrap();
        assert_eq!(emails().await, ["next@example.org"]);
    }
}
