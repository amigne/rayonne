//! Changes of the database, applied when the server starts.
//!
//! `sqlx` stores the checksum of each migration, and refuses to start when one is no
//! longer the same. The comments of the first ones were translated into English before
//! the first release: `rayonne update-migrations` corrects the checksums of databases
//! created before that.

use anyhow::{bail, ensure, Context, Result};
use sqlx::migrate::Migrator;
use sqlx::PgPool;

static MIGRATIONS: Migrator = sqlx::migrate!("./migrations");

/// SHA-384 of the migrations before their comments were translated. Their statements
/// are the same. Never add one whose statements changed.
const TRANSLATED: [(i64, &str); 11] = [
    (1, "790510a725cee54a5f45f9d0fa94d530441b6152bf7fbffd30f6d54e513d40b97938a86e0d281801e94bd8dbafcd4fb9"),
    (2, "6ed32031f301aad8af4fb4fd18b0f6d036c09c6a8b45fd4021d7141fcf88a9136ddfc4f4ab47ccb98f0c186637c53406"),
    (3, "871a3068095fd95e2e974ad6120da5d30f04ced56c1036573b64b54323bfdc91ca7e7e180b55869a3981a20bc7e784e7"),
    (4, "8ae7afdf639f32f9f064fef55c26faf06a34c15601a84b1694b52ef4e5431fd730e6b7f0af67b9b31fd19f9a6d9860c1"),
    (5, "8fb20f1c4da5243c6dc47901d6637d241a389ba8dc3bc1fc68be3e98e4c9e28283072af4899534902562aa60b148f9c6"),
    (6, "df69aee166b070cd751c1cdff703cadc10c67074de01b5a35d80d71ed48e05a8ea742bc3889f2538bb62a5d1a4c7da72"),
    (7, "8d743e9bc7c18913afc00f45751964716791d72d72f480a24bdfbbcf675bf486958408198dee74de2de19343e8bd7c16"),
    (8, "1de1a9dd6fcb7c61044205168a51a828b8f97ee5202d1d4f5a9557999a3e0944cb6aaebd63a0b71a72d6924d5825488b"),
    (9, "8496fee3a59a5ec1eca4dbb8573951636bea58cfe8726e423615cc1e32029fcb6a2f8c1a576bf13e0e4c213b2b49cb4a"),
    (10, "4ef162c921fe8cd1d287a51345bf43ef0b5c9e0840ac8860143c10747761c9f8717cdb3268454a40f4cc04fb3d532153"),
    (11, "85eaeaf630f1e4afba35275868187399ab5b080dc4d93498f9203a21ead979899303016e2af3a9e1b7b7c0db73c05a16"),
];

/// Applies the migrations, which are part of the program.
pub async fn run(pool: &PgPool) -> Result<()> {
    if created(pool).await? && !outdated(&mut *pool.acquire().await?).await?.is_empty() {
        bail!(
            "this database is older than the translation of the migrations: see docs/deployment.md"
        );
    }
    MIGRATIONS.run(pool).await?;
    Ok(())
}

/// Corrects the checksums of the translated migrations. Changes nothing if a migration
/// is not one that the program knows.
pub async fn update_checksums(pool: &PgPool) -> Result<usize> {
    ensure!(created(pool).await?, "this database is empty");
    let mut tx = pool.begin().await?;
    sqlx::query("LOCK TABLE _sqlx_migrations IN EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await?;
    let outdated = outdated(&mut tx).await?;
    for (version, checksum) in &outdated {
        sqlx::query("UPDATE _sqlx_migrations SET checksum = $2 WHERE version = $1")
            .bind(version)
            .bind(checksum)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(outdated.len())
}

async fn created(pool: &PgPool) -> Result<bool> {
    let table = "SELECT to_regclass('_sqlx_migrations') IS NOT NULL";
    Ok(sqlx::query_scalar(table).fetch_one(pool).await?)
}

/// Translated migrations that the database knows by their former checksum, with the
/// current one. Fails if another migration differs.
async fn outdated(db: &mut sqlx::PgConnection) -> Result<Vec<(i64, Vec<u8>)>> {
    let applied: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations ORDER BY version")
            .fetch_all(db)
            .await?;
    let mut outdated = Vec::new();
    for (version, checksum) in applied {
        let current = MIGRATIONS
            .iter()
            .find(|migration| migration.version == version)
            .with_context(|| format!("migration {version} is unknown: is Rayonne too old?"))?;
        if *current.checksum == *checksum {
            continue;
        }
        let known = (version, hex::encode(checksum));
        ensure!(
            TRANSLATED
                .iter()
                .any(|(v, c)| (*v, *c) == (known.0, &known.1)),
            "migration {version} is not the one that was applied to this database"
        );
        outdated.push((version, current.checksum.to_vec()));
    }
    Ok(outdated)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn set(pool: &PgPool, version: i64, checksum: &str) {
        let done = sqlx::query("UPDATE _sqlx_migrations SET checksum = $2 WHERE version = $1")
            .bind(version)
            .bind(hex::decode(checksum).unwrap())
            .execute(pool)
            .await
            .unwrap();
        assert_eq!(done.rows_affected(), 1);
    }

    async fn checksums(pool: &PgPool) -> Vec<Vec<u8>> {
        sqlx::query_scalar("SELECT checksum FROM _sqlx_migrations ORDER BY version")
            .fetch_all(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_database_older_than_the_translation_is_updated(pool: PgPool) {
        let current = checksums(&pool).await;
        for (version, checksum) in TRANSLATED {
            set(&pool, version, checksum).await;
        }
        let refused = run(&pool).await.unwrap_err().to_string();
        assert!(refused.contains("docs/deployment.md"), "{refused}");

        assert_eq!(update_checksums(&pool).await.unwrap(), TRANSLATED.len());
        assert_eq!(checksums(&pool).await, current);
        run(&pool).await.unwrap();
        // Once more does no harm.
        assert_eq!(update_checksums(&pool).await.unwrap(), 0);
        assert_eq!(checksums(&pool).await, current);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_migration_that_differs_is_refused(pool: PgPool) {
        set(&pool, 1, TRANSLATED[0].1).await;
        // The former checksum of another migration is not good either.
        for wrong in ["00", TRANSLATED[0].1] {
            set(&pool, 2, wrong).await;
            let before = checksums(&pool).await;
            let refused = update_checksums(&pool).await.unwrap_err().to_string();
            assert!(refused.contains("migration 2"), "{refused}");
            assert_eq!(checksums(&pool).await, before);
            assert!(run(&pool).await.is_err());
        }
    }

    #[sqlx::test(migrations = false)]
    async fn an_empty_database_only_needs_to_start(pool: PgPool) {
        assert!(update_checksums(&pool).await.is_err());
        run(&pool).await.unwrap();
        assert_eq!(update_checksums(&pool).await.unwrap(), 0);
    }
}
