//! Names that books share: authors, series, publishers and tags. Finds the same
//! name written in several ways, and merges them.

use std::collections::HashMap;

use futures_util::TryStreamExt;
use sqlx::{PgExecutor, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::audit;
use crate::complete::{self, decide::Field as Written};
use crate::import::upsert_named;
use crate::issues::{self, Among};
use crate::routes::edit::author_sort;
use crate::sources::plain;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Field {
    Authors,
    Series,
    Publishers,
    Tags,
}

impl Field {
    pub const ALL: [Self; 4] = [Self::Authors, Self::Series, Self::Publishers, Self::Tags];

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.name() == name)
    }

    /// Also the name of its table.
    pub fn name(self) -> &'static str {
        match self {
            Self::Authors => "authors",
            Self::Series => "series",
            Self::Publishers => "publishers",
            Self::Tags => "tags",
        }
    }

    /// Joins the names `v` with their books `b`.
    fn join(self) -> &'static str {
        match self {
            Self::Authors => {
                "JOIN book_authors l ON l.author_id = v.id JOIN books b ON b.id = l.book_id"
            }
            Self::Tags => "JOIN book_tags l ON l.tag_id = v.id JOIN books b ON b.id = l.book_id",
            Self::Series => "JOIN books b ON b.series_id = v.id",
            Self::Publishers => "JOIN books b ON b.publisher_id = v.id",
        }
    }

    /// Only ignores case, accents, spaces, punctuation, and whether an author is
    /// written "Last, First".
    pub fn key(self, name: &str) -> String {
        if self == Self::Authors {
            let mut parts = name.split(',');
            if let (Some(last), Some(first), None) = (parts.next(), parts.next(), parts.next()) {
                return plain(&format!("{first} {last}"));
            }
        }
        plain(name)
    }

    /// Ignores more, so that it needs someone to confirm it: the order of the
    /// words of an author, plurals of tags, or words such as "Éditions".
    fn loose_key(self, name: &str) -> String {
        const ARTICLES: [&str; 12] = [
            "le", "la", "les", "l", "the", "a", "an", "der", "die", "das", "el", "los",
        ];
        const SERIES: [&str; 5] = ["serie", "series", "saga", "cycle", "trilogie"];
        const PUBLISHERS: [&str; 14] = [
            "editions",
            "edition",
            "editeur",
            "editeurs",
            "ed",
            "eds",
            "publishing",
            "publishers",
            "publisher",
            "verlag",
            "inc",
            "ltd",
            "llc",
            "gmbh",
        ];
        let words = name.split(|c: char| !c.is_alphanumeric() && !"+#".contains(c));
        let mut words: Vec<String> = words.map(plain).filter(|w| !w.is_empty()).collect();
        let whole = words.concat();
        match self {
            Self::Authors => words.sort(),
            Self::Series => {
                if words
                    .first()
                    .is_some_and(|w| ARTICLES.contains(&w.as_str()))
                {
                    words.remove(0);
                }
                words.retain(|w| !SERIES.contains(&w.as_str()));
            }
            Self::Publishers => words.retain(|w| !PUBLISHERS.contains(&w.as_str())),
            Self::Tags => {
                for word in &mut words {
                    if word.chars().count() > 3 && word.ends_with(['s', 'x']) {
                        word.pop();
                    }
                }
            }
        }
        match words.concat() {
            key if key.is_empty() => whole,
            key => key,
        }
    }
}

/// Of the names compared, with [`NAME_COST`] for each one: about 140,000 usual ones.
const MAX_NAMES_BYTES: i64 = 16 << 20;
/// Bytes that a name takes besides its text.
const NAME_COST: i64 = 100;

/// The names in use in a library, with their number of books, most used first. Those that
/// go past the limit, the least used, are left out.
async fn in_use(
    db: impl PgExecutor<'_>,
    field: Field,
    library: Uuid,
) -> sqlx::Result<Vec<(String, i64)>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT name, books FROM ( \
           SELECT v.name, count(*) AS books, sum(octet_length(v.name) + $2) OVER ( \
             ORDER BY count(*) DESC, v.name ROWS UNBOUNDED PRECEDING) AS bytes \
           FROM {} v {} WHERE v.library_id = $1 AND b.deleted_at IS NULL GROUP BY v.name) used \
         WHERE bytes <= $3 ORDER BY books DESC, name",
        field.name(),
        field.join()
    )))
    .bind(library)
    .bind(NAME_COST)
    .bind(MAX_NAMES_BYTES)
    .fetch_all(db)
    .await
}

/// The spellings that a library uses of some names. Where it has several, the most used one.
pub struct Spellings {
    field: Field,
    exact: HashMap<String, String>,
    loose: HashMap<String, String>,
}

impl Spellings {
    /// Those of these names only: a library can have more of them than there is memory for.
    pub async fn load<'a>(
        db: impl PgExecutor<'_>,
        field: Field,
        library: Uuid,
        names: impl IntoIterator<Item = &'a str>,
    ) -> sqlx::Result<Self> {
        let (mut exact, mut loose) = (HashMap::new(), HashMap::new());
        for name in names {
            exact.insert(field.key(name), None);
            loose.insert(field.loose_key(name), None);
        }
        exact.remove("");
        let sql = format!(
            "SELECT v.name FROM {} v {} WHERE v.library_id = $1 AND b.deleted_at IS NULL \
             GROUP BY v.name ORDER BY count(*) DESC, v.name",
            field.name(),
            field.join()
        );
        let mut used = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql))
            .bind(library)
            .fetch(db);
        while let Some(name) = used.try_next().await? {
            let key = field.key(&name);
            if key.is_empty() {
                continue;
            }
            for known in [exact.get_mut(&key), loose.get_mut(&field.loose_key(&name))] {
                if let Some(known @ None) = known {
                    *known = Some(name.clone());
                }
            }
        }
        drop(used);
        let found = |all: HashMap<String, Option<String>>| {
            let all = all.into_iter();
            all.filter_map(|(key, name)| Some((key, name?))).collect()
        };
        Ok(Self {
            field,
            exact: found(exact),
            loose: found(loose),
        })
    }

    /// The one in use for a name that is certainly the same, else the name.
    pub fn same(&self, name: &str) -> String {
        let known = self.exact.get(&self.field.key(name));
        known.map_or(name, |known| known).to_string()
    }

    /// The one in use for a name that seems to be the same, for someone to check.
    pub fn alike(&self, name: &str) -> String {
        let known = self.exact.get(&self.field.key(name));
        let known = known.or_else(|| self.loose.get(&self.field.loose_key(name)));
        known.map_or(name, |known| known).to_string()
    }
}

/// Whether two names seem to be the same.
pub fn alike(field: Field, a: &str, b: &str) -> bool {
    field.key(a) == field.key(b) || field.loose_key(a) == field.loose_key(b)
}

/// Groups of names in use that seem to be the same, with their number of books. Keeps the names
/// several times in memory: for someone who has a [`crate::words::Turn`].
pub async fn duplicates(
    pool: &PgPool,
    field: Field,
    library: Uuid,
) -> sqlx::Result<Vec<Vec<(String, i64)>>> {
    // Given back before the comparison, which can be long.
    let mut db = pool.acquire().await?;
    let names = in_use(&mut *db, field, library).await?;
    let distinct: Vec<Vec<String>> =
        sqlx::query_scalar("SELECT names FROM distinct_names WHERE library_id = $1 AND field = $2")
            .bind(library)
            .bind(field.name())
            .fetch_all(&mut *db)
            .await?;
    drop(db);
    // Away from the threads that serve requests: there can be many names.
    let compare = move || {
        let mut by_name: HashMap<&str, Vec<&Vec<String>>> = HashMap::new();
        for names in &distinct {
            for name in names {
                by_name.entry(name).or_default().push(names);
            }
        }
        let mut groups = group(field, names);
        groups.retain(|group| {
            let told = |names: &&Vec<String>| group.iter().all(|(name, _)| names.contains(name));
            let first = by_name.get(group[0].0.as_str());
            !first.is_some_and(|lists| lists.iter().any(told))
        });
        groups
    };
    let groups = tokio::task::spawn_blocking(compare).await;
    groups.map_err(|e| sqlx::Error::Io(std::io::Error::other(e)))
}

fn group(field: Field, names: Vec<(String, i64)>) -> Vec<Vec<(String, i64)>> {
    // Names are in the same group if one of their keys is the same, directly or
    // through others. Each one points to an earlier one, or to itself.
    let mut parents: Vec<usize> = (0..names.len()).collect();
    fn root(parents: &[usize], mut i: usize) -> usize {
        while parents[i] != i {
            i = parents[i];
        }
        i
    }
    let mut seen: HashMap<(bool, String), usize> = HashMap::new();
    for (i, (name, _)) in names.iter().enumerate() {
        let exact = field.key(name);
        if exact.is_empty() {
            continue;
        }
        for key in [(true, exact), (false, field.loose_key(name))] {
            let other = *seen.entry(key).or_insert(i);
            let (a, b) = (root(&parents, i), root(&parents, other));
            parents[a.max(b)] = a.min(b);
        }
    }
    let mut groups: Vec<Vec<(String, i64)>> = vec![Vec::new(); names.len()];
    for (i, name) in names.into_iter().enumerate() {
        groups[root(&parents, i)].push(name);
    }
    groups.retain(|group| group.len() > 1);
    groups
}

/// What a merge did.
pub struct Merged {
    /// The number of books that changed.
    pub books: u64,
    /// The names that the library does not have.
    pub unknown: Vec<String>,
}

/// Gives the name `into` to all the books that have one of `names`, those in the
/// trash included, and removes these names.
pub async fn merge(
    tx: &mut Transaction<'_, Postgres>,
    field: Field,
    library: Uuid,
    into: &str,
    names: &[String],
) -> anyhow::Result<Merged> {
    let table = field.name();
    let unknown: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT DISTINCT n FROM unnest($2::text[]) n WHERE n <> $3 AND NOT EXISTS \
         (SELECT FROM {table} WHERE library_id = $1 AND name = n) ORDER BY n"
    )))
    .bind(library)
    .bind(names)
    .bind(into)
    .fetch_all(&mut **tx)
    .await?;
    // Books that get one of these names from now on wait for the end.
    let old: Vec<(Uuid, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, name FROM {table} WHERE library_id = $1 AND name = ANY($2) AND name <> $3 \
         ORDER BY id FOR UPDATE"
    )))
    .bind(library)
    .bind(names)
    .bind(into)
    .fetch_all(&mut **tx)
    .await?;
    if old.is_empty() {
        audit::skip();
        return Ok(Merged { books: 0, unknown });
    }
    let (old, former): (Vec<Uuid>, Vec<String>) = old.into_iter().unzip();
    // Merging cannot be undone: the log tells what there was. What was not there has no end.
    audit::detail("names", former);
    let new = upsert_named(&mut **tx, table, library, into).await?;
    let books: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "UPDATE books SET last_modified = now() WHERE id IN \
         (SELECT b.id FROM {table} v {} WHERE v.id = ANY($1)) RETURNING id",
        field.join()
    )))
    .bind(&old)
    .fetch_all(&mut **tx)
    .await?;

    let change = match field {
        Field::Authors => {
            "INSERT INTO book_authors (book_id, author_id, position, main) \
             SELECT book_id, $2, min(position), bool_or(main) FROM book_authors \
             WHERE author_id = ANY($1) GROUP BY book_id \
             ON CONFLICT (book_id, author_id) DO UPDATE \
             SET position = LEAST(book_authors.position, EXCLUDED.position), \
             main = book_authors.main OR EXCLUDED.main"
        }
        Field::Tags => {
            "INSERT INTO book_tags (book_id, tag_id) \
             SELECT DISTINCT book_id, $2 FROM book_tags WHERE tag_id = ANY($1) \
             ON CONFLICT DO NOTHING"
        }
        Field::Series => "UPDATE books SET series_id = $2 WHERE series_id = ANY($1)",
        Field::Publishers => "UPDATE books SET publisher_id = $2 WHERE publisher_id = ANY($1)",
    };
    sqlx::query(change)
        .bind(&old)
        .bind(new)
        .execute(&mut **tx)
        .await?;
    if field == Field::Series {
        sqlx::query(
            "UPDATE series SET frequency = COALESCE(frequency, \
             (SELECT frequency FROM series WHERE id = ANY($1) AND frequency IS NOT NULL \
              ORDER BY name LIMIT 1)), \
             other_issns = ARRAY(SELECT DISTINCT i FROM series s, \
              unnest(s.other_issns || s.issn) i WHERE (s.id = $2 OR s.id = ANY($1)) \
              AND i <> COALESCE(series.issn, (SELECT issn FROM series WHERE id = ANY($1) \
                AND issn IS NOT NULL ORDER BY name LIMIT 1)) ORDER BY i), \
             issn = COALESCE(issn, (SELECT issn FROM series WHERE id = ANY($1) \
              AND issn IS NOT NULL ORDER BY name LIMIT 1)) WHERE id = $2",
        )
        .bind(&old)
        .bind(new)
        .execute(&mut **tx)
        .await?;
    }
    if field == Field::Authors {
        sqlx::query(
            "INSERT INTO book_roles (book_id, author_id, role, position) \
             SELECT book_id, $2, role, min(position) FROM book_roles \
             WHERE author_id = ANY($1) GROUP BY book_id, role \
             ON CONFLICT (book_id, role, author_id) DO UPDATE \
             SET position = LEAST(book_roles.position, EXCLUDED.position)",
        )
        .bind(&old)
        .bind(new)
        .execute(&mut **tx)
        .await?;
    }
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM {table} WHERE id = ANY($1)"
    )))
    .bind(&old)
    .execute(&mut **tx)
    .await?;
    if field == Field::Authors {
        sort_by_authors(tx, &books).await?;
    }
    let written: &[Written] = match field {
        Field::Authors => &[Written::Authors, Written::Roles],
        Field::Series => &[Written::Series],
        Field::Publishers => &[Written::Publisher],
        Field::Tags => &[Written::Tags],
    };
    // Or a completion would bring the former name back.
    complete::named_by_person(tx, &books, written).await?;
    if field == Field::Series {
        issues::rebuild_titles(tx, Among::Series(new)).await?;
    }
    update_views(tx, field, library, into, names).await?;
    let books = books.len() as u64;
    Ok(Merged { books, unknown })
}

/// Computes again what books are sorted by, from their authors.
async fn sort_by_authors(tx: &mut Transaction<'_, Postgres>, books: &[Uuid]) -> sqlx::Result<()> {
    // Not all at once: books can have many authors.
    for books in books.chunks(100) {
        let authors: Vec<(Uuid, String, Option<String>)> = sqlx::query_as(
            "SELECT l.book_id, a.name, NULLIF(a.sort, '') FROM book_authors l \
             JOIN authors a ON a.id = l.author_id WHERE l.book_id = ANY($1) AND l.main \
             ORDER BY l.book_id, l.position",
        )
        .bind(books)
        .fetch_all(&mut **tx)
        .await?;
        let (mut ids, mut sorts): (Vec<Uuid>, Vec<String>) = Default::default();
        for (book, name, sort) in authors {
            let sort = sort.unwrap_or_else(|| author_sort(&name));
            if ids.last() == Some(&book) {
                let all = sorts.last_mut().expect("one for each book");
                if all.len() < MAX_SORT_BYTES {
                    all.push_str(" & ");
                    all.push_str(&sort);
                }
            } else {
                ids.push(book);
                sorts.push(sort);
            }
        }
        for sort in &mut sorts {
            sort.truncate(sort.floor_char_boundary(MAX_SORT_BYTES));
        }
        sqlx::query(
            "UPDATE books b SET author_sort = s.sort \
             FROM unnest($1::uuid[], $2::text[]) AS s (id, sort) WHERE b.id = s.id",
        )
        .bind(ids)
        .bind(sorts)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Far more than what tells books apart.
const MAX_SORT_BYTES: usize = 4000;

/// Saved views that look for an old name also look for the new one. The old one
/// stays, since they may show other libraries.
async fn update_views(
    tx: &mut Transaction<'_, Postgres>,
    field: Field,
    library: Uuid,
    into: &str,
    names: &[String],
) -> sqlx::Result<()> {
    let filters: &[&str] = match field {
        Field::Authors => &["author"],
        Field::Series => &["series", "publication"],
        Field::Publishers => &["publisher"],
        Field::Tags => &["tag"],
    };
    for filter in filters {
        sqlx::query(
            "UPDATE views SET settings = jsonb_set(settings, ARRAY['filters', $1], \
           (settings #> ARRAY['filters', $1]) || to_jsonb($2::text)) \
         WHERE user_id IN (SELECT user_id FROM library_members WHERE library_id = $3) \
         AND jsonb_typeof(settings #> ARRAY['filters', $1]) = 'array' \
         AND (settings #> ARRAY['filters', $1]) ?| $4 \
         AND NOT (settings #> ARRAY['filters', $1]) ? $2 \
         AND octet_length(settings::text) + 4 * octet_length($2) < 32768",
        )
        .bind(filter)
        .bind(into)
        .bind(library)
        .bind(names)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spellings_of_the_same_name_are_grouped() {
        let groups = |field, names: &[&str]| -> Vec<Vec<String>> {
            let names = names.iter().map(|name| (name.to_string(), 1)).collect();
            let only = |g: Vec<(String, i64)>| g.into_iter().map(|(name, _)| name).collect();
            group(field, names).into_iter().map(only).collect()
        };
        let authors = [
            "J. K. Rowling",
            "Rowling, J.K.",
            "Émile Zola",
            "ROWLING JK",
            "Emile Zola",
            "E. Zola",
            "???",
            "!!!",
        ];
        assert_eq!(
            groups(Field::Authors, &authors),
            [
                vec!["J. K. Rowling", "Rowling, J.K.", "ROWLING JK"],
                vec!["Émile Zola", "Emile Zola"]
            ]
        );
        let tags = [
            "Science-fiction",
            "science fiction",
            "C",
            "C++",
            "C#",
            "Romans",
            "Roman",
            "がき",
            "かき",
        ];
        assert_eq!(
            groups(Field::Tags, &tags),
            [
                vec!["Science-fiction", "science fiction"],
                vec!["Romans", "Roman"]
            ]
        );
        let publishers = [
            "Gallimard",
            "Éditions Gallimard",
            "Gallimard Jeunesse",
            "Éditions",
        ];
        assert_eq!(
            groups(Field::Publishers, &publishers),
            [["Gallimard", "Éditions Gallimard"]]
        );
        let series = ["Les Rougon-Macquart", "Rougon Macquart", "La Série", "Saga"];
        assert_eq!(
            groups(Field::Series, &series),
            [["Les Rougon-Macquart", "Rougon Macquart"]]
        );
    }

    #[sqlx::test]
    async fn only_the_most_used_names_are_compared(pool: PgPool) {
        let app = crate::test_support::TestApp::new(pool.clone());
        let library = app.library().await;
        // Together, they are over the limit, and over that of the search.
        for table in ["books", "book_tags"] {
            let sql = format!("ALTER TABLE {table} DISABLE TRIGGER USER");
            let done = sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&pool).await;
            done.unwrap();
        }
        sqlx::query(
            "WITH book AS (INSERT INTO books (library_id, title) \
               SELECT $1, 'Book ' || n FROM generate_series(1, 2) n RETURNING id, title), \
             tag AS (INSERT INTO tags (library_id, name) \
               SELECT $1, n || repeat('x', 900) FROM generate_series(1, 20000) n \
               UNION ALL SELECT $1, 'Used twice' RETURNING id, name) \
             INSERT INTO book_tags (book_id, tag_id) SELECT book.id, tag.id FROM book, tag \
             WHERE book.title = 'Book 1' OR tag.name = 'Used twice'",
        )
        .bind(library)
        .execute(&pool)
        .await
        .unwrap();
        let names = in_use(&pool, Field::Tags, library).await.unwrap();
        assert_eq!(names[0], ("Used twice".to_string(), 2));
        assert!((16_000..17_500).contains(&names.len()), "{}", names.len());

        // The others are still found.
        let last = format!("9999{}", "x".repeat(900));
        let asked = [
            "USED TWICE",
            "Used twices",
            "Other",
            "",
            &last.to_uppercase(),
        ];
        let known = Spellings::load(&pool, Field::Tags, library, asked);
        let known = known.await.unwrap();
        assert_eq!((known.exact.len(), known.loose.len()), (2, 2));
        assert_eq!(known.same("USED TWICE"), "Used twice");
        assert_eq!(known.same("Used twices"), "Used twices");
        assert_eq!(known.alike("Used twices"), "Used twice");
        assert_eq!(known.same(&last.to_uppercase()), last);
        assert_eq!(known.alike("Other"), "Other");
    }
}
