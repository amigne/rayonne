use sqlx::PgPool;

use super::hash_password;

/// Creates the first global administrator from the environment, if this account does
/// not exist. Without `RAYONNE_ADMIN_EMAIL` and `RAYONNE_ADMIN_PASSWORD`, no account is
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

    let hash = hash_password(&password).map_err(|e| anyhow::anyhow!("{e:?}"))?;

    let id: Option<uuid::Uuid> = sqlx::query_scalar(
        r#"
        INSERT INTO users (email, password_hash, is_global_admin)
        VALUES ($1, $2, true)
        ON CONFLICT (email) DO NOTHING
        RETURNING id
        "#,
    )
    .bind(&email)
    .bind(&hash)
    .fetch_optional(pool)
    .await?;

    if let Some(id) = id {
        crate::audit::first_admin(pool, id, &email).await?;
        tracing::info!(%email, "first administrator created");
    } else {
        tracing::info!(%email, "the first administrator exists already");
    }
    Ok(())
}
