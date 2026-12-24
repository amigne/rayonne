// La spec OpenAPI est construite avec un gros json! ; on relève la limite.
#![recursion_limit = "256"]

mod ai;
mod auth;
mod calibre;
mod calibre_dir;
mod comic;
mod config;
mod db;
mod embed;
mod error;
mod export;
mod import;
mod mailer;
mod metadata;
mod ratelimit;
mod routes;
mod s3;
mod settings;
mod storage;
#[cfg(test)]
mod test_support;
mod web;
mod webdav;

use anyhow::Context;
use std::net::SocketAddr;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    init_tracing();

    let config = config::Config::from_env().context("configuration invalide")?;
    let pool = db::connect(&config)
        .await
        .context("connexion à la base de données")?;
    db::run_migrations(&pool)
        .await
        .context("exécution des migrations")?;
    auth::bootstrap::ensure_admin(&pool)
        .await
        .context("création de l'administrateur initial")?;

    // Dorsal de stockage : S3-compatible si configuré, sinon disque local.
    // Le chiffrement reste côté client dans les deux cas (EncryptedStore).
    let backend: Box<dyn storage::ObjectStore> = match s3::S3Config::from_env() {
        Some(cfg) => {
            tracing::info!(bucket = %cfg.bucket, endpoint = %cfg.endpoint, "stockage objet : S3");
            Box::new(s3::S3Store::new(cfg).context("initialisation du dorsal S3")?)
        }
        None => {
            tracing::info!(dir = %config.storage_dir.display(), "stockage objet : disque local");
            Box::new(storage::LocalStore::new(&config.storage_dir).context("stockage objet")?)
        }
    };
    let store = std::sync::Arc::new(storage::EncryptedStore::new(backend, config.master_key));

    let settings = std::sync::Arc::new(settings::Settings::new(pool.clone(), config.master_key));

    match &config.calibre_dir {
        Some(dir) => {
            tracing::info!(dir = %dir.path().display(), "Calibre import/export by server path: enabled")
        }
        None => tracing::info!(
            "Calibre import/export by server path: disabled (RAYONNE_CALIBRE_DIR not set)"
        ),
    }

    let app = routes::router(
        pool,
        store,
        settings,
        config.max_upload_bytes,
        config.calibre_dir,
    );

    let addr: SocketAddr = config.bind_addr.parse().context("RAYONNE_BIND invalide")?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!("Rayonne écoute sur http://{addr}");
    axum::serve(listener, app).await?;
    Ok(())
}

fn init_tracing() {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,rayonne=debug"));
    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .init();
}
