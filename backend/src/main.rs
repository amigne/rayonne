// The description of the API is one large `json!`, beyond the usual limit.
#![recursion_limit = "512"]

mod absent;
mod ai;
mod allowance;
mod apart;
mod archive;
mod articles;
mod audit;
mod auth;
mod batches;
mod calibre;
mod calibre_dir;
mod calibre_marks;
mod changes;
mod clean;
mod comic;
mod complete;
mod config;
mod connections;
mod content;
mod contents;
mod cover;
mod db;
mod discarded;
mod disposition;
mod embed;
mod error;
mod excerpt;
mod export;
mod filters;
mod form;
mod import;
mod imports;
mod indexer;
mod inside;
mod isbn;
mod issues;
mod kind;
mod kindle;
mod languages;
mod looks;
mod mailer;
mod maintenance;
mod master_key;
mod metadata;
mod migrations;
mod names;
mod nextcloud;
mod outlines;
mod outside;
mod partial;
mod passages;
mod periodicals;
mod poppler;
mod proposals;
mod ratelimit;
mod reading_copies;
mod records;
mod roles;
mod routes;
mod running;
mod s3;
mod scans;
mod sealed;
mod settings;
mod shops;
mod sources;
mod storage;
mod style;
mod taste;
#[cfg(test)]
mod test_support;
mod text;
mod vectors;
mod web;
mod webdav;
mod words;
mod worker;
mod xml;
mod zip_stream;

use anyhow::Context;
use std::net::SocketAddr;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Before anything else takes some of its memory.
    if apart::run(&args)? {
        return Ok(());
    }
    serve(args)
}

#[tokio::main]
async fn serve(args: Vec<String>) -> anyhow::Result<()> {
    match dotenvy::dotenv() {
        Err(dotenvy::Error::LineParse(..)) => {
            // Not the error itself, which can have a secret.
            anyhow::bail!("`.env` has a line that cannot be read: values with spaces need quotes")
        }
        // The variables can also come from elsewhere.
        Err(e) if !e.not_found() => eprintln!("`.env` is not read: {e}"),
        _ => {}
    }
    let is_worker = args == ["worker"];
    if scans::paddle::run(&args)? {
        return Ok(());
    }
    if sources::modules::check::run(&args).await? {
        return Ok(());
    }
    if !is_worker && maintenance::run(&args).await? {
        return Ok(());
    }
    init_tracing();

    let config = config::Config::from_env().context("invalid configuration")?;
    let pool = db::connect(&config)
        .await
        .context("connecting to the database")?;
    running::announce(&pool).await?;
    // Without a key of its own, this run must not decide for the next ones.
    let is_set = std::env::var("RAYONNE_MASTER_KEY").is_ok();
    master_key::verify_known(&pool, &config.master_key).await?;
    migrations::run(&pool)
        .await
        .context("applying the migrations")?;
    let store = std::sync::Arc::new(open_store(&config)?);
    master_key::verify(&pool, &store, &config.master_key, is_set).await?;
    let protected = auth::totp_secret::protect(&pool, &config.master_key).await?;
    if protected > 0 {
        tracing::info!(accounts = protected, "secrets of second factors encrypted");
    }
    let converted = languages::convert_stored(&pool)
        .await
        .context("converting the languages of documents")?;
    if converted > 0 {
        tracing::info!(converted, "languages now have the code that Calibre uses");
    }
    match &config.recovery_key {
        Some(key) => tracing::info!(id = %key.id(), "recovery key set up"),
        None => tracing::warn!(
            "no RAYONNE_RECOVERY_PUBLIC_KEY: if the master key is lost, so are all files. \
                 See docs/encryption.md to create a recovery key"
        ),
    }

    let settings = std::sync::Arc::new(settings::Settings::new(pool.clone(), config.master_key));
    let pace = std::sync::Arc::new(sources::Pace::default());
    let imports = imports::job::Setup::new(config.calibre_dir.clone());
    let work = worker::run(
        pool.clone(),
        store.clone(),
        settings.clone(),
        pace.clone(),
        imports,
    );
    if is_worker {
        anyhow::ensure!(
            std::env::var("RAYONNE_MASTER_KEY").is_ok(),
            "RAYONNE_MASTER_KEY is not set: the worker needs the one of the server"
        );
        work.await;
        return Ok(());
    }
    auth::bootstrap::ensure_admin(&pool)
        .await
        .context("creating the first administrator")?;

    if std::env::var("RAYONNE_WORKER").as_deref() != Ok("external") {
        tokio::spawn(work);
    }

    if std::env::var("RAYONNE_WEBDAV_MAX_BYTES").is_ok_and(|v| !v.is_empty()) {
        tracing::warn!("RAYONNE_WEBDAV_MAX_BYTES does nothing any more: imports have no limit");
    }
    let days = audit::retention_days().context("invalid configuration")?;
    tokio::spawn(audit::keep_retention(pool.clone(), days));
    tokio::spawn(discarded::keep_removing(pool.clone(), store.clone()));
    tokio::spawn(changes::keep_forgetting(pool.clone()));
    tokio::spawn(routes::keep_removing_invitations(pool.clone()));

    match &config.calibre_dir {
        Some(dir) => {
            tracing::info!(dir = %dir.path().display(), "Calibre import by server path: enabled")
        }
        None => {
            tracing::info!("Calibre import by server path: disabled (RAYONNE_CALIBRE_DIR not set)")
        }
    }

    let app = routes::router(
        pool,
        store,
        settings,
        pace,
        config.max_upload_bytes,
        config.calibre_dir,
        config.programs,
    );

    let addr: SocketAddr = config.bind_addr.parse().context("invalid RAYONNE_BIND")?;
    let listener = connections::listen(addr)?;
    tracing::info!("Rayonne listens on http://{addr}");
    connections::serve(listener, app).await;
    Ok(())
}

/// Opens the storage backend: S3 if it is configured, local disk otherwise.
fn open_store(config: &config::Config) -> anyhow::Result<storage::EncryptedStore> {
    let backend: Box<dyn storage::ObjectStore> = match s3::S3Config::from_env()? {
        Some(cfg) => {
            tracing::info!(bucket = %cfg.bucket, endpoint = %cfg.endpoint, "files are stored in S3");
            Box::new(s3::S3Store::new(cfg).context("setting S3 up")?)
        }
        None => {
            tracing::info!(dir = %config.storage_dir.display(), "files are stored on the local disk");
            Box::new(storage::LocalStore::new(&config.storage_dir).context("storage folder")?)
        }
    };
    Ok(storage::EncryptedStore::new(
        backend,
        config.master_key,
        config.recovery_key.clone(),
    ))
}

fn init_tracing() {
    // The protocol of assistants tells the start and the end of each request.
    let usual = "info,rayonne=debug,rmcp=warn";
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(usual));
    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .init();
}
