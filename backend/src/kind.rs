//! What a document is: a book, a comic, a newspaper or a magazine.
//!
//! The format of its files says it when it is added. After that, only people change it.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Book,
    /// Manga included.
    Comic,
    Newspaper,
    Magazine,
}

impl Kind {
    pub const ALL: [Self; 4] = [Self::Book, Self::Comic, Self::Newspaper, Self::Magazine];

    pub fn name(self) -> &'static str {
        match self {
            Self::Book => "book",
            Self::Comic => "comic",
            Self::Newspaper => "newspaper",
            Self::Magazine => "magazine",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// What a new document with files in these formats most likely is. Nothing
    /// tells newspapers and magazines from books.
    pub fn of_formats<'a>(formats: impl IntoIterator<Item = &'a str>) -> Self {
        let mut formats = formats.into_iter().peekable();
        let comic = formats.peek().is_some() && formats.all(|f| matches!(f, "CBZ" | "CBR"));
        if comic {
            Self::Comic
        } else {
            Self::Book
        }
    }

    /// Whether it comes out regularly, with a new number each time.
    pub fn is_periodical(self) -> bool {
        matches!(self, Self::Newspaper | Self::Magazine)
    }
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};
    use sqlx::PgPool;
    use uuid::Uuid;

    use super::*;
    use crate::calibre::CalibreLibrary;
    use crate::test_support::{epub, image, pdf, zip, TestApp, Token};

    async fn kind(app: &TestApp, who: &Token, book: Uuid) -> Value {
        app.get_json(who, &format!("/books/{book}")).await["type"].clone()
    }

    /// Titles by type, in the order of the titles.
    async fn listed(app: &TestApp, who: &Token, library: Uuid, query: &str) -> Vec<Value> {
        let path = format!("/libraries/{library}/books?{query}");
        let found = app.get_json(who, &path).await;
        let books = found["books"].as_array().unwrap().iter();
        books.map(|b| json!([b["title"], b["type"]])).collect()
    }

    async fn titled(app: &TestApp, library: Uuid, title: &str, kind: Kind) -> Uuid {
        let book = app.book(library, "PDF", title.as_bytes()).await;
        sqlx::query("UPDATE books SET title = $2, kind = $3 WHERE id = $1")
            .bind(book)
            .bind(title)
            .bind(kind)
            .execute(&app.pool)
            .await
            .unwrap();
        book
    }

    #[test]
    fn only_archives_of_images_are_comics() {
        for (formats, kind) in [
            (&["CBZ"][..], Kind::Comic),
            (&["CBR", "CBZ"], Kind::Comic),
            (&["CBZ", "PDF"], Kind::Book),
            (&["EPUB"], Kind::Book),
            (&["PDF"], Kind::Book),
            (&[], Kind::Book),
        ] {
            assert_eq!(Kind::of_formats(formats.iter().copied()), kind);
        }
    }

    #[test]
    fn names_are_those_of_the_api() {
        for kind in Kind::ALL {
            assert_eq!(serde_json::json!(kind), kind.name());
            assert_eq!(Kind::from_name(kind.name()), Some(kind));
        }
        assert_eq!(Kind::from_name("Book"), None);
    }

    #[sqlx::test]
    async fn existing_documents_follow_the_rule_for_new_ones(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let mut books = Vec::new();
        for formats in [&["CBZ"][..], &["CBR", "CBZ"], &["CBZ", "PDF"], &["EPUB"]] {
            let book = app.book(library, formats[0], b"x").await;
            for format in &formats[1..] {
                sqlx::query(
                    "INSERT INTO book_formats (book_id, format, original_name) VALUES ($1, $2, 'x')",
                )
                .bind(book)
                .bind(format)
                .execute(&app.pool)
                .await
                .unwrap();
            }
            books.push(book);
        }
        sqlx::query("DELETE FROM book_formats WHERE book_id = $1")
            .bind(books[3])
            .execute(&app.pool)
            .await
            .unwrap();
        // As before the migration.
        sqlx::query("ALTER TABLE books DROP COLUMN kind CASCADE")
            .execute(&app.pool)
            .await
            .unwrap();
        let migration = include_str!("../migrations/0032_document_types.sql");
        sqlx::raw_sql(migration).execute(&app.pool).await.unwrap();
        let kinds: Vec<Kind> =
            sqlx::query_scalar("SELECT kind FROM books ORDER BY array_position($1, id)")
                .bind(&books)
                .fetch_all(&app.pool)
                .await
                .unwrap();
        assert_eq!(kinds, [Kind::Comic, Kind::Comic, Kind::Book, Kind::Book]);
    }

    #[sqlx::test]
    async fn files_choose_the_type_of_new_documents_only(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let page = image(::image::ImageFormat::Png, 4, 4);
        let comic = zip(&[("1.png", &page)]);
        for (name, content) in [
            ("a.cbz", &comic),
            ("b.epub", &epub(&["One"])),
            ("c.pdf", &pdf(&["Sheet"])),
        ] {
            let sent = app.upload(&writer, library, name, content).await;
            assert_eq!(sent, StatusCode::OK, "{name}");
        }
        let formats = |found: Value| -> Vec<Value> {
            let books = found["books"].as_array().unwrap().iter();
            books.map(|b| json!([b["formats"][0], b["type"]])).collect()
        };
        let path = format!("/libraries/{library}/books?sort=added");
        let found = formats(app.get_json(&writer, &path).await);
        let expected = [["CBZ", "comic"], ["EPUB", "book"], ["PDF", "book"]];
        assert_eq!(json!(found), json!(expected));

        // A person knows better, whatever happens to the files.
        let book = app.book(library, "EPUB", b"x").await;
        let edit = json!({ "type": "magazine" });
        let path = format!("/books/{book}");
        assert_eq!(app.patch(&writer, &path, edit).await, StatusCode::OK);
        let files = format!("{path}/formats?replace=true&elsewhere=true");
        for (name, content) in [("a.cbz", &comic), ("a.epub", &epub(&["Two"]))] {
            let (status, answer) = app.send_file(&writer, &files, name, content).await;
            assert_eq!(status, StatusCode::OK, "{answer}");
        }
        assert_eq!(kind(&app, &writer, book).await, "magazine");
    }

    #[sqlx::test]
    async fn changing_the_type_keeps_the_rest(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let book = titled(&app, library, "Dune", Kind::Book).await;
        let path = format!("/books/{book}");
        let edit = json!({ "authors": ["Frank Herbert"], "series": "Dune", "series_index": 1.0,
            "identifiers": [{ "type": "isbn", "val": "9780441172719" }] });
        app.patch(&writer, &path, edit).await;
        let before = app.get_json(&writer, &path).await;
        for kind in ["newspaper", "comic", "magazine", "book"] {
            let edit = json!({ "type": kind });
            assert_eq!(app.patch(&writer, &path, edit).await, StatusCode::OK);
            let mut now = app.get_json(&writer, &path).await;
            assert_eq!(now["type"], kind);
            // Catalogues of books are not asked about the news.
            let books = kind == "book" || kind == "comic";
            assert_eq!(now["sources"].as_array().unwrap().is_empty(), !books);
            now["sources"] = before["sources"].clone();
            // It is completed again, as what it is.
            assert_eq!(now["completion"]["state"], "waiting");
            assert_eq!(now["completion"]["origins"]["type"]["origin"], "person");
            now["completion"] = before["completion"].clone();
            now["type"] = json!("book");
            assert_eq!(now, before);
        }
        let status = app.patch(&writer, &path, json!({ "type": "scroll" })).await;
        assert!(status.is_client_error());
        let reader = app.member(library, "read", true).await;
        let status = app.patch(&reader, &path, json!({ "type": "comic" })).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[sqlx::test]
    async fn several_types_are_changed_at_once_by_writers(pool: PgPool) {
        let app = TestApp::new(pool);
        let (library, other) = (app.library().await, app.library().await);
        let one = titled(&app, library, "One", Kind::Book).await;
        let two = titled(&app, library, "Two", Kind::Book).await;
        let trashed = titled(&app, library, "Trashed", Kind::Book).await;
        let hidden = titled(&app, other, "Hidden", Kind::Book).await;
        let writer = app.member(library, "read_write", false).await;
        app.post(&writer, &format!("/books/{trashed}/trash"), json!({}))
            .await;
        let path = format!("/libraries/{library}/books/type");
        let change = json!({ "type": "newspaper", "books": [one, trashed, hidden] });

        for who in [
            app.user().await,
            app.member(library, "read", true).await,
            app.member(other, "admin", true).await,
        ] {
            let status = app.put_json(&who, &path, change.clone()).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
        }
        assert_eq!(kind(&app, &writer, one).await, "book");

        assert_eq!(app.put_json(&writer, &path, change).await, StatusCode::OK);
        let kinds: Vec<(String, Kind)> =
            sqlx::query_as("SELECT title, kind FROM books ORDER BY title")
                .fetch_all(&app.pool)
                .await
                .unwrap();
        let changed: Vec<&str> = kinds
            .iter()
            .filter(|(_, kind)| *kind == Kind::Newspaper)
            .map(|(title, _)| title.as_str())
            .collect();
        assert_eq!(changed, ["One"]);

        // All those of the filters, without a list.
        let filtered = format!("{path}?type=book&format=PDF");
        let change = json!({ "type": "magazine" });
        app.put_json(&writer, &filtered, change).await;
        assert_eq!(kind(&app, &writer, one).await, "newspaper");
        assert_eq!(kind(&app, &writer, two).await, "magazine");

        let many = json!({ "type": "book", "books": vec![one; 5001] });
        let status = app.put_json(&writer, &path, many).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let entries: Vec<Value> = sqlx::query_scalar(
            "SELECT details FROM audit_log WHERE action = 'book.type' \
             AND outcome = 'success' ORDER BY id",
        )
        .fetch_all(&app.pool)
        .await
        .unwrap();
        let expected = [
            json!({ "type": "newspaper", "books": 1 }),
            json!({ "type": "magazine", "books": 1 }),
        ];
        assert_eq!(entries, expected);
    }

    #[sqlx::test]
    async fn types_are_filtered_alone_or_with_the_rest(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        for (title, kind) in [
            ("Atlas", Kind::Book),
            ("Bone", Kind::Comic),
            ("Courier", Kind::Newspaper),
            ("Discover", Kind::Magazine),
        ] {
            titled(&app, library, title, kind).await;
        }
        let reader = app.member(library, "read", false).await;
        for (query, expected) in [
            (
                "",
                json!([
                    ["Atlas", "book"],
                    ["Bone", "comic"],
                    ["Courier", "newspaper"],
                    ["Discover", "magazine"]
                ]),
            ),
            ("type=comic", json!([["Bone", "comic"]])),
            (
                "type=newspaper&type=magazine",
                json!([["Courier", "newspaper"], ["Discover", "magazine"]]),
            ),
            (
                "type=newspaper&type=magazine&q=discover",
                json!([["Discover", "magazine"]]),
            ),
            ("type=book&format=CBZ", json!([])),
        ] {
            let found = listed(&app, &reader, library, query).await;
            assert_eq!(json!(found), expected, "{query}");
        }
        let path = format!("/libraries/{library}/books?type=scroll");
        assert_eq!(app.get(&reader, &path).await.0, StatusCode::BAD_REQUEST);

        let path = format!("/libraries/{library}/search?q=bone&type=comic");
        let found = app.get_json(&reader, &path).await;
        assert_eq!(found["results"][0]["type"], "comic");
        let path = format!("/libraries/{library}/suggestions?field=types&q=");
        let found = app.get_json(&reader, &path).await;
        let types = json!(["book", "comic", "magazine", "newspaper"]);
        assert_eq!(found["values"], types);
        let path = format!("/opds/libraries/{library}");
        let feed = String::from_utf8(app.get(&reader, &path).await.1).unwrap();
        let category = "<category scheme=\"urn:rayonne:type\" term=\"comic\"/>";
        assert_eq!(feed.matches(category).count(), 1, "{feed}");

        let view = json!({ "name": "News", "settings": { "mode": "grid", "sort": "title",
            "filters": { "type": ["newspaper", "magazine"] } } });
        assert_eq!(app.post(&reader, "/views", view).await, StatusCode::OK);
        let views = app.get_json(&reader, "/views").await;
        let kept = &views["views"][0]["settings"]["filters"]["type"];
        assert_eq!(*kept, json!(["newspaper", "magazine"]));
    }

    #[sqlx::test]
    async fn types_survive_calibre_next_to_a_column_with_their_name(pool: PgPool) {
        let app = TestApp::new(pool);
        let (library, back) = (app.library().await, app.library().await);
        for kind in Kind::ALL {
            titled(&app, library, kind.name(), kind).await;
        }
        // Someone has a column with this label, and other values in it.
        sqlx::query(
            "WITH c AS (INSERT INTO custom_columns (library_id, label, name, datatype, \
             display, normalized) VALUES ($1, 'rayonne_type', 'Mine', 'text', '{}', true) \
             RETURNING id) \
             INSERT INTO custom_column_values (column_id, book_id, value, position) \
             SELECT c.id, b.id, 'magazine', 0 FROM c, books b",
        )
        .bind(library)
        .execute(&app.pool)
        .await
        .unwrap();

        let folder = std::env::temp_dir().join(format!("rayonne-types-{}", Uuid::new_v4()));
        crate::export::export(&app.pool, &app.store, library, &folder)
            .await
            .unwrap();
        let exported = CalibreLibrary::open(&folder).unwrap();
        crate::import::import(&app.pool, &app.store, back, &exported)
            .await
            .unwrap();
        std::fs::remove_dir_all(&folder).ok();
        let reader = app.member(back, "read", false).await;
        for book in listed(&app, &reader, back, "").await {
            assert_eq!(book[0], book[1]);
        }
        let columns: Vec<(String, String)> =
            sqlx::query_as("SELECT label, name FROM custom_columns WHERE library_id = $1")
                .bind(back)
                .fetch_all(&app.pool)
                .await
                .unwrap();
        assert_eq!(columns, [("rayonne_type".into(), "Mine".into())]);
        let values: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT v.value FROM custom_column_values v \
             JOIN books b ON b.id = v.book_id WHERE b.library_id = $1",
        )
        .bind(back)
        .fetch_all(&app.pool)
        .await
        .unwrap();
        assert_eq!(values, ["magazine"]);
    }
}
