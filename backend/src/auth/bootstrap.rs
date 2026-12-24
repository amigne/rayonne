use sqlx::PgPool;

use super::hash_password;

/// Crée l'administrateur global initial à partir de l'environnement,
/// s'il n'existe pas déjà. Sans `RAYONNE_ADMIN_EMAIL`/`RAYONNE_ADMIN_PASSWORD`,
/// aucun compte n'est créé (il n'y a pas d'inscription libre).
pub async fn ensure_admin(pool: &PgPool) -> anyhow::Result<()> {
    let (Ok(email), Ok(password)) = (
        std::env::var("RAYONNE_ADMIN_EMAIL"),
        std::env::var("RAYONNE_ADMIN_PASSWORD"),
    ) else {
        tracing::info!("RAYONNE_ADMIN_EMAIL/PASSWORD absents : aucun administrateur initial créé");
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
        tracing::info!(%email, "administrateur initial créé");
    } else {
        tracing::info!(%email, "administrateur initial déjà présent");
    }
    Ok(())
}
