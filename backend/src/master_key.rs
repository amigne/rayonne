//! Tells whether the master key is that of the data, so that nothing is ever encrypted with
//! another one by mistake. The format is in `docs/encryption.md`.

use std::sync::Arc;

use anyhow::{bail, ensure, Result};
use sqlx::PgPool;

use crate::auth::totp_secret;
use crate::sealed::{self, Key};
use crate::storage::{self, EncryptedStore};

const LABEL: &[u8] = b"rayonne master key check v1";
const VALUE: &[u8] = b"rayonne";
/// Files to try when nothing tells yet which key is the right one.
const SAMPLE: i64 = 20;

const WRONG: &str = "RAYONNE_MASTER_KEY is not the key of this database and of its files. \
     Nothing was started, and nothing was changed. Set the key that was used until now. \
     If it is lost, see docs/encryption.md";
const CHANGING: &str = "a change of the master key was interrupted: some files need the former \
     key, and others the new one. Run the same command again, then start the server. \
     See docs/encryption.md";
const OTHER_CHANGE: &str = "an interrupted change of the master key went to another new key, \
     which some files need now. Set RAYONNE_NEW_MASTER_KEY to that one. Nothing was changed. \
     See docs/encryption.md";

#[derive(sqlx::FromRow)]
struct Check {
    proof: Vec<u8>,
    changing: bool,
    /// Where an interrupted change goes. Null if it began before this was written.
    new_proof: Option<Vec<u8>>,
}

impl Check {
    async fn read(pool: &PgPool) -> Result<Option<Self>> {
        // The last column is not there before the migrations.
        let sql = "SELECT proof, changing, \
                   decode(substr(to_jsonb(c)->>'new_proof', 3), 'hex') AS new_proof \
                   FROM master_key_check c";
        Ok(sqlx::query_as(sql).fetch_optional(pool).await?)
    }

    fn is_for(&self, master: &Key) -> bool {
        sealed::open_value(master, LABEL, &self.proof).is_ok()
    }

    /// Whether the server can start with this key.
    fn accept(&self, master: &Key) -> Result<()> {
        ensure!(!self.changing, CHANGING);
        ensure!(self.is_for(master), WRONG);
        Ok(())
    }
}

/// Before new migrations: refuses a key that is known to be wrong, so that nothing changes.
pub async fn verify_known(pool: &PgPool, master: &Key) -> Result<()> {
    let table = "SELECT to_regclass('master_key_check') IS NOT NULL";
    if !sqlx::query_scalar::<_, bool>(table).fetch_one(pool).await? {
        return Ok(());
    }
    let known = Check::read(pool).await?;
    known.map_or(Ok(()), |check| check.accept(master))
}

/// Refuses another key than that of the data. `keep` remembers this one from now on, if
/// nothing told yet which one it is.
pub async fn verify(
    pool: &PgPool,
    store: &Arc<EncryptedStore>,
    master: &Key,
    keep: bool,
) -> Result<()> {
    if Check::read(pool).await?.is_none() {
        match opens(pool, store, master).await? {
            Some(false) => bail!(WRONG),
            None => {
                tracing::warn!("storage does not answer: the master key could not be checked");
                return Ok(());
            }
            Some(true) if !keep => return Ok(()),
            Some(true) => {
                // The server and the worker can start together.
                sqlx::query(
                    "INSERT INTO master_key_check (proof) VALUES ($1) ON CONFLICT DO NOTHING",
                )
                .bind(sealed::seal_value(master, LABEL, VALUE)?)
                .execute(pool)
                .await?;
            }
        }
    }
    let check = Check::read(pool).await?;
    check.map_or(Ok(()), |check| check.accept(master))
}

/// Refuses to change a key that is not that of the data, even if nothing told yet which one
/// it is.
pub async fn verify_former(pool: &PgPool, store: &Arc<EncryptedStore>, master: &Key) -> Result<()> {
    if Check::read(pool).await?.is_none() {
        verify(pool, store, master, true).await?;
        ensure!(
            Check::read(pool).await?.is_some(),
            "storage does not answer: the master key cannot be checked. Nothing was changed"
        );
    }
    Ok(())
}

/// Whether this key opens what is encrypted so far. None if nothing could be tried.
async fn opens(pool: &PgPool, store: &Arc<EncryptedStore>, master: &Key) -> Result<Option<bool>> {
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT object_key FROM book_formats WHERE object_key IS NOT NULL \
         ORDER BY random() LIMIT $1",
    )
    .bind(SAMPLE)
    .fetch_all(pool)
    .await?;
    let asked = names.len();
    let store = store.clone();
    let tried = tokio::task::spawn_blocking(move || {
        let tried = names.iter().filter_map(|name| store.opens(name).ok());
        tried.collect::<Vec<bool>>()
    })
    .await?;
    if !tried.is_empty() {
        // Some may have been stored with a wrong key before this check existed.
        let right = tried.iter().filter(|opened| **opened).count();
        return Ok(Some(right * 2 > tried.len()));
    }
    let mut secrets = Vec::new();
    let settings: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT value_enc FROM app_settings WHERE value_enc IS NOT NULL")
            .fetch_all(pool)
            .await?;
    secrets.extend(
        settings
            .iter()
            .map(|sealed| storage::decrypt_value(master, sealed).is_ok()),
    );
    let (all, lost) = totp_secret::readable(pool, master).await?;
    secrets.extend((0..all).map(|n| n >= lost));
    // After a recovery, what was entered again opens, and not the rest.
    if secrets.iter().any(|opened| *opened) {
        return Ok(Some(true));
    }
    if !secrets.is_empty() {
        return Ok(Some(false));
    }
    Ok((asked == 0).then_some(true))
}

/// Whether a command that protects everything with another key was interrupted.
pub async fn is_changing(pool: &PgPool) -> Result<bool> {
    Ok(Check::read(pool).await?.is_some_and(|check| check.changing))
}

/// Before a command protects everything with another key: neither key can start the server
/// until it is done. A change that starts again must go to the same `new` key.
pub async fn begin_change(pool: &PgPool, former: &Key, new: Option<&Key>) -> Result<()> {
    let check = Check::read(pool).await?.filter(|check| check.changing);
    if let (Some(new), Some(proof)) = (new, check.and_then(|check| check.new_proof)) {
        ensure!(sealed::open_value(new, LABEL, &proof).is_ok(), OTHER_CHANGE);
    }
    let new = new.map(|new| sealed::seal_value(new, LABEL, VALUE));
    sqlx::query(
        "INSERT INTO master_key_check (proof, changing, new_proof) VALUES ($1, true, $2) \
         ON CONFLICT (only_row) DO UPDATE SET changing = true, \
         new_proof = COALESCE($2, master_key_check.new_proof)",
    )
    .bind(sealed::seal_value(former, LABEL, VALUE)?)
    .bind(new.transpose()?)
    .execute(pool)
    .await?;
    Ok(())
}

/// Everything is protected with this key.
pub async fn end_change(pool: &PgPool, new: &Key) -> Result<()> {
    sqlx::query(
        "INSERT INTO master_key_check (proof) VALUES ($1) \
         ON CONFLICT (only_row) DO UPDATE SET proof = $1, changing = false, new_proof = NULL",
    )
    .bind(sealed::seal_value(new, LABEL, VALUE)?)
    .execute(pool)
    .await?;
    Ok(())
}

/// Nothing was changed after all.
pub async fn give_up_change(pool: &PgPool) -> Result<()> {
    sqlx::query("UPDATE master_key_check SET changing = false, new_proof = NULL")
        .execute(pool)
        .await?;
    Ok(())
}

/// Whether the data can have one of these keys. A command can be run again when it has
/// already changed the key.
pub async fn is_one_of(pool: &PgPool, keys: &[&Key]) -> Result<bool> {
    let check = Check::read(pool).await?;
    Ok(check.is_none_or(|check| keys.iter().any(|key| check.is_for(key))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use crate::storage::LocalStore;
    use crate::test_support::{TestApp, MASTER_KEY};

    const OTHER: Key = [8; 32];

    fn store(app: &TestApp, key: Key) -> Arc<EncryptedStore> {
        let backend = Box::new(LocalStore::new(&app.dir).unwrap());
        Arc::new(EncryptedStore::new(backend, key, None))
    }

    async fn starts(app: &TestApp, key: Key) -> bool {
        match verify(&app.pool, &store(app, key), &key, true).await {
            Ok(()) => true,
            Err(e) => {
                let told = e.to_string();
                assert!(told == WRONG || told == CHANGING, "{told}");
                false
            }
        }
    }

    async fn is_known(app: &TestApp) -> bool {
        Check::read(&app.pool).await.unwrap().is_some()
    }

    #[sqlx::test]
    async fn the_first_key_of_an_empty_database_is_the_only_one(pool: PgPool) {
        let app = TestApp::new(pool);
        // A key that only lasts until the server stops decides nothing.
        let files = store(&app, OTHER);
        verify(&app.pool, &files, &OTHER, false).await.unwrap();
        assert!(!is_known(&app).await);

        assert!(starts(&app, MASTER_KEY).await && starts(&app, MASTER_KEY).await);
        assert!(!starts(&app, OTHER).await);
        let proof = Check::read(&app.pool).await.unwrap().unwrap().proof;
        assert!(!proof.windows(8).any(|part| part == &MASTER_KEY[..8]));
    }

    #[sqlx::test]
    async fn a_database_from_before_takes_the_key_that_opens_it(pool: PgPool) {
        let app = TestApp::new(pool);
        let settings = Settings::new(app.pool.clone(), MASTER_KEY);
        settings.set_secret("smtp", Some("hush")).await.unwrap();
        assert!(!starts(&app, OTHER).await);
        assert!(!is_known(&app).await);

        // Files count first: after a recovery, the settings are lost.
        let library = app.library().await;
        app.book(library, "PDF", b"1").await;
        let settings = Settings::new(app.pool.clone(), OTHER);
        settings.set_secret("smtp", Some("hush")).await.unwrap();
        assert!(!starts(&app, OTHER).await);
        assert!(!is_known(&app).await);
        assert!(starts(&app, MASTER_KEY).await);
        assert!(is_known(&app).await && !starts(&app, OTHER).await);
    }

    #[sqlx::test(migrations = false)]
    async fn a_wrong_key_is_refused_before_the_migrations(pool: PgPool) {
        // Nothing is there yet.
        verify_known(&pool, &OTHER).await.unwrap();
        crate::migrations::run(&pool).await.unwrap();
        verify_known(&pool, &OTHER).await.unwrap();
        let app = TestApp::new(pool);
        assert!(starts(&app, MASTER_KEY).await);
        // As the first release left it.
        sqlx::query("ALTER TABLE master_key_check DROP COLUMN new_proof")
            .execute(&app.pool)
            .await
            .unwrap();
        verify_known(&app.pool, &MASTER_KEY).await.unwrap();
        let refused = verify_known(&app.pool, &OTHER).await.unwrap_err();
        assert_eq!(refused.to_string(), WRONG);
    }

    #[sqlx::test]
    async fn a_change_goes_on_with_the_same_key(pool: PgPool) {
        let app = TestApp::new(pool);
        assert!(starts(&app, MASTER_KEY).await);
        let begin = |new| begin_change(&app.pool, &MASTER_KEY, Some(new));
        begin(&OTHER).await.unwrap();
        let refused = begin(&[9; 32]).await.unwrap_err();
        assert_eq!(refused.to_string(), OTHER_CHANGE);
        begin(&OTHER).await.unwrap();
        // Once it is over, the next change goes where one wants.
        give_up_change(&app.pool).await.unwrap();
        begin(&[9; 32]).await.unwrap();
    }

    #[sqlx::test]
    async fn storage_out_of_reach_decides_nothing(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        app.book(library, "PDF", b"1").await;
        for file in std::fs::read_dir(&app.dir).unwrap() {
            let file = file.unwrap().path();
            if file.is_file() {
                std::fs::remove_file(file).unwrap();
            }
        }
        assert!(starts(&app, OTHER).await);
        assert!(!is_known(&app).await);
    }

    #[sqlx::test]
    async fn nothing_starts_during_a_change(pool: PgPool) {
        let app = TestApp::new(pool);
        assert!(starts(&app, MASTER_KEY).await);
        begin_change(&app.pool, &MASTER_KEY, None).await.unwrap();
        assert!(!starts(&app, MASTER_KEY).await && !starts(&app, OTHER).await);
        assert!(verify_known(&app.pool, &MASTER_KEY).await.is_err());
        give_up_change(&app.pool).await.unwrap();
        assert!(starts(&app, MASTER_KEY).await);
        begin_change(&app.pool, &MASTER_KEY, None).await.unwrap();
        end_change(&app.pool, &OTHER).await.unwrap();
        assert!(!starts(&app, MASTER_KEY).await && starts(&app, OTHER).await);
        for (keys, expected) in [(&[&MASTER_KEY][..], false), (&[&MASTER_KEY, &OTHER], true)] {
            assert_eq!(is_one_of(&app.pool, keys).await.unwrap(), expected);
        }
    }
}
