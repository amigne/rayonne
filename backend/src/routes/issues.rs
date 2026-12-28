//! Newspapers and magazines, and when their issues came out.

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::QueryBuilder;

use super::AppState;
use crate::error::AppError;
use crate::filters::Scope;
use crate::issues::{Frequency, PERIODICAL};
use crate::words;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/libraries/:id/publications", get(publications))
        .route("/publications", get(publications))
        .route("/libraries/:id/periods", get(periods))
        .route("/periods", get(periods))
}

/// More than anyone reads: a list to choose from.
const MAX_PUBLICATIONS: i64 = 2000;

#[derive(Serialize, sqlx::FromRow)]
struct Publication {
    name: String,
    /// Libraries may not agree: that of the one with the most issues.
    frequency: Option<Frequency>,
    issn: Option<String>,
    issues: i64,
}

async fn publications(
    State(state): State<AppState>,
    scope: Scope,
) -> Result<Json<Value>, AppError> {
    let mut query = QueryBuilder::new(
        "SELECT name, (array_agg(frequency ORDER BY issues DESC) \
           FILTER (WHERE frequency IS NOT NULL))[1] AS frequency, (array_agg(issn ORDER BY issues DESC) \
           FILTER (WHERE issn IS NOT NULL))[1] AS issn, sum(issues)::int8 AS issues \
         FROM (SELECT s.name, s.frequency, s.issn, count(*) AS issues FROM books b \
               JOIN series s ON s.id = b.series_id WHERE ",
    );
    query.push(PERIODICAL).push(" AND ");
    scope.push(&mut query);
    query.push(" GROUP BY s.id) p GROUP BY name ORDER BY name LIMIT ");
    query.push_bind(MAX_PUBLICATIONS);
    let mut tx = state.pool.begin().await?;
    words::set_limits(&mut tx).await?;
    let found = query.build_query_as().fetch_all(&mut *tx).await;
    let found: Vec<Publication> = found.map_err(words::error)?;
    tx.commit().await?;
    Ok(Json(json!({ "publications": found })))
}

/// Number of documents published in each month, among those of the filters but for
/// the period. A week, a month and a year count from their first day.
async fn periods(State(state): State<AppState>, scope: Scope) -> Result<Json<Value>, AppError> {
    let mut query = QueryBuilder::new(
        "SELECT to_char(b.pubdate AT TIME ZONE 'UTC', 'YYYY-MM') AS month, count(*) \
         FROM books b WHERE b.pubdate IS NOT NULL AND ",
    );
    scope.of_any_date().push(&mut query);
    query.push(" GROUP BY 1 ORDER BY 1");
    let mut tx = state.pool.begin().await?;
    words::set_limits(&mut tx).await?;
    let months = query.build_query_as().fetch_all(&mut *tx).await;
    let months: Vec<(String, i64)> = months.map_err(words::error)?;
    tx.commit().await?;
    let months = months.iter();
    let months: Value = months
        .map(|(month, books)| json!({ "month": month, "books": books }))
        .collect();
    Ok(Json(json!({ "months": months })))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use sqlx::PgPool;
    use uuid::Uuid;

    use super::*;
    use crate::calibre::CalibreLibrary;
    use crate::test_support::{TestApp, Token};

    async fn issue(app: &TestApp, who: &Token, library: Uuid, edit: Value) -> Uuid {
        let book = app.book(library, "PDF", b"x").await;
        let path = format!("/books/{book}");
        let (status, answer) = app.patch_any(who, &path, edit).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        book
    }

    /// Titles of the documents found.
    async fn titles(app: &TestApp, who: &Token, library: Uuid, query: &str) -> Vec<String> {
        let path = format!("/libraries/{library}/books?{query}");
        let found = app.get_json(who, &path).await;
        let books = found["books"].as_array().unwrap().iter();
        books.map(|b| b["title"].as_str().unwrap().into()).collect()
    }

    #[sqlx::test]
    async fn an_issue_needs_little_and_makes_its_title(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let book = app.book(library, "PDF", b"x").await;
        let path = format!("/books/{book}");
        // Only a newspaper or a magazine with a name can do without a title.
        for edit in [
            json!({ "title": "" }),
            json!({ "title": "", "series": "Le Temps" }),
            json!({ "title": "", "type": "newspaper" }),
        ] {
            let (status, answer) = app.patch_any(&writer, &path, edit).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(answer["code"], "title_needed", "{answer}");
        }
        for (edit, title) in [
            (
                json!({ "type": "newspaper", "series": "Le Temps", "title": "" }),
                "Le Temps",
            ),
            (
                json!({ "issue": { "number": " 12-13 " } }),
                "Le Temps, #12-13",
            ),
            (
                json!({ "issue": { "date": "2026-W11", "edition": "Lausanne" } }),
                "Le Temps, 2026-W11, #12-13, Lausanne",
            ),
            (
                json!({ "type": "magazine" }),
                "Le Temps, #12-13, 2026-W11, Lausanne",
            ),
            (
                json!({ "issue": { "frequency": "weekly" } }),
                "Le Temps, 2026-W11, #12-13, Lausanne",
            ),
            (
                json!({ "series": "Science", "issue": { "number": "", "date": "2026", "edition": "" } }),
                "Science, 2026",
            ),
            // One of its own is kept, whatever changes.
            (json!({ "title": "Special" }), "Special"),
            (json!({ "issue": { "number": "3" } }), "Special"),
            (json!({ "title": "" }), "Science, #3, 2026"),
            (json!({ "type": "book" }), "Science, #3, 2026"),
        ] {
            let (status, answer) = app.patch_any(&writer, &path, edit.clone()).await;
            assert_eq!(status, StatusCode::OK, "{edit} {answer}");
            let now = app.get_json(&writer, &path).await;
            assert_eq!(now["title"], title, "{edit}");
        }
        // Several at once too.
        let change = json!({ "type": "newspaper", "books": [book] });
        let several = format!("/libraries/{library}/books/type");
        app.put_json(&writer, &several, change).await;
        assert_eq!(
            app.get_json(&writer, &path).await["title"],
            "Science, 2026, #3"
        );
        let reader = app.member(library, "read", true).await;
        let edit = json!({ "issue": { "number": "4" } });
        assert_eq!(app.patch(&reader, &path, edit).await, StatusCode::FORBIDDEN);
    }

    #[sqlx::test]
    async fn the_frequency_decides_which_dates_are_taken(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let start = json!({ "type": "newspaper", "series": "Le Temps", "title": "" });
        let book = issue(&app, &writer, library, start.clone()).await;
        let other = issue(&app, &writer, library, start).await;
        let path = format!("/books/{book}");
        let dates = ["2026-03-12", "2026-W11", "2026-03", "2026"];
        for (frequency, taken) in [
            ("daily", [true, false, false, false]),
            ("weekly", [true, true, false, false]),
            ("monthly", [true, false, true, false]),
            ("other", [true; 4]),
            ("", [true; 4]),
        ] {
            for (date, taken) in dates.iter().zip(taken) {
                app.patch(&writer, &path, json!({ "issue": { "date": "" } }))
                    .await;
                let edit = json!({ "issue": { "frequency": frequency, "date": date } });
                let (status, answer) = app.patch_any(&writer, &path, edit).await;
                assert_eq!(
                    status == StatusCode::OK,
                    taken,
                    "{frequency} {date} {answer}"
                );
                let now = app.get_json(&writer, &path).await;
                if taken {
                    assert_eq!(now["issue"]["date"], *date);
                } else {
                    assert_eq!(answer["code"], "issue_date_unsuitable");
                    assert_eq!(now["issue"]["date"], Value::Null);
                }
            }
        }
        // It is that of all issues, whose dates stay until someone changes them.
        let edit = json!({ "issue": { "frequency": "daily" } });
        app.patch(&writer, &format!("/books/{other}"), edit).await;
        let now = app.get_json(&writer, &path).await;
        assert_eq!(now["issue"]["frequency"], "daily");
        assert_eq!(now["issue"]["date"], "2026");
        let same = json!({ "issue": { "date": "2026", "number": "1" } });
        assert_eq!(app.patch(&writer, &path, same).await, StatusCode::OK);

        for (edit, code) in [
            (json!({ "date": "2025-W53" }), "issue_date_invalid"),
            (json!({ "date": "12.03.2026" }), "issue_date_invalid"),
            (json!({ "frequency": "often" }), "frequency_unknown"),
        ] {
            let edit = json!({ "issue": edit });
            let (_, answer) = app.patch_any(&writer, &path, edit).await;
            assert_eq!(answer["code"], code);
        }
        let edit = json!({ "series": "", "issue": { "frequency": "daily" } });
        let (_, answer) = app.patch_any(&writer, &path, edit).await;
        assert_eq!(answer["code"], "publication_needed");
    }

    /// Issues of a newspaper and of a magazine, and a volume.
    async fn kiosk(app: &TestApp, writer: &Token, library: Uuid) {
        for (name, number, date, edition) in [
            ("Le Temps", "10", "", ""),
            ("Le Temps", "2", "", ""),
            ("Le Temps", "", "", ""),
            ("Le Temps", "8", "2026-03-12", "Lausanne"),
            ("Le Temps", "8", "2026-03-12", "Genève"),
            ("Le Temps", "8", "2026-03-12", ""),
            ("Le Temps", "10", "2026-03", ""),
            ("Le Temps", "9", "2026-03", ""),
            ("Le Temps", "1", "2026-W01", ""),
        ] {
            let edit = json!({ "type": "newspaper", "series": name, "title": "",
                "issue": { "number": number, "date": date, "edition": edition } });
            issue(app, writer, library, edit).await;
        }
        let edit = json!({ "type": "magazine", "series": "Science", "title": "Dinosaurs",
            "authors": ["Hidden Person"],
            "issue": { "number": "Special 5", "date": "2025-07", "frequency": "monthly" } });
        issue(app, writer, library, edit).await;
        let edit = json!({ "title": "Dune", "series": "Le Temps", "pubdate": "1965-08-01" });
        issue(app, writer, library, edit).await;
    }

    #[sqlx::test]
    async fn issues_are_in_order_and_found_by_what_they_are(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        kiosk(&app, &writer, library).await;
        let expected = [
            "Le Temps, 2026-W01, #1",
            "Le Temps, 2026-03, #9",
            "Le Temps, 2026-03, #10",
            "Le Temps, 2026-03-12, #8",
            "Le Temps, 2026-03-12, #8, Genève",
            "Le Temps, 2026-03-12, #8, Lausanne",
            "Le Temps, #2",
            "Le Temps, #10",
            "Le Temps",
        ];
        let query = "publication=Le+Temps&sort=series";
        assert_eq!(titles(&app, &writer, library, query).await, expected);

        for (query, found) in [
            ("publication=Science", vec!["Dinosaurs"]),
            ("frequency=monthly", vec!["Dinosaurs"]),
            ("frequency=daily", vec![]),
            (
                "published_from=2025-07-01&published_before=2026-01-01&sort=published",
                vec!["Dinosaurs", "Le Temps, 2026-W01, #1"],
            ),
            ("q=lausanne", vec!["Le Temps, 2026-03-12, #8, Lausanne"]),
            ("q=special+5", vec!["Dinosaurs"]),
            ("q=juillet+2025", vec!["Dinosaurs"]),
            ("q=2025-07", vec!["Dinosaurs"]),
            ("q=semaine+1+2026", vec!["Le Temps, 2026-W01, #1"]),
            (
                "q=genève+%2212+mars+2026%22",
                vec!["Le Temps, 2026-03-12, #8, Genève"],
            ),
            (
                "q=lausanne+%2212+March+2026%22",
                vec!["Le Temps, 2026-03-12, #8, Lausanne"],
            ),
            // Nobody is named as the author of an issue.
            ("q=%22hidden+person%22", vec![]),
        ] {
            assert_eq!(
                titles(&app, &writer, library, query).await,
                found,
                "{query}"
            );
        }
        // Something else may follow, which looks like it.
        let found = titles(&app, &writer, library, "q=lausanne+12.03.2026").await;
        assert_eq!(found[0], "Le Temps, 2026-03-12, #8, Lausanne");
        let path = format!("/libraries/{library}/books?published_from=soon");
        assert_eq!(app.get(&writer, &path).await.0, StatusCode::BAD_REQUEST);

        let path = format!("/libraries/{library}/books?publication=Science");
        let found = app.get_json(&writer, &path).await;
        assert_eq!(found["books"][0]["authors"], json!([]));
        let described = json!({ "publication": "Science", "frequency": "monthly", "issn": null,
            "number": "Special 5", "date": "2025-07", "edition": null, "title_built": false });
        assert_eq!(found["books"][0]["issue"], described);
        let found = app
            .get_json(&writer, &format!("/libraries/{library}/search?q=dinosaurs"))
            .await;
        assert_eq!(found["results"][0]["issue"], described);
        let found = app
            .get_json(&writer, &format!("/libraries/{library}/search?q=dune"))
            .await;
        assert_eq!(found["results"][0]["issue"], Value::Null);

        let path = format!("/libraries/{library}/suggestions?field=publications&q=s");
        let found = app.get_json(&writer, &path).await;
        assert_eq!(found["values"], json!(["Science", "Le Temps"]));
        let found = app
            .get_json(&writer, &format!("/libraries/{library}/publications"))
            .await;
        let expected = json!([
            { "name": "Le Temps", "frequency": null, "issn": null, "issues": 9 },
            { "name": "Science", "frequency": "monthly", "issn": null, "issues": 1 }
        ]);
        assert_eq!(found["publications"], expected);
        // The period itself does not count, so that others can be chosen.
        let query = "publication=Le+Temps&published_from=2026-01-01";
        let found = app
            .get_json(&writer, &format!("/libraries/{library}/periods?{query}"))
            .await;
        let expected =
            json!([{ "month": "2025-12", "books": 1 }, { "month": "2026-03", "books": 5 }]);
        assert_eq!(found["months"], expected);
        let stranger = app.user().await;
        for path in ["publications", "periods"] {
            let own = app
                .get(&stranger, &format!("/libraries/{library}/{path}"))
                .await;
            assert_eq!(own.0, StatusCode::FORBIDDEN);
            let none = app.get_json(&stranger, &format!("/{path}")).await;
            assert!(none.as_object().unwrap().values().all(|v| *v == json!([])));
        }

        let feed = app
            .get(&writer, &format!("/opds/libraries/{library}"))
            .await;
        let feed = String::from_utf8(feed.1).unwrap();
        for category in [
            "publication\" term=\"Science\"",
            "frequency\" term=\"monthly\"",
            "issue-number\" term=\"Special 5\"",
            "issue-date\" term=\"2025-07\"",
            "issue-edition\" term=\"Lausanne\"",
        ] {
            let category = format!("<category scheme=\"urn:rayonne:{category}/>");
            assert_eq!(feed.matches(&category).count(), 1, "{category} {feed}");
        }
        assert!(!feed.contains("Hidden Person"));
    }

    #[sqlx::test]
    async fn merging_names_of_a_publication_applies_to_its_issues(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let mut books = Vec::new();
        for (name, frequency) in [("LE TEMPS", "weekly"), ("Le Temps", "")] {
            let edit = json!({ "type": "magazine", "series": name, "title": "",
                "issue": { "number": "1", "date": "2026-W02", "frequency": frequency } });
            books.push(issue(&app, &writer, library, edit).await);
        }
        let view = json!({ "name": "News", "settings": { "mode": "grid", "sort": "series",
            "filters": { "publication": ["LE TEMPS"], "frequency": ["weekly"],
                "published_from": "2026-01-01" } } });
        assert_eq!(app.post(&writer, "/views", view).await, StatusCode::OK);
        let merge = json!({ "field": "series", "names": ["LE TEMPS"], "into": "Le Temps" });
        let path = format!("/libraries/{library}/names/merge");
        assert_eq!(app.post(&writer, &path, merge).await, StatusCode::OK);
        for book in books {
            let now = app.get_json(&writer, &format!("/books/{book}")).await;
            assert_eq!(now["title"], "Le Temps, 2026-W02, #1");
            assert_eq!(now["issue"]["frequency"], "weekly");
        }
        let views = app.get_json(&writer, "/views").await;
        let filters = &views["views"][0]["settings"]["filters"];
        assert_eq!(filters["publication"], json!(["LE TEMPS", "Le Temps"]));
        assert_eq!(filters["published_from"], "2026-01-01");
    }

    #[sqlx::test]
    async fn issues_survive_calibre(pool: PgPool) {
        let app = TestApp::new(pool);
        let (library, back) = (app.library().await, app.library().await);
        let writer = app.member(library, "read_write", false).await;
        let reader = app.member(back, "read_write", false).await;
        kiosk(&app, &writer, library).await;
        let folder = std::env::temp_dir().join(format!("rayonne-issues-{}", Uuid::new_v4()));
        crate::export::export(&app.pool, &app.store, library, &folder)
            .await
            .unwrap();
        // What Calibre shows for a book without authors, and may write.
        let db = rusqlite::Connection::open(folder.join("metadata.db")).unwrap();
        let authors = "SELECT count(*) FROM books_authors_link";
        let authors: i64 = db.query_row(authors, [], |row| row.get(0)).unwrap();
        assert_eq!(authors, 0);
        db.execute_batch(
            "INSERT INTO authors (id, name) VALUES (99, 'Unknown'); \
             INSERT INTO books_authors_link (book, author) SELECT id, 99 FROM books \
             WHERE title <> 'Dune';",
        )
        .unwrap();
        drop(db);
        let exported = CalibreLibrary::open(&folder).unwrap();
        assert!(exported.custom_columns.is_empty());
        let special = exported.books.iter().find(|b| b.title == "Dinosaurs");
        assert_eq!(special.unwrap().series.as_deref(), Some("Science"));
        crate::import::import(&app.pool, &app.store, back, &exported)
            .await
            .unwrap();
        std::fs::remove_dir_all(&folder).ok();

        let list = |who: Token, library: Uuid| {
            let app = &app;
            async move {
                let path = format!("/libraries/{library}/books?sort=series");
                let found = app.get_json(&who, &path).await;
                let books = found["books"].as_array().unwrap().iter();
                let books = books.map(|b| {
                    let authors = b["authors"].as_array().unwrap().len();
                    json!([
                        b["title"],
                        b["type"],
                        b["series"],
                        b["issue"],
                        b["published"],
                        authors
                    ])
                });
                books.collect::<Vec<_>>()
            }
        };
        let (mut before, mut after) = (list(writer, library).await, list(reader, back).await);
        // Calibre gives a series a key to sort it, without its article.
        for books in [&mut before, &mut after] {
            books.sort_by_key(|book| book.to_string());
        }
        assert_eq!(before.len(), 11);
        assert_eq!(before, after);
        let people: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM book_authors l JOIN books b ON b.id = l.book_id \
             WHERE b.library_id = $1",
        )
        .bind(back)
        .fetch_one(&app.pool)
        .await
        .unwrap();
        assert_eq!(people, 0);
    }
}
