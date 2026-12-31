//! Which books to show, and in which order.

use axum::extract::{FromRequestParts, RawPathParams};
use axum::http::request::Parts;
use axum_extra::extract::Query;
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::auth::{self, rights::Right, share::Who, AuthUser};
use crate::complete::TO_CHECK;
use crate::error::AppError;
use crate::issues::{Frequency, PERIODICAL};
use crate::kind::Kind;
use crate::languages;
use crate::routes::{annotations::IS_SHARED, AppState};
use crate::sources::{isbn10, isbn13};

/// What a user has done with a book.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Unread,
    Reading,
    Read,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Status::Unread => "unread",
            Status::Reading => "reading",
            Status::Read => "read",
        }
    }
}

/// Books must meet every criterion given, with any of its values.
#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct Filters {
    #[serde(rename = "type")]
    kind: Vec<Kind>,
    author: Vec<String>,
    series: Vec<String>,
    /// Names of newspapers and magazines.
    publication: Vec<String>,
    frequency: Vec<Frequency>,
    tag: Vec<String>,
    language: Vec<String>,
    publisher: Vec<String>,
    format: Vec<String>,
    status: Vec<Status>,
    /// Lowest rating.
    rating: Option<f64>,
    /// First moment of the period when the books were added.
    added_from: Option<String>,
    /// End of this period, not included.
    added_before: Option<String>,
    /// First day of the period when they were published.
    published_from: Option<String>,
    /// End of this period, not included.
    published_before: Option<String>,
    /// Only those with doubtful values.
    to_check: bool,
    /// Written in any way.
    isbn: Vec<String>,
    /// As `type:value`.
    identifier: Vec<String>,
    /// Of a file, as it is or as it was before cleaning.
    sha256: Vec<String>,
}

/// The books that a request is about, among those that the user can access.
///
/// The library is the one of the path. Without one, there may be several: those
/// of the `library` parameters, or all of the user's.
#[derive(Clone)]
pub struct Scope {
    pub libraries: Vec<Uuid>,
    pub user: Uuid,
    /// The same, for the limits, even without this right.
    pub person: Who,
    /// Libraries of this person that are not to be told about.
    pub hidden: Vec<Uuid>,
    /// Whether what this person reads and thinks can be told.
    pub is_personal: bool,
    filters: Filters,
}

#[derive(Deserialize)]
struct Wanted {
    #[serde(default)]
    library: Vec<Uuid>,
}

#[axum::async_trait]
impl FromRequestParts<AppState> for Scope {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        let user = AuthUser::from_request_parts(parts, state).await?;
        let pool = &state.pool;
        let wrong = |e: &dyn std::fmt::Display| AppError::malformed(e);
        let path = RawPathParams::from_request_parts(parts, state)
            .await
            .map_err(|e| wrong(&e))?;
        let library = path.iter().find(|(name, _)| *name == "id");
        let libraries = if let Some((_, id)) = library {
            let id = id.parse().map_err(|e: uuid::Error| wrong(&e))?;
            auth::library_access(pool, &user, id).await?;
            vec![id]
        } else {
            let Query(Wanted { library }) = Query::from_request_parts(parts, state)
                .await
                .map_err(|e| wrong(&e))?;
            Self::reached(pool, &user, &library).await?
        };
        let Query(filters) = Query::from_request_parts(parts, state)
            .await
            .map_err(|e| wrong(&e))?;
        Self::new(&user, libraries, filters)
    }
}

impl Scope {
    /// These libraries, or all if there are none. Those that the user has no access to any
    /// more are left out, so that the others can still be browsed.
    pub async fn reached(
        pool: &PgPool,
        user: &AuthUser,
        wanted: &[Uuid],
    ) -> sqlx::Result<Vec<Uuid>> {
        sqlx::query_scalar(
            "SELECT library_id FROM library_members \
             WHERE user_id = $1 AND (library_id = ANY($2) OR $2 = '{}') \
             AND ($3::uuid[] IS NULL OR library_id = ANY($3))",
        )
        .bind(user.id)
        .bind(wanted)
        .bind(user.only_libraries())
        .fetch_all(pool)
        .await
    }

    /// The books of libraries that this person reaches.
    pub fn new(user: &AuthUser, libraries: Vec<Uuid>, filters: Filters) -> Result<Self, AppError> {
        if let Some(wrong) = filters.identifier.iter().find(|i| !i.contains(':')) {
            return Err(wrong_identifier(wrong));
        }
        let is_personal = user.has(Right::Personal);
        if !filters.status.is_empty() {
            user.ensure(Right::Personal)?;
        }
        Ok(Self {
            libraries,
            // Nobody has this identifier: nothing personal is found.
            user: if is_personal { user.id } else { Uuid::nil() },
            person: user.who(),
            hidden: user.hidden.clone(),
            is_personal,
            filters,
        })
    }
}

fn wrong_identifier(text: &str) -> AppError {
    AppError::malformed(format!("identifier: {text}: expected type:value"))
}

/// The ways of writing an ISBN without its hyphens, of 13 and of 10 digits. One that is not
/// right is looked for as it is.
fn isbns(text: &str) -> Vec<String> {
    let Some(long) = isbn13(text) else {
        let text = text.to_uppercase();
        return vec![text.replace(|c: char| !c.is_ascii_digit() && c != 'X', "")];
    };
    let short = isbn10(&long);
    [Some(long), short].into_iter().flatten().collect()
}

/// Books are sorted without their leading article. The indexes of the
/// database have the same expressions.
const TITLE: &str = "left(COALESCE(NULLIF(b.title_sort, ''), b.title), 200)";
/// Order of the issues of a day.
const ISSUES: &str = "b.issue_number COLLATE natural_order, \
     b.issue_edition COLLATE natural_order NULLS FIRST";
const AUTHOR: &str = "left(NULLIF(b.author_sort, ''), 200)";

impl Scope {
    /// The same, whenever they were published.
    pub fn of_any_date(mut self) -> Self {
        self.filters.published_from = None;
        self.filters.published_before = None;
        self
    }

    /// The same, but only the books to check.
    pub fn only_to_check(&mut self) {
        self.filters.to_check = true;
    }

    /// Adds the conditions on `books b`.
    pub fn push(&self, query: &mut QueryBuilder<Postgres>) {
        match self.libraries[..] {
            // Lets PostgreSQL read the books in the order of an index.
            [library] => query.push("b.library_id = ").push_bind(library),
            _ => {
                query.push("b.library_id = ANY(");
                query.push_bind(self.libraries.clone()).push(")")
            }
        };
        query.push(" AND b.deleted_at IS NULL");
        let filters = &self.filters;
        // Any way of writing a language is good, and those that are not known too.
        let written = filters.language.iter();
        let languages = written
            .map(|text| languages::code(text).map_or_else(|| text.clone(), str::to_string))
            .collect();
        for (values, condition) in [
            (
                &filters.author,
                "EXISTS (SELECT 1 FROM book_authors l JOIN authors v ON v.id = l.author_id \
                 WHERE l.book_id = b.id AND v.name",
            ),
            (
                &filters.series,
                "EXISTS (SELECT 1 FROM series v WHERE v.id = b.series_id AND v.name",
            ),
            (
                &filters.publication,
                "b.kind IN ('newspaper', 'magazine') AND EXISTS (SELECT 1 FROM series v \
                 WHERE v.id = b.series_id AND v.name",
            ),
            (
                &filters.tag,
                "EXISTS (SELECT 1 FROM book_tags l JOIN tags v ON v.id = l.tag_id \
                 WHERE l.book_id = b.id AND v.name",
            ),
            (
                &languages,
                "EXISTS (SELECT 1 FROM book_languages l JOIN languages v ON v.id = l.language_id \
                 WHERE l.book_id = b.id AND v.code",
            ),
            (
                &filters.publisher,
                "EXISTS (SELECT 1 FROM publishers v WHERE v.id = b.publisher_id AND v.name",
            ),
            (
                &filters.format,
                "EXISTS (SELECT 1 FROM book_formats v WHERE v.book_id = b.id AND v.format",
            ),
        ] {
            if !values.is_empty() {
                query.push(" AND ").push(condition).push(" = ANY(");
                query.push_bind(values.clone()).push("))");
            }
        }
        if !filters.isbn.is_empty() {
            let isbns: Vec<String> = filters.isbn.iter().flat_map(|i| isbns(i)).collect();
            query.push(
                " AND EXISTS (SELECT 1 FROM book_identifiers v WHERE v.book_id = b.id \
                 AND v.type = 'isbn' AND regexp_replace(upper(v.val), '[^0-9X]', '', 'g') = ANY(",
            );
            query.push_bind(isbns).push("))");
        }
        if !filters.identifier.is_empty() {
            let pairs = filters.identifier.iter().filter_map(|i| i.split_once(':'));
            let (types, values): (Vec<_>, Vec<_>) = pairs
                .map(|(kind, value)| (kind.trim().to_lowercase(), value.trim().to_lowercase()))
                .unzip();
            query.push(
                " AND EXISTS (SELECT 1 FROM book_identifiers v WHERE v.book_id = b.id \
                 AND (v.type, lower(v.val)) IN (SELECT * FROM unnest(",
            );
            query.push_bind(types).push(", ").push_bind(values);
            query.push(")))");
        }
        if !filters.sha256.is_empty() {
            let sums: Vec<String> = filters.sha256.iter().map(|s| s.to_lowercase()).collect();
            query.push(
                " AND EXISTS (SELECT 1 FROM book_formats v WHERE v.book_id = b.id \
                 AND (v.sha256 = ANY(",
            );
            query.push_bind(sums.clone());
            query.push(") OR v.original_sha256 = ANY(");
            query.push_bind(sums).push(")))");
        }
        if filters.to_check {
            query.push(" AND ").push(TO_CHECK);
        }
        if !filters.kind.is_empty() {
            let names: Vec<&str> = filters.kind.iter().map(|k| k.name()).collect();
            query.push(" AND b.kind = ANY(").push_bind(names).push(")");
        }
        if !filters.frequency.is_empty() {
            let names: Vec<&str> = filters.frequency.iter().map(|f| f.name()).collect();
            query.push(" AND ").push(PERIODICAL);
            query.push(" AND EXISTS (SELECT 1 FROM series v WHERE v.id = b.series_id ");
            query
                .push("AND v.frequency = ANY(")
                .push_bind(names)
                .push("))");
        }
        if !filters.status.is_empty() {
            let names: Vec<&str> = filters.status.iter().map(|s| s.name()).collect();
            query.push(" AND ");
            push_status(query, self.user);
            query.push(" = ANY(").push_bind(names).push(")");
        }
        if let Some(rating) = filters.rating {
            query.push(" AND ");
            push_rating(query, self.user);
            query.push(" >= ").push_bind(rating);
        }
        for (moment, comparison) in [(&filters.added_from, ">="), (&filters.added_before, "<")] {
            if let Some(moment) = moment {
                query.push(" AND b.added_at ").push(comparison);
                query.push(" ").push_bind(moment.clone());
                query.push("::timestamptz");
            }
        }
        // Publication days are the same everywhere.
        for (day, comparison) in [
            (&filters.published_from, ">="),
            (&filters.published_before, "<"),
        ] {
            if let Some(day) = day {
                query.push(" AND b.pubdate ").push(comparison);
                query.push(" (").push_bind(day.clone());
                query.push("::date::timestamp AT TIME ZONE 'UTC')");
            }
        }
    }
}

/// Adds the reading status of `books b` for this user.
pub fn push_status(query: &mut QueryBuilder<Postgres>, user: Uuid) {
    query
        .push(
            "COALESCE((SELECT r.status FROM reading_status r \
             WHERE r.book_id = b.id AND r.user_id = ",
        )
        .push_bind(user)
        .push("), 'unread')");
}

/// Adds the overall rating of `books b`: the user's own, else the average of
/// those shared with the library, else the one that came from Calibre.
pub fn push_rating(query: &mut QueryBuilder<Postgres>, user: Uuid) {
    query
        .push(
            "COALESCE((SELECT a.rating::float8 FROM appreciations a \
             WHERE a.book_id = b.id AND a.criterion = 'overall' AND a.user_id = ",
        )
        .push_bind(user)
        .push(
            "), (SELECT avg(a.rating)::float8 FROM appreciations a \
             WHERE a.book_id = b.id AND a.criterion = 'overall' AND ",
        )
        .push(IS_SHARED)
        .push("), NULLIF(b.calibre_rating, 0)::float8 / 2)");
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    Title,
    Author,
    Series,
    Publisher,
    Published,
    Added,
    Pages,
    Rating,
    Status,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Order {
    #[default]
    Asc,
    Desc,
}

/// Length of `books b`. Files of the same book may differ a little.
pub const PAGES: &str = "(SELECT max(f.pages) FROM book_formats f WHERE f.book_id = b.id)";

impl Sort {
    /// Adds the sort keys of `books b`. Books without a value come last in both
    /// directions, and the identifier gives every book one place only.
    pub fn push(self, query: &mut QueryBuilder<Postgres>, order: Order, user: Uuid) {
        match self {
            Sort::Title => {
                query.push(TITLE);
            }
            Sort::Author => {
                query.push(AUTHOR);
            }
            Sort::Series => {
                query.push(
                    "(SELECT COALESCE(NULLIF(s.sort, ''), s.name) FROM series s \
                     WHERE s.id = b.series_id)",
                );
            }
            Sort::Publisher => {
                query.push("(SELECT p.name FROM publishers p WHERE p.id = b.publisher_id)");
            }
            Sort::Published => {
                query.push("b.pubdate");
            }
            Sort::Added => {
                query.push("b.added_at");
            }
            Sort::Pages => {
                query.push(PAGES);
            }
            Sort::Rating => push_rating(query, user),
            Sort::Status => {
                query.push("array_position('{unread,reading,read}'::text[], ");
                push_status(query, user);
                query.push(")");
            }
        }
        // `NULLS LAST` would keep PostgreSQL from reading the indexes backwards,
        // so it is only there where a value may be missing.
        query.push(match (order, self) {
            (Order::Asc, _) => "",
            (Order::Desc, Sort::Title | Sort::Added | Sort::Status) => " DESC",
            (Order::Desc, _) => " DESC NULLS LAST",
        });
        match self {
            Sort::Title | Sort::Added => {}
            Sort::Series => {
                // Volumes, then issues: by date, then by number, then by edition.
                query.push(", CASE WHEN ").push(PERIODICAL);
                query.push(" THEN NULL ELSE b.series_index END, CASE WHEN ");
                query.push(PERIODICAL).push(" THEN b.pubdate END, ");
                query.push(ISSUES).push(", ").push(TITLE);
            }
            Sort::Published => {
                query.push(", ").push(ISSUES).push(", ").push(TITLE);
            }
            _ => {
                query.push(", ").push(TITLE);
            }
        }
        query.push(", b.id");
    }
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};
    use sqlx::PgPool;
    use uuid::Uuid;

    use crate::test_support::{TestApp, Token};

    /// Titles of the books found, after checking that their number is right.
    async fn titles(app: &TestApp, who: &Token, library: Uuid, query: &str) -> Vec<String> {
        let path = format!("/libraries/{library}/books?{query}");
        let found = app.get_json(who, &path).await;
        let books = found["books"].as_array().unwrap();
        assert_eq!(found["total"], books.len(), "{query}");
        let title = |b: &Value| b["title"].as_str().unwrap().to_string();
        books.iter().map(title).collect()
    }

    /// Three books: "Les Bravades", "Amour" and "Zéro", from the first added on.
    async fn library(app: &TestApp) -> (Uuid, [Uuid; 3]) {
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let mut books = [Uuid::nil(); 3];
        for (i, (format, details)) in [
            (
                "EPUB",
                json!({ "title": "Les Bravades", "authors": ["Jean Zed", "Ada, B"],
                    "tags": ["Roman", "Mer"], "languages": ["fra"],
                    "series": "Suite", "series_index": 2.0 }),
            ),
            (
                "PDF",
                json!({ "title": "Amour", "authors": ["Ada, B"], "tags": ["Roman"],
                    "languages": ["eng"], "series": "Suite", "series_index": 1.0,
                    "publisher": "Presses & Cie" }),
            ),
            ("EPUB", json!({ "title": "Zéro" })),
        ]
        .into_iter()
        .enumerate()
        {
            books[i] = app.book(library, format, b"x").await;
            let path = format!("/books/{}", books[i]);
            let status = app.patch(&writer, &path, details).await;
            assert_eq!(status, StatusCode::OK);
            sqlx::query("UPDATE books SET added_at = $2::timestamptz WHERE id = $1")
                .bind(books[i])
                .bind(format!("2026-01-0{}T12:00:00Z", i + 1))
                .execute(&app.pool)
                .await
                .unwrap();
        }
        (library, books)
    }

    #[sqlx::test]
    async fn filters_can_be_combined(pool: PgPool) {
        let app = TestApp::new(pool);
        let (library, books) = library(&app).await;
        let reader = app.member(library, "read", false).await;
        for (query, expected) in [
            ("", vec!["Amour", "Les Bravades", "Zéro"]),
            ("author=Ada,+B", vec!["Amour", "Les Bravades"]),
            ("author=Jean+Zed&author=Nobody", vec!["Les Bravades"]),
            ("tag=Roman&language=eng", vec!["Amour"]),
            (
                "tag=Roman&language=eng&language=fra&tag=Mer",
                vec!["Amour", "Les Bravades"],
            ),
            ("series=Suite&format=EPUB", vec!["Les Bravades"]),
            ("publisher=Presses+%26+Cie", vec!["Amour"]),
            ("publisher=Presses+%26+Cie&format=EPUB", vec![]),
            ("added_from=2026-01-02T12:00:00Z", vec!["Amour", "Zéro"]),
            (
                "added_from=2026-01-02T00:00:00Z&added_before=2026-01-03T13:00:00%2B01:00",
                vec!["Amour"],
            ),
            ("q=suite&language=fra", vec!["Les Bravades"]),
            ("q=suite&sort=series", vec!["Amour", "Les Bravades"]),
        ] {
            assert_eq!(
                titles(&app, &reader, library, query).await,
                expected,
                "{query}"
            );
        }
        let search = format!("/libraries/{library}/search?q=suite&tag=Mer");
        let found = app.get_json(&reader, &search).await;
        assert_eq!(found["results"].as_array().unwrap().len(), 1);
        assert_eq!(found["results"][0]["id"], json!(books[0]));
        for wrong in ["added_from=soon", "status=lost", "sort=size"] {
            let path = format!("/libraries/{library}/books?{wrong}");
            let (status, _) = app.get(&reader, &path).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}");
        }
        // A page after the last one still tells how many there are.
        let path = format!("/libraries/{library}/books?q=suite&limit=1&offset=5");
        let page = app.get_json(&reader, &path).await;
        assert_eq!((&page["total"], &page["books"]), (&json!(2), &json!([])));
        // What is done to those that are chosen refuses these dates too.
        let writer = app.member(library, "admin", false).await;
        for (method, path, body) in [
            ("PUT", "books/type", json!({ "type": "comic" })),
            ("POST", "books/confirm", json!({})),
            ("POST", "completion", json!({})),
        ] {
            let path = format!("/libraries/{library}/{path}?added_from=soon");
            let (_, answer) = app.any(&writer, method, &path, body).await;
            assert_eq!(answer["code"], "date_invalid", "{path}");
        }
    }

    #[sqlx::test]
    async fn books_can_be_sorted_both_ways(pool: PgPool) {
        let app = TestApp::new(pool);
        let (library, books) = library(&app).await;
        let reader = app.member(library, "read", false).await;
        let path = format!("/books/{}/status", books[0]);
        app.put_json(&reader, &path, json!({ "status": "read" }))
            .await;
        let (a, b, z) = ("Amour", "Les Bravades", "Zéro");
        for (sort, up, down) in [
            ("title", [a, b, z], [z, b, a]),
            // Without a value, books are last both ways.
            ("author", [a, b, z], [b, a, z]),
            ("series", [a, b, z], [a, b, z]),
            ("publisher", [a, b, z], [a, b, z]),
            ("added", [b, a, z], [z, a, b]),
            ("status", [a, z, b], [b, a, z]),
        ] {
            for (order, expected) in [("asc", up), ("desc", down)] {
                let query = format!("sort={sort}&order={order}");
                let found = titles(&app, &reader, library, &query).await;
                assert_eq!(found, expected, "{query}");
            }
        }
        // Pages follow each other, and the total is known even past the end.
        for (offset, expected) in [(0, vec![a]), (1, vec![b]), (2, vec![z]), (3, vec![])] {
            let path = format!("/libraries/{library}/books?limit=1&offset={offset}");
            let page = app.get_json(&reader, &path).await;
            assert_eq!(page["total"], 3);
            let found = page["books"].as_array().unwrap();
            assert!(found
                .iter()
                .map(|b| b["title"].as_str().unwrap())
                .eq(expected));
        }
    }

    #[sqlx::test]
    async fn ratings_are_the_users_own_then_shared_then_from_calibre(pool: PgPool) {
        let app = TestApp::new(pool);
        let (library, books) = library(&app).await;
        let one = app.member(library, "read", false).await;
        let two = app.member(library, "read", false).await;
        sqlx::query("UPDATE books SET calibre_rating = 7")
            .execute(&app.pool)
            .await
            .unwrap();
        for (who, book, rating, shared) in [
            (&one, books[0], 2, true),
            (&two, books[0], 5, true),
            (&two, books[1], 1, false),
        ] {
            let body = json!({ "criterion": "overall", "rating": rating, "shared": shared });
            let path = format!("/books/{book}/appreciation");
            assert_eq!(app.put_json(who, &path, body).await, StatusCode::OK);
        }
        let other = app.member(library, "read", false).await;
        for (who, bravades, amour) in [(&one, 2.0, 3.5), (&two, 5.0, 1.0), (&other, 3.5, 3.5)] {
            let path = format!("/libraries/{library}/books");
            let found = app.get_json(who, &path).await;
            assert_eq!(found["books"][0]["rating"], amour);
            assert_eq!(found["books"][1]["rating"], bravades);
            assert_eq!(found["books"][2]["rating"], 3.5);
        }
        let best = titles(&app, &two, library, "rating=3.5&sort=rating&order=desc").await;
        assert_eq!(best, ["Les Bravades", "Zéro"]);
    }

    #[sqlx::test]
    async fn reading_status_is_personal_and_follows_the_position(pool: PgPool) {
        let app = TestApp::new(pool);
        let (library, books) = library(&app).await;
        let one = app.member(library, "read", false).await;
        let two = app.member(library, "read", false).await;
        let book = format!("/books/{}", books[0]);
        let status = |status: &str| {
            let (app, one, book) = (&app, &one, &book);
            let expected = status.to_string();
            async move { assert_eq!(app.get_json(one, book).await["status"], expected) }
        };
        let turn =
            |finished: bool| json!({ "format": "EPUB", "position": 1, "finished": finished });
        let position = format!("{book}/position");
        let edit = format!("{book}/status");

        status("unread").await;
        app.put_json(&one, &position, json!({ "format": "EPUB", "position": 1 }))
            .await;
        status("reading").await;
        app.put_json(&one, &position, turn(true)).await;
        status("read").await;
        // Looking something up in a book that was read changes nothing.
        app.put_json(&one, &position, turn(false)).await;
        status("read").await;
        for new in ["reading", "unread", "read", "unread"] {
            app.put_json(&one, &edit, json!({ "status": new })).await;
            status(new).await;
        }
        app.put_json(&one, &position, turn(false)).await;
        status("reading").await;

        assert_eq!(
            titles(&app, &one, library, "status=reading").await,
            ["Les Bravades"]
        );
        assert_eq!(
            titles(&app, &one, library, "status=unread").await,
            ["Amour", "Zéro"]
        );
        assert_eq!(
            titles(&app, &one, library, "status=unread&status=reading")
                .await
                .len(),
            3
        );
        assert_eq!(titles(&app, &two, library, "status=unread").await.len(), 3);
        let outsider = app.user().await;
        for body in [json!({ "status": "read" }), json!({ "status": "lost" })] {
            assert!(!app.put_json(&outsider, &edit, body).await.is_success());
        }
    }
}
