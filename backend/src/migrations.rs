//! Changes of the database, applied when the server starts.
//!
//! `sqlx` stores the checksum of each migration, and refuses to start when one is no
//! longer the same. The first release has one migration, which stands for the 50 that made
//! its database until then: `rayonne update-migrations` gives a database that applied all of
//! them the history of the new one.

use anyhow::{bail, ensure, Result};
use sqlx::migrate::Migrator;
use sqlx::{PgConnection, PgPool};

static MIGRATIONS: Migrator = sqlx::migrate!("./migrations");

/// The version of each migration before the first release, and its SHA-384.
const FORMER: &str = include_str!("former_migrations.txt");

/// Applies the migrations, which are part of the program.
pub async fn run(pool: &PgPool) -> Result<()> {
    if created(pool).await? && !is_current(&mut *pool.acquire().await?).await? {
        bail!("this database is older than the first release: see docs/deployment.md");
    }
    MIGRATIONS.run(pool).await?;
    Ok(())
}

/// Replaces the history of a database that applied all the former migrations. Changes nothing
/// if it applied others, or only some. Returns false if there was nothing to do.
pub async fn update_history(pool: &PgPool) -> Result<bool> {
    ensure!(created(pool).await?, "this database is empty");
    let mut tx = pool.begin().await?;
    sqlx::query("LOCK TABLE _sqlx_migrations IN EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await?;
    if is_current(&mut tx).await? {
        return Ok(false);
    }
    let applied: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations WHERE success")
            .fetch_all(&mut *tx)
            .await?;
    for (version, checksum) in former() {
        ensure!(
            applied
                .iter()
                .any(|(v, c)| *v == version && hex::encode(c) == checksum),
            "this database did not apply migration {version} as it was just before the first \
             release: see docs/deployment.md"
        );
    }
    ensure!(
        applied.len() == former().count(),
        "this database applied migrations that are unknown"
    );
    sqlx::query("DELETE FROM _sqlx_migrations")
        .execute(&mut *tx)
        .await?;
    let first = first();
    sqlx::query(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
         VALUES ($1, $2, true, $3, 0)",
    )
    .bind(first.version)
    .bind(&*first.description)
    .bind(&*first.checksum)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

fn first() -> &'static sqlx::migrate::Migration {
    MIGRATIONS.iter().next().expect("there is a migration")
}

fn former() -> impl Iterator<Item = (i64, &'static str)> {
    FORMER.lines().map(|line| {
        let (version, checksum) = line.split_once(' ').expect("a version and a checksum");
        (version.parse().expect("a number"), checksum)
    })
}

async fn created(pool: &PgPool) -> Result<bool> {
    let table = "SELECT to_regclass('_sqlx_migrations') IS NOT NULL";
    Ok(sqlx::query_scalar(table).fetch_one(pool).await?)
}

/// Whether the database started with the migration of the first release, or is still empty.
async fn is_current(db: &mut PgConnection) -> Result<bool> {
    let started: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT checksum FROM _sqlx_migrations ORDER BY version LIMIT 1")
            .fetch_optional(db)
            .await?;
    Ok(started.is_none_or(|checksum| *checksum == *first().checksum))
}

#[cfg(test)]
mod tests {
    use super::*;

    type Row = (i64, String, bool, Vec<u8>);

    async fn history(pool: &PgPool) -> Vec<Row> {
        sqlx::query_as(
            "SELECT version, description, success, checksum FROM _sqlx_migrations ORDER BY version",
        )
        .fetch_all(pool)
        .await
        .unwrap()
    }

    /// The history of a database made by the former migrations: its tables are the same.
    async fn make_former(pool: &PgPool) {
        sqlx::query("DELETE FROM _sqlx_migrations")
            .execute(pool)
            .await
            .unwrap();
        for (version, checksum) in former() {
            sqlx::query("INSERT INTO _sqlx_migrations VALUES ($1, 'former', now(), true, $2, 1)")
                .bind(version)
                .bind(hex::decode(checksum).unwrap())
                .execute(pool)
                .await
                .unwrap();
        }
    }

    #[sqlx::test(migrations = false)]
    async fn a_database_older_than_the_first_release_is_updated(pool: PgPool) {
        MIGRATIONS.run_to(first().version, &pool).await.unwrap();
        let current = history(&pool).await;
        assert_eq!(current.len(), 1);
        make_former(&pool).await;
        assert_eq!(history(&pool).await.len(), 50);
        let refused = run(&pool).await.unwrap_err().to_string();
        assert!(refused.contains("docs/deployment.md"), "{refused}");

        assert!(update_history(&pool).await.unwrap());
        assert_eq!(history(&pool).await, current);
        // Then come those made since.
        run(&pool).await.unwrap();
        let updated = history(&pool).await;
        assert_eq!(updated.len(), MIGRATIONS.iter().count());
        // Once more does no harm.
        assert!(!update_history(&pool).await.unwrap());
        assert_eq!(history(&pool).await, updated);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_database_with_another_history_is_left_as_it_is(pool: PgPool) {
        for change in [
            "DELETE FROM _sqlx_migrations WHERE version = 51",
            "UPDATE _sqlx_migrations SET checksum = '\\x00' WHERE version = 7",
            "UPDATE _sqlx_migrations SET success = false WHERE version = 51",
            "INSERT INTO _sqlx_migrations VALUES (99, 'other', now(), true, '\\x00', 1)",
        ] {
            make_former(&pool).await;
            sqlx::query(change).execute(&pool).await.unwrap();
            let before = history(&pool).await;
            assert!(update_history(&pool).await.is_err(), "{change}");
            assert_eq!(history(&pool).await, before);
            assert!(run(&pool).await.is_err());
        }
    }

    #[sqlx::test(migrations = false)]
    async fn an_empty_database_only_needs_to_start(pool: PgPool) {
        assert!(update_history(&pool).await.is_err());
        run(&pool).await.unwrap();
        assert!(!update_history(&pool).await.unwrap());
        run(&pool).await.unwrap();
    }
}
