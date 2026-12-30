//! Changes of the database, applied when the server starts.
//!
//! `sqlx` stores the checksum of each migration, and refuses to start when one is no
//! longer the same. The first migration stands for the 50 that made the database
//! until the first release, and for what came last: `rayonne update-migrations` gives a database
//! that applied all of them the same tables and the same history. The next ones follow at start.

use anyhow::{bail, ensure, Result};
use sqlx::migrate::Migrator;
use sqlx::{PgConnection, PgPool};

static MIGRATIONS: Migrator = sqlx::migrate!("./migrations");

/// The version of each migration before the first release, and its SHA-384.
const FORMER: &str = include_str!("former_migrations.txt");
/// What they lack.
const CHANGES: &str = include_str!("former_changes.sql");

/// Applies the migrations, which are part of the program.
pub async fn run(pool: &PgPool) -> Result<()> {
    if created(pool).await? && !is_current(&mut *pool.acquire().await?).await? {
        bail!("this database is older than the first release: see docs/deployment.md");
    }
    MIGRATIONS.run(pool).await?;
    Ok(())
}

/// Updates a database that applied all the former migrations, and its history. Changes nothing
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
    sqlx::raw_sql(CHANGES).execute(&mut *tx).await?;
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

    /// The columns, constraints, indexes and triggers of all tables, then the functions, the
    /// lists of values and the sequences. Those of extensions are left out.
    async fn tables(pool: &PgPool) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT concat_ws(' ', table_name, column_name, data_type, \
             is_nullable, column_default) FROM information_schema.columns \
             WHERE table_schema = 'public' \
             UNION ALL SELECT concat_ws(' ', conrelid::regclass, conname, \
             pg_get_constraintdef(oid)) FROM pg_constraint \
             WHERE connamespace = 'public'::regnamespace \
             UNION ALL SELECT indexdef FROM pg_indexes WHERE schemaname = 'public' \
             UNION ALL SELECT pg_get_triggerdef(oid) FROM pg_trigger WHERE NOT tgisinternal \
             UNION ALL SELECT pg_get_functiondef(oid) FROM pg_proc p \
             WHERE pronamespace = 'public'::regnamespace AND prokind IN ('f', 'p') \
             AND NOT EXISTS (SELECT FROM pg_depend d WHERE d.objid = p.oid AND d.deptype = 'e') \
             UNION ALL SELECT concat_ws(' ', enumtypid::regtype, enumsortorder, enumlabel) \
             FROM pg_enum \
             UNION ALL SELECT concat_ws(' ', sequencename, data_type, start_value, increment_by) \
             FROM pg_sequences WHERE schemaname = 'public' \
             ORDER BY 1",
        )
        .fetch_all(pool)
        .await
        .unwrap()
    }

    /// The tables and the history of a database made by the former migrations.
    async fn make_former(pool: &PgPool) {
        sqlx::raw_sql(
            "ALTER TABLE imports DROP COLUMN IF EXISTS catalogue_tries; \
             ALTER TABLE book_formats DROP COLUMN IF EXISTS index_key, \
             DROP COLUMN IF EXISTS index_tries, DROP COLUMN IF EXISTS pages_try_key, \
             DROP COLUMN IF EXISTS pages_tries; \
             ALTER TABLE invitations DROP COLUMN IF EXISTS invited_by; \
             DROP TABLE IF EXISTS password_links, master_key_check; \
             DROP INDEX IF EXISTS sessions_expires_at_idx; \
             DROP FUNCTION IF EXISTS book_search_parts_changed, book_parts_changed CASCADE; \
             DROP INDEX IF EXISTS import_problems_book_id_idx; \
             DO $$ DECLARE part text; BEGIN \
               FOREACH part IN ARRAY ARRAY['book_authors', 'book_tags', 'book_languages', \
                                           'book_roles', 'book_identifiers', \
                                           'custom_column_values'] LOOP \
                 EXECUTE format('CREATE OR REPLACE TRIGGER book_changes AFTER INSERT OR UPDATE \
                   OR DELETE ON %I FOR EACH ROW EXECUTE FUNCTION part_of_book_changed()', part); \
                 CONTINUE WHEN part NOT IN ('book_authors', 'book_tags', 'book_languages'); \
                 EXECUTE format('CREATE OR REPLACE TRIGGER book_search AFTER INSERT OR UPDATE \
                   OR DELETE ON %I FOR EACH ROW EXECUTE FUNCTION book_search_changed()', part); \
               END LOOP; END $$; \
             DELETE FROM _sqlx_migrations",
        )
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

    /// A database of the first release.
    async fn make_first(pool: &PgPool) {
        let first = Migrator {
            migrations: vec![first().clone()].into(),
            ..Migrator::DEFAULT
        };
        first.run(pool).await.unwrap();
    }

    #[sqlx::test(migrations = false)]
    async fn a_database_older_than_the_first_release_is_updated(pool: PgPool) {
        make_first(&pool).await;
        let (current, expected) = (history(&pool).await, tables(&pool).await);
        make_former(&pool).await;
        assert_eq!(history(&pool).await.len(), 50);
        assert_ne!(tables(&pool).await, expected);
        let refused = run(&pool).await.unwrap_err().to_string();
        assert!(refused.contains("docs/deployment.md"), "{refused}");

        // The ISBN of a book was in one place or the other.
        sqlx::raw_sql(
            "WITH l AS (INSERT INTO libraries (name) VALUES ('Test') RETURNING id), \
             b AS (INSERT INTO books (library_id, title, isbn) SELECT id, t, i FROM l, \
               (VALUES ('one', '978-1'), ('other', ''), ('none', NULL), \
               ('long', (SELECT string_agg(md5(n::text), '') FROM generate_series(1, 1000) n))) AS new (t, i) \
               RETURNING id, title) \
             INSERT INTO book_identifiers (book_id, type, val) \
             SELECT id, 'isbn', '978-2' FROM b WHERE title = 'other'",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert!(update_history(&pool).await.unwrap());
        assert_eq!(history(&pool).await, current);
        assert_eq!(tables(&pool).await, expected);
        // The migrations since then follow.
        run(&pool).await.unwrap();
        let current = history(&pool).await;
        assert_eq!(current.len(), MIGRATIONS.iter().count());
        let isbns: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT title, isbn, val FROM books LEFT JOIN book_identifiers ON book_id = id \
             ORDER BY title",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        let both = |title: &str, isbn: &str| (title.into(), Some(isbn.into()), Some(isbn.into()));
        let none = ("none".into(), None, None);
        let long = isbns[0].1.clone().unwrap();
        assert_eq!(long.len(), 100);
        let expected = [
            both("long", &long),
            none,
            both("one", "978-1"),
            both("other", "978-2"),
        ];
        assert_eq!(isbns, expected);
        // Once more does no harm.
        assert!(!update_history(&pool).await.unwrap());
        assert_eq!(history(&pool).await, current);
    }

    #[sqlx::test(migrations = false)]
    async fn a_database_of_the_first_release_keeps_its_data(pool: PgPool) {
        make_first(&pool).await;
        sqlx::raw_sql(
            "INSERT INTO libraries (name) VALUES ('Test'); \
             INSERT INTO books (library_id, title) SELECT id, 'one' FROM libraries; \
             INSERT INTO book_formats (book_id, format, original_name) \
             SELECT id, 'EPUB', 'one.epub' FROM books; \
             INSERT INTO book_embeddings (book_id, embedding) \
             SELECT id, array_fill(1, ARRAY[1024])::halfvec FROM books; \
             INSERT INTO distinct_names SELECT id, 'authors', '{a,b}' FROM libraries; \
             INSERT INTO master_key_check (proof) VALUES ('\\x01')",
        )
        .execute(&pool)
        .await
        .unwrap();
        run(&pool).await.unwrap();
        let kept: (String, i16, bool, Vec<String>, Vec<u8>) = sqlx::query_as(
            "SELECT original_name, cover_tries, embedding IS NOT NULL AND error IS NULL, names, \
             proof FROM book_formats JOIN book_embeddings USING (book_id), distinct_names, \
             master_key_check WHERE cover_key IS NULL AND new_proof IS NULL",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let names = vec!["a".to_string(), "b".to_string()];
        assert_eq!(kept, ("one.epub".into(), 0, true, names, vec![1]));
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
