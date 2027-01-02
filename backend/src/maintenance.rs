//! Commands to run by hand: a new password, and on the stored files, recovery key, change
//! of format and of master key. The procedures are in `docs/encryption.md`.
//!
//! Commands that change files go through them one at a time and skip those that
//! are done, so an interrupted command can be run again.

use std::io::Read;
use std::sync::Arc;

use anyhow::{bail, ensure, Context, Result};
use sqlx::PgPool;

use crate::auth::totp_secret;
use crate::config::Config;
use crate::master_key;
use crate::outlines;
use crate::routes::passwords;
use crate::running;
use crate::sealed::{Key, RecoveryPrivateKey};
use crate::storage::{self, EncryptedStore};

const USAGE: &str = "\
Usage: rayonne [COMMAND]

Without a command, starts the server.

Commands:
  worker                 Index the books, for a server with RAYONNE_WORKER=external
  check-module ADDRESS   Check that a source module follows the contract
                         (see docs/source-modules.md)
  password-link EMAIL    Give a link that lets this person choose a new password
  generate-recovery-key  Create a recovery key pair (run it on another computer)
  upgrade-files          Make the files stored so far recoverable
  rotate-master-key      Protect everything with RAYONNE_NEW_MASTER_KEY
  recover-files          Protect the files with a new RAYONNE_MASTER_KEY, given
                         the recovery private key on standard input
  update-migrations      Accept a database created before the first release
                         (see docs/deployment.md)

The server and the worker must be stopped for the last four. See docs/encryption.md.";

/// Runs the command given on the command line. Returns false if there is none.
pub async fn run(args: &[String]) -> Result<bool> {
    match args {
        [] => Ok(false),
        [command] => {
            match command.as_str() {
                "generate-recovery-key" => generate_recovery_key(),
                "upgrade-files" => upgrade_files().await?,
                "rotate-master-key" => rotate_master_key().await?,
                "recover-files" => recover_files().await?,
                "update-migrations" => update_migrations().await?,
                "help" | "--help" | "-h" => println!("{USAGE}"),
                _ => bail!("unknown command: {command}\n\n{USAGE}"),
            }
            Ok(true)
        }
        [command, email] if command == "password-link" => {
            password_link(email).await?;
            Ok(true)
        }
        _ => bail!("unknown command, or wrong number of arguments\n\n{USAGE}"),
    }
}

fn generate_recovery_key() {
    let private = RecoveryPrivateKey::generate();
    let public = private.public();
    println!(
        "Recovery key {}\n\n\
         PRIVATE KEY. Keep it offline, in at least two safe places, and never on the\n\
         server. Whoever has it and a copy of the stored files can read them all.\n\n\
         {}\n\n\
         PUBLIC KEY. Add this line to the configuration of the server:\n\n\
         RAYONNE_RECOVERY_PUBLIC_KEY={}",
        public.id(),
        private.encode(),
        public.encode()
    );
}

/// Opens the database and the files with the configuration of the server.
async fn connect() -> Result<(PgPool, Config, Arc<EncryptedStore>)> {
    ensure!(
        std::env::var("RAYONNE_MASTER_KEY").is_ok(),
        "RAYONNE_MASTER_KEY is not set"
    );
    let config = Config::from_env()?;
    let pool = crate::db::connect(&config)
        .await
        .context("connecting to the database")?;
    let store = Arc::new(crate::open_store(&config)?);
    Ok((pool, config, store))
}

/// For the last administrator, who has nobody else to ask.
async fn password_link(email: &str) -> Result<()> {
    let config = Config::from_env()?;
    let pool = crate::db::connect(&config)
        .await
        .context("connecting to the database")?;
    let Some(token) = passwords::link_for(&pool, email).await? else {
        bail!("no active account has this address");
    };
    crate::audit::password_link(&pool, email).await?;
    let path = passwords::link_path(&token);
    let hours = passwords::LINK_HOURS;
    match &config.programs.address {
        Some(address) => println!("Valid for {hours} hours, once:\n{address}{path}"),
        None => println!(
            "Valid for {hours} hours, once. Add this to the address of your server:\n{path}"
        ),
    }
    Ok(())
}

async fn update_migrations() -> Result<()> {
    let config = Config::from_env()?;
    let pool = crate::db::connect(&config)
        .await
        .context("connecting to the database")?;
    let _alone = running::alone(&pool).await?;
    if crate::migrations::update_history(&pool).await? {
        println!("This database is now one of the first release.");
    } else {
        println!("There is nothing to update.");
    }
    Ok(())
}

async fn upgrade_files() -> Result<()> {
    let (pool, config, store) = connect().await?;
    ensure!(
        config.recovery_key.is_some(),
        "RAYONNE_RECOVERY_PUBLIC_KEY is not set"
    );
    let _alone = running::alone(&pool).await?;
    // Like the server at its start, which may not have run since the update.
    master_key::verify_known(&pool, &config.master_key).await?;
    crate::migrations::run(&pool).await?;
    master_key::verify(&pool, &store, &config.master_key, true).await?;
    for_each_file(&pool, store, |store, file| store.upgrade(&file.name))
        .await?
        .print("now recoverable")
}

async fn rotate_master_key() -> Result<()> {
    let (pool, config, store) = connect().await?;
    let new = std::env::var("RAYONNE_NEW_MASTER_KEY").context("RAYONNE_NEW_MASTER_KEY")?;
    let new = storage::parse_master_key(&new).context("RAYONNE_NEW_MASTER_KEY")?;
    ensure!(
        new != config.master_key,
        "the new master key is the old one"
    );
    let _alone = running::alone(&pool).await?;
    master_key::verify_former(&pool, &store, &config.master_key).await?;
    ensure!(
        master_key::is_one_of(&pool, &[&config.master_key, &new]).await?,
        "RAYONNE_MASTER_KEY is not the key of this database and of its files. Nothing was changed"
    );
    let report = rotate(&pool, store, &config.master_key, new).await?;
    ensure!(
        report.complete,
        "storage does not answer: the change is not finished. Keep both keys, and run the same \
         command again before starting the server"
    );
    println!("Now set RAYONNE_MASTER_KEY to the new key, then start the server.");
    if !report.failed.is_empty() {
        println!(
            "Some files could not be converted: keep the former key too, which is the only one \
             that opens them. Once they can be read, run the same command again, with both keys."
        );
    }
    report.print("protected with the new key")
}

/// Protects everything with a new key. The server can only start again at the end, with it.
async fn rotate(pool: &PgPool, store: Arc<EncryptedStore>, old: &Key, new: Key) -> Result<Report> {
    crate::migrations::run(pool).await?;
    master_key::begin_change(pool, old, Some(&new)).await?;
    let settings = rotate_settings(pool, old, &new).await?;
    println!("Secret settings protected with the new key: {settings}");
    let accounts = totp_secret::rotate(pool, old, &new).await?;
    println!("Second factors protected with the new key: {accounts}");
    let imports = crate::imports::change_master(pool, old, &new).await?;
    println!("Imports in progress protected with the new key: {imports}");
    print_lost(pool, &new).await?;
    outlines::forget(pool).await?;
    let mut report = for_each_file(pool, store.clone(), move |store, file| {
        store.change_master(&file.name, &new)
    })
    .await?;
    // Files can be missing for good. Storage that does not answer comes back.
    let answers = tokio::task::spawn_blocking(move || {
        let name = store.store(b"rayonne")?;
        store.delete(&name)
    });
    let answers = answers.await?.is_ok();
    report.complete = report.failed.is_empty() || answers;
    if report.complete {
        master_key::end_change(pool, &new).await?;
    }
    Ok(report)
}

async fn recover_files() -> Result<()> {
    let (pool, config, store) = connect().await?;
    eprintln!("Recovery private key, then Ctrl-D:");
    let _alone = running::alone(&pool).await?;
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    let private = Arc::new(RecoveryPrivateKey::parse(&text).context("recovery private key")?);
    drop(text);
    println!("Recovery key {}", private.public().id());
    print_lost(&pool, &config.master_key).await?;
    let report = recover(&pool, store, &config.master_key, private).await?;
    report.print("recovered")
}

/// Tells which secrets were only protected with a key that is lost.
async fn print_lost(pool: &PgPool, master: &Key) -> Result<()> {
    let lost = lost_settings(pool, master).await?;
    if !lost.is_empty() {
        println!(
            "These settings cannot be recovered, enter them again in the administration: {}",
            lost.join(", ")
        );
    }
    let lost = totp_secret::lost(pool, master).await?;
    if !lost.is_empty() {
        println!(
            "The authenticator apps of these accounts no longer work, see docs/encryption.md: {}",
            lost.join(", ")
        );
    }
    Ok(())
}

/// Protects the files with the key of this store. The server can only start again with it.
async fn recover(
    pool: &PgPool,
    store: Arc<EncryptedStore>,
    new: &Key,
    private: Arc<RecoveryPrivateKey>,
) -> Result<Report> {
    crate::migrations::run(pool).await?;
    let interrupted = master_key::is_changing(pool).await?;
    let is_known = master_key::is_one_of(pool, &[new]).await?;
    if !is_known {
        master_key::begin_change(pool, new, None).await?;
    }
    outlines::forget(pool).await?;
    let mut report = for_each_file(pool, store.clone(), move |store, file| {
        store.recover(&file.name, &private, file.sha256.as_deref())
    })
    .await?;
    report.complete = report.has_done();
    if interrupted && report.changed == 0 {
        // Files that are already done do not tell that the others are: they can need the
        // other key of the change that was interrupted.
        let failed = report.failed.clone();
        report.complete = tokio::task::spawn_blocking(move || {
            !failed.iter().any(|name| store.opens(name).is_ok())
        })
        .await?;
    }
    if report.complete {
        master_key::end_change(pool, new).await?;
    } else if !is_known && !interrupted {
        // Such as with the private key of someone else.
        master_key::give_up_change(pool).await?;
    }
    Ok(report)
}

struct File {
    name: String,
    sha256: Option<String>,
}

#[derive(Debug, Default, PartialEq)]
struct Report {
    changed: usize,
    skipped: usize,
    failed: Vec<String>,
    /// The server can start with the key that was given.
    complete: bool,
}

impl Report {
    /// Whether some files are as they should be, or there was nothing to do.
    fn has_done(&self) -> bool {
        self.changed + self.skipped > 0 || self.failed.is_empty()
    }

    fn print(self, done: &str) -> Result<()> {
        println!("Files {done}: {}", self.changed);
        println!("Files already done: {}", self.skipped);
        ensure!(
            self.failed.is_empty(),
            "{} files failed and were left as they were",
            self.failed.len()
        );
        Ok(())
    }
}

/// Applies `work` to all files known to the database, trash included. A file
/// that fails does not stop the others, and is tried once more at the end.
async fn for_each_file(
    pool: &PgPool,
    store: Arc<EncryptedStore>,
    work: impl Fn(&EncryptedStore, &File) -> Result<bool> + Send + 'static,
) -> Result<Report> {
    let files: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT object_key, sha256 FROM book_formats WHERE object_key IS NOT NULL \
         UNION ALL \
         SELECT cover_object_key, NULL FROM books WHERE cover_object_key IS NOT NULL \
         UNION ALL \
         SELECT previous_cover_key, NULL FROM books WHERE previous_cover_key IS NOT NULL \
         UNION ALL \
         SELECT object_key, NULL FROM scan_copies WHERE object_key IS NOT NULL \
         UNION ALL \
         SELECT object_key, NULL FROM reading_copies WHERE object_key IS NOT NULL \
         UNION ALL \
         SELECT catalogue_key, NULL FROM imports \
         WHERE catalogue_key IS NOT NULL AND books_total IS NOT NULL \
         UNION ALL \
         SELECT f->>'key', f->>'sha256' FROM imports, jsonb_array_elements(current->'files') f \
         WHERE (f->>'stored')::boolean",
    )
    .fetch_all(pool)
    .await?;
    let report = tokio::task::spawn_blocking(move || {
        let mut report = Report::default();
        let files = files
            .into_iter()
            .map(|(name, sha256)| File { name, sha256 });
        let mut todo: Vec<File> = files.collect();
        for last in [false, true] {
            for file in std::mem::take(&mut todo) {
                match work(&store, &file) {
                    Ok(true) => report.changed += 1,
                    Ok(false) => report.skipped += 1,
                    Err(_) if !last => todo.push(file),
                    Err(e) => {
                        eprintln!("{}: {e:#}", file.name);
                        report.failed.push(file.name);
                    }
                }
            }
        }
        report
    });
    Ok(report.await?)
}

async fn secret_settings(pool: &PgPool) -> Result<Vec<(String, Vec<u8>)>> {
    Ok(sqlx::query_as(
        "SELECT key, value_enc FROM app_settings WHERE value_enc IS NOT NULL ORDER BY key",
    )
    .fetch_all(pool)
    .await?)
}

/// Encrypts the secret settings with the new key, all of them or none. Those that neither key
/// opens were lost before, and stay as they are.
async fn rotate_settings(pool: &PgPool, old: &Key, new: &Key) -> Result<usize> {
    let mut changed = 0;
    let mut tx = pool.begin().await?;
    for (name, sealed) in secret_settings(pool).await? {
        if storage::decrypt_value(new, &sealed).is_ok() {
            continue;
        }
        let Ok(value) = storage::decrypt_value(old, &sealed) else {
            continue;
        };
        sqlx::query("UPDATE app_settings SET value_enc = $2 WHERE key = $1")
            .bind(&name)
            .bind(storage::encrypt_value(new, &value)?)
            .execute(&mut *tx)
            .await?;
        changed += 1;
    }
    tx.commit().await?;
    Ok(changed)
}

/// Names of the secret settings this master key cannot read.
async fn lost_settings(pool: &PgPool, master: &Key) -> Result<Vec<String>> {
    Ok(secret_settings(pool)
        .await?
        .into_iter()
        .filter(|(_, sealed)| storage::decrypt_value(master, sealed).is_err())
        .map(|(name, _)| name)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use crate::storage::LocalStore;
    use crate::test_support::{TestApp, MASTER_KEY};

    const NEW_KEY: Key = [8; 32];

    fn store(app: &TestApp, master: Key, recovery: &RecoveryPrivateKey) -> Arc<EncryptedStore> {
        let backend = Box::new(LocalStore::new(&app.dir).unwrap());
        Arc::new(EncryptedStore::new(
            backend,
            master,
            Some(recovery.public()),
        ))
    }

    async fn names(app: &TestApp) -> Vec<String> {
        sqlx::query_scalar("SELECT object_key FROM book_formats ORDER BY format")
            .fetch_all(&app.pool)
            .await
            .unwrap()
    }

    fn counts(report: &Report) -> (usize, usize, usize) {
        (report.changed, report.skipped, report.failed.len())
    }

    /// A book stored in version 1 and one stored with the recovery key.
    async fn two_versions(pool: PgPool, recovery: &RecoveryPrivateKey) -> TestApp {
        let app = TestApp::new(pool.clone());
        let library = app.library().await;
        app.book(library, "A", b"old").await;
        app.book(library, "B", b"new").await;
        let key = store(&app, MASTER_KEY, recovery).store(b"new").unwrap();
        sqlx::query("UPDATE book_formats SET object_key = $1 WHERE format = 'B'")
            .bind(key)
            .execute(&pool)
            .await
            .unwrap();
        app
    }

    async fn upgrade(app: &TestApp, store: Arc<EncryptedStore>) -> Report {
        for_each_file(&app.pool, store, |s, f| s.upgrade(&f.name))
            .await
            .unwrap()
    }

    async fn recovered(
        app: &TestApp,
        store: Arc<EncryptedStore>,
        key: &RecoveryPrivateKey,
    ) -> Report {
        let key = RecoveryPrivateKey::parse(&key.encode()).unwrap();
        for_each_file(&app.pool, store, move |s, f| {
            s.recover(&f.name, &key, f.sha256.as_deref())
        })
        .await
        .unwrap()
    }

    #[sqlx::test]
    async fn files_are_recovered_without_the_master_key(pool: PgPool) {
        let recovery = RecoveryPrivateKey::generate();
        let app = two_versions(pool, &recovery).await;
        let files = names(&app).await;

        // Before the upgrade, the older file is lost with the master key.
        let rescue = store(&app, NEW_KEY, &recovery);
        let stranger = RecoveryPrivateKey::generate();
        let report = recovered(&app, rescue.clone(), &stranger).await;
        assert_eq!(counts(&report), (0, 0, 2));

        let server = store(&app, MASTER_KEY, &recovery);
        assert_eq!(counts(&upgrade(&app, server.clone()).await), (1, 1, 0));
        assert_eq!(counts(&upgrade(&app, server.clone()).await), (0, 2, 0));
        assert_eq!(server.load(&files[0]).unwrap(), b"old");

        assert!(rescue.load(&files[0]).is_err());
        let report = recovered(&app, rescue.clone(), &recovery).await;
        assert_eq!(counts(&report), (2, 0, 0));
        assert_eq!(rescue.load(&files[0]).unwrap(), b"old");
        assert_eq!(rescue.load(&files[1]).unwrap(), b"new");
        let report = recovered(&app, rescue, &recovery).await;
        assert_eq!(counts(&report), (0, 2, 0));
    }

    #[sqlx::test]
    async fn a_file_made_with_the_public_key_is_not_recovered(pool: PgPool) {
        let recovery = RecoveryPrivateKey::generate();
        let app = two_versions(pool, &recovery).await;
        let files = names(&app).await;
        sqlx::query("UPDATE book_formats SET sha256 = repeat('0', 64)")
            .execute(&app.pool)
            .await
            .unwrap();
        let before = std::fs::read(app.dir.join(&files[1])).unwrap();
        let report = recovered(&app, store(&app, NEW_KEY, &recovery), &recovery).await;
        assert_eq!(counts(&report), (0, 0, 2));
        assert_eq!(std::fs::read(app.dir.join(&files[1])).unwrap(), before);
    }

    #[sqlx::test]
    async fn another_recovery_key_can_replace_the_first(pool: PgPool) {
        let (first, second) = (
            RecoveryPrivateKey::generate(),
            RecoveryPrivateKey::generate(),
        );
        let app = two_versions(pool, &first).await;
        let server = store(&app, MASTER_KEY, &second);
        assert_eq!(counts(&upgrade(&app, server).await), (2, 0, 0));
        let rescue = store(&app, NEW_KEY, &second);
        let report = recovered(&app, rescue.clone(), &first).await;
        assert_eq!(counts(&report), (0, 0, 2));
        let report = recovered(&app, rescue, &second).await;
        assert_eq!(counts(&report), (2, 0, 0));
    }

    #[sqlx::test]
    async fn the_master_key_can_be_changed(pool: PgPool) {
        let recovery = RecoveryPrivateKey::generate();
        let app = two_versions(pool, &recovery).await;
        let files = names(&app).await;
        let settings = Settings::new(app.pool.clone(), MASTER_KEY);
        settings.set_secret("smtp", Some("hush")).await.unwrap();
        // One file is already done, as after an interruption; one is missing.
        let old = store(&app, MASTER_KEY, &recovery);
        assert!(old.change_master(&files[0], &NEW_KEY).unwrap());
        let library = app.library().await;
        app.book(library, "C", b"missing").await;
        old.delete(&names(&app).await[2]).unwrap();

        assert_eq!(lost_settings(&app.pool, &NEW_KEY).await.unwrap(), ["smtp"]);
        let rotate = || rotate_settings(&app.pool, &MASTER_KEY, &NEW_KEY);
        assert_eq!(rotate().await.unwrap(), 1);
        assert_eq!(rotate().await.unwrap(), 0);
        let report = for_each_file(&app.pool, old.clone(), |s, f| {
            s.change_master(&f.name, &NEW_KEY)
        })
        .await
        .unwrap();
        assert_eq!(counts(&report), (1, 1, 1));

        let new = store(&app, NEW_KEY, &recovery);
        assert_eq!(new.load(&files[0]).unwrap(), b"old");
        assert_eq!(new.load(&files[1]).unwrap(), b"new");
        assert!(old.load(&files[1]).is_err());
        let settings = Settings::new(app.pool.clone(), NEW_KEY);
        let secret = settings.get_secret("smtp").await.unwrap();
        assert_eq!(secret.as_deref(), Some("hush"));
        // The recovery key still works after the change.
        let report = recovered(&app, store(&app, [1; 32], &recovery), &recovery).await;
        assert_eq!(counts(&report), (1, 0, 2));
    }

    #[sqlx::test]
    async fn the_server_starts_with_the_new_key_only(pool: PgPool) {
        let recovery = RecoveryPrivateKey::generate();
        let app = two_versions(pool.clone(), &recovery).await;
        let starts = async |key: Key| {
            let store = store(&app, key, &recovery);
            master_key::verify(&pool, &store, &key, true).await.is_ok()
        };
        assert!(starts(MASTER_KEY).await);

        // Twice: it can be run again after an interruption.
        for skipped in [0, 2] {
            let old = store(&app, MASTER_KEY, &recovery);
            let report = rotate(&pool, old, &MASTER_KEY, NEW_KEY).await.unwrap();
            assert_eq!(report.skipped, skipped);
            assert!(starts(NEW_KEY).await && !starts(MASTER_KEY).await);
        }

        // This key is lost in turn. Another private key opens nothing.
        let last: Key = [9; 32];
        let upgraded = upgrade(&app, store(&app, NEW_KEY, &recovery)).await;
        assert!(upgraded.failed.is_empty());
        let wrong = Arc::new(RecoveryPrivateKey::generate());
        let rescued = store(&app, last, &recovery);
        let report = recover(&pool, rescued.clone(), &last, wrong).await.unwrap();
        assert_eq!(counts(&report), (0, 0, 2));
        assert!(starts(NEW_KEY).await && !starts(last).await);
        let right = Arc::new(RecoveryPrivateKey::parse(&recovery.encode()).unwrap());
        let report = recover(&pool, rescued, &last, right).await.unwrap();
        assert_eq!(counts(&report), (2, 0, 0));
        assert!(starts(last).await && !starts(NEW_KEY).await);
    }

    #[sqlx::test]
    async fn secrets_lost_before_do_not_stop_a_change(pool: PgPool) {
        let recovery = RecoveryPrivateKey::generate();
        let app = two_versions(pool.clone(), &recovery).await;
        // Left from a key that was lost.
        let former = Settings::new(pool.clone(), [9; 32]);
        former.set_secret("captcha", Some("lost")).await.unwrap();
        let settings = Settings::new(pool.clone(), MASTER_KEY);
        settings.set_secret("smtp", Some("hush")).await.unwrap();
        let old = store(&app, MASTER_KEY, &recovery);
        // One file is missing for good too.
        old.delete(&names(&app).await[1]).unwrap();
        let report = rotate(&pool, old, &MASTER_KEY, NEW_KEY).await.unwrap();
        assert_eq!(counts(&report), (1, 0, 1));
        assert!(report.complete);
        let new = store(&app, NEW_KEY, &recovery);
        master_key::verify(&pool, &new, &NEW_KEY, true)
            .await
            .unwrap();
        assert_eq!(lost_settings(&pool, &NEW_KEY).await.unwrap(), ["captcha"]);
    }

    #[sqlx::test]
    async fn an_interrupted_change_is_not_forgotten(pool: PgPool) {
        let recovery = RecoveryPrivateKey::generate();
        let app = two_versions(pool.clone(), &recovery).await;
        let files = names(&app).await;
        let old = store(&app, MASTER_KEY, &recovery);
        assert!(upgrade(&app, old.clone()).await.failed.is_empty());
        master_key::verify(&pool, &old, &MASTER_KEY, true)
            .await
            .unwrap();
        master_key::begin_change(&pool, &MASTER_KEY, None)
            .await
            .unwrap();
        old.change_master(&files[0], &NEW_KEY).unwrap();
        // With the private key of someone else, whatever the master key.
        for key in [MASTER_KEY, NEW_KEY, [9; 32]] {
            let wrong = Arc::new(RecoveryPrivateKey::generate());
            let report = recover(&pool, store(&app, key, &recovery), &key, wrong).await;
            assert!(!report.unwrap().complete);
            assert!(master_key::is_changing(&pool).await.unwrap());
        }
        let right = Arc::new(RecoveryPrivateKey::parse(&recovery.encode()).unwrap());
        let report = recover(&pool, old.clone(), &MASTER_KEY, right)
            .await
            .unwrap();
        assert_eq!(counts(&report), (1, 1, 0));
        master_key::verify(&pool, &old, &MASTER_KEY, true)
            .await
            .unwrap();
    }
}
