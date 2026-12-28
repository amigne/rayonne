//! The people who made a comic, with what each of them did.
//!
//! All of them are found by the search and by the filter of authors. Only the main
//! ones are named as authors: those who wrote or drew it, and those whose role is
//! not known.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::import::upsert_named;
use crate::routes::edit::author_sort;

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum Role {
    Writer,
    Artist,
    Inker,
    Colorist,
    Letterer,
    CoverArtist,
    Translator,
}

/// Names by role, in the order that people chose.
pub type Roles = BTreeMap<Role, Vec<String>>;

/// SQL that gives the roles of the book `b`, as a [`Roles`].
pub const OF_BOOK: &str = "(SELECT COALESCE(jsonb_object_agg(r.role, r.names), '{}') FROM \
     (SELECT br.role, jsonb_agg(a.name ORDER BY br.position) AS names FROM book_roles br \
      JOIN authors a ON a.id = br.author_id WHERE br.book_id = b.id GROUP BY br.role) r)";

impl Role {
    pub const ALL: [Self; 7] = [
        Self::Writer,
        Self::Artist,
        Self::Inker,
        Self::Colorist,
        Self::Letterer,
        Self::CoverArtist,
        Self::Translator,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Writer => "writer",
            Self::Artist => "artist",
            Self::Inker => "inker",
            Self::Colorist => "colorist",
            Self::Letterer => "letterer",
            Self::CoverArtist => "cover_artist",
            Self::Translator => "translator",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.name() == name)
    }

    /// In English, for the columns of Calibre.
    pub fn title(self) -> &'static str {
        match self {
            Self::Writer => "Writers",
            Self::Artist => "Artists",
            Self::Inker => "Inkers",
            Self::Colorist => "Colorists",
            Self::Letterer => "Letterers",
            Self::CoverArtist => "Cover artists",
            Self::Translator => "Translators",
        }
    }

    /// Element of `ComicInfo.xml`.
    pub fn element(self) -> &'static str {
        match self {
            Self::Writer => "Writer",
            Self::Artist => "Penciller",
            Self::Inker => "Inker",
            Self::Colorist => "Colorist",
            Self::Letterer => "Letterer",
            Self::CoverArtist => "CoverArtist",
            Self::Translator => "Translator",
        }
    }

    pub fn is_main(self) -> bool {
        matches!(self, Self::Writer | Self::Artist)
    }
}

fn add(names: &mut Vec<String>, name: &str) {
    if !names.iter().any(|n| n == name) {
        names.push(name.to_string());
    }
}

/// The authors, then those who wrote or drew it and are not among them yet.
pub fn with_main(mut authors: Vec<String>, roles: &Roles) -> Vec<String> {
    for name in roles
        .iter()
        .filter(|(r, _)| r.is_main())
        .flat_map(|(_, n)| n)
    {
        add(&mut authors, name);
    }
    authors
}

/// Who a book has after an edit of its authors, of its roles, or of both.
pub async fn edited(
    db: &mut PgConnection,
    book: Uuid,
    authors: Option<Vec<String>>,
    roles: Option<Roles>,
) -> sqlx::Result<(Vec<String>, Roles)> {
    let known: Vec<(String, Role)> = sqlx::query_as(
        "SELECT a.name, r.role FROM book_roles r JOIN authors a ON a.id = r.author_id \
         WHERE r.book_id = $1 ORDER BY r.role, r.position",
    )
    .bind(book)
    .fetch_all(&mut *db)
    .await?;
    let roles = match (roles, &authors) {
        (Some(roles), _) => roles,
        // Someone who is no longer an author neither wrote nor drew it.
        (None, authors) => {
            let mut roles = Roles::new();
            for (name, role) in &known {
                if !role.is_main() || authors.as_ref().is_none_or(|a| a.contains(name)) {
                    roles.entry(*role).or_default().push(name.clone());
                }
            }
            roles
        }
    };
    let authors = match authors {
        Some(authors) => authors,
        // Those whose role is not known stay.
        None => {
            let current: Vec<String> = sqlx::query_scalar(
                "SELECT a.name FROM book_authors l JOIN authors a ON a.id = l.author_id \
                 WHERE l.book_id = $1 AND l.main ORDER BY l.position",
            )
            .bind(book)
            .fetch_all(&mut *db)
            .await?;
            let had_role = |name: &String| known.iter().any(|(n, _)| n == name);
            let main = |name: &String| roles.iter().any(|(r, n)| r.is_main() && n.contains(name));
            let kept = current.into_iter();
            kept.filter(|name| main(name) || !had_role(name)).collect()
        }
    };
    Ok((with_main(authors, &roles), roles))
}

/// Replaces the people of a book. `authors` has all the main ones.
pub async fn store(
    db: &mut PgConnection,
    library: Uuid,
    book: Uuid,
    authors: &[String],
    roles: &Roles,
) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM book_authors WHERE book_id = $1")
        .bind(book)
        .execute(&mut *db)
        .await?;
    let mut people = authors.to_vec();
    for name in roles.values().flatten() {
        add(&mut people, name);
    }
    // Of the authors, then of the roles. Written together, so that the search follows once.
    let mut ids = Vec::with_capacity(people.len());
    let (mut played, mut held, mut positions) = (Vec::new(), Vec::new(), Vec::new());
    for name in &people {
        let id = upsert_named(&mut *db, "authors", library, name).await?;
        ids.push(id);
        for (role, names) in roles {
            if let Some(position) = names.iter().position(|n| n == name) {
                played.push(id);
                held.push(role.name());
                positions.push(position as i32);
            }
        }
    }
    sqlx::query(
        "INSERT INTO book_authors (book_id, author_id, position, main) \
         SELECT $1, n.id, n.position - 1, n.position <= $3 \
         FROM unnest($2::uuid[]) WITH ORDINALITY AS n (id, position)",
    )
    .bind(book)
    .bind(ids)
    .bind(authors.len() as i64)
    .execute(&mut *db)
    .await?;
    sqlx::query(
        "INSERT INTO book_roles (book_id, author_id, role, position) \
         SELECT $1, n.* FROM unnest($2::uuid[], $3::text[], $4::int[]) n",
    )
    .bind(book)
    .bind(played)
    .bind(held)
    .bind(positions)
    .execute(&mut *db)
    .await?;
    Ok(())
}

/// What a book is sorted by, from its authors.
pub fn sort_key(authors: &[String]) -> String {
    let sorts: Vec<String> = authors.iter().map(|name| author_sort(name)).collect();
    sorts.join(" & ")
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};
    use sqlx::PgPool;

    use super::*;
    use crate::calibre::CalibreLibrary;
    use crate::test_support::{image, zip, TestApp, Token};

    async fn people(app: &TestApp, who: &Token, book: Uuid) -> Value {
        let book = app.get_json(who, &format!("/books/{book}")).await;
        json!([book["authors"], book["roles"]])
    }

    #[test]
    fn names_are_those_of_the_api() {
        for role in Role::ALL {
            assert_eq!(json!(role), role.name());
            assert_eq!(Role::from_name(role.name()), Some(role));
        }
    }

    #[sqlx::test]
    async fn a_comic_is_added_with_its_people(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let info = "<ComicInfo><Title>Nemo</Title><Writer>Zoe, Ada</Writer>\
            <Penciller>Bob, Zoe</Penciller><Inker>Bob</Inker><Colorist>Cleo, Al</Colorist>\
            <Letterer>Dan</Letterer><CoverArtist>Eve</CoverArtist><Translator>Flo</Translator>\
            <Editor>Nobody</Editor></ComicInfo>";
        let page = image(::image::ImageFormat::Png, 4, 4);
        let described = zip(&[("1.png", &page), ("ComicInfo.xml", info.as_bytes())]);
        let bare = zip(&[("2.png", &page)]);
        for (name, data) in [("a.cbz", described), ("b.cbz", bare)] {
            let sent = app.upload(&writer, library, name, &data).await;
            assert_eq!(sent, StatusCode::OK);
        }
        let path = format!("/libraries/{library}/books?sort=added");
        let list = app.get_json(&writer, &path).await;
        let ids = [0, 1].map(|i| list["books"][i]["id"].as_str().unwrap().parse().unwrap());
        let expected = json!([["Zoe", "Ada", "Bob"], { "writer": ["Zoe", "Ada"],
            "artist": ["Bob", "Zoe"], "inker": ["Bob"], "colorist": ["Cleo", "Al"],
            "letterer": ["Dan"], "cover_artist": ["Eve"], "translator": ["Flo"] }]);
        assert_eq!(people(&app, &writer, ids[0]).await, expected);
        assert_eq!(people(&app, &writer, ids[1]).await, json!([[], {}]));
        assert_eq!(list["books"][0]["authors"], expected[0]);

        // Everyone is found, in the filters as in the search.
        for name in ["Ada", "Bob", "Cleo", "Flo"] {
            for query in [
                format!("books?author={name}"),
                format!("books?q={name}"),
                format!("search?q={name}"),
            ] {
                let path = format!("/libraries/{library}/{query}");
                let found = app.get_json(&writer, &path).await;
                let books = found.get("books").unwrap_or(&found["results"]);
                assert_eq!(books.as_array().unwrap().len(), 1, "{query}");
            }
        }
        let feed = app
            .get(&writer, &format!("/opds/libraries/{library}"))
            .await;
        let feed = String::from_utf8(feed.1).unwrap();
        let count = |text: &str| feed.matches(text).count();
        assert_eq!(
            (count("<author>"), count("<contributor>")),
            (3, 5),
            "{feed}"
        );
    }

    #[sqlx::test]
    async fn people_and_roles_are_edited(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let book = app.book(library, "CBZ", b"x").await;
        let path = format!("/books/{book}");
        for (edit, authors, roles) in [
            // As the comics that exist already.
            (
                json!({ "authors": ["Ada", "Bob"] }),
                json!(["Ada", "Bob"]),
                json!({}),
            ),
            // Those without a role stay.
            (
                json!({ "roles": { "artist": ["Cleo", " Bob ", "Cleo", ""], "colorist": ["Dan"],
                    "inker": [] } }),
                json!(["Ada", "Bob", "Cleo"]),
                json!({ "artist": ["Cleo", "Bob"], "colorist": ["Dan"] }),
            ),
            (
                json!({ "authors": ["Cleo", "Eve"] }),
                json!(["Cleo", "Eve"]),
                json!({ "artist": ["Cleo"], "colorist": ["Dan"] }),
            ),
            // Not among the authors any more, once they did something else.
            (
                json!({ "roles": { "letterer": ["Cleo"], "writer": ["Zoe"] } }),
                json!(["Eve", "Zoe"]),
                json!({ "letterer": ["Cleo"], "writer": ["Zoe"] }),
            ),
            (
                json!({ "authors": [], "roles": { "writer": ["Zoe", "Al"], "artist": ["Al"] } }),
                json!(["Zoe", "Al"]),
                json!({ "writer": ["Zoe", "Al"], "artist": ["Al"] }),
            ),
            (json!({ "roles": {} }), json!([]), json!({})),
        ] {
            let status = app.patch(&writer, &path, edit.clone()).await;
            assert_eq!(status, StatusCode::OK, "{edit}");
            let now = people(&app, &writer, book).await;
            assert_eq!(now, json!([authors, roles]), "{edit}");
        }
        let unknown = json!({ "roles": { "editor": ["Ada"] } });
        assert!(app.patch(&writer, &path, unknown).await.is_client_error());
        let reader = app.member(library, "read", true).await;
        let status = app.patch(&reader, &path, json!({ "roles": {} })).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[sqlx::test]
    async fn merging_a_person_applies_to_all_their_roles(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let book = app.book(library, "CBZ", b"x").await;
        let edit = json!({ "roles": { "writer": ["Moebius"], "artist": ["J. Giraud", "Ada"],
            "inker": ["Ada", "Giraud", "J. Giraud"], "colorist": ["Giraud"] } });
        app.patch(&writer, &format!("/books/{book}"), edit).await;
        let merge = json!({ "field": "authors", "names": ["J. Giraud", "Giraud"],
            "into": "Moebius" });
        let path = format!("/libraries/{library}/names/merge");
        assert_eq!(app.post(&writer, &path, merge).await, StatusCode::OK);
        let expected = json!([["Moebius", "Ada"], { "writer": ["Moebius"],
            "artist": ["Moebius", "Ada"], "inker": ["Ada", "Moebius"], "colorist": ["Moebius"] }]);
        assert_eq!(people(&app, &writer, book).await, expected);

        // Of two people who only coloured, neither becomes an author.
        let edit = json!({ "authors": [], "roles": { "colorist": ["Al", "Alan"] } });
        app.patch(&writer, &format!("/books/{book}"), edit).await;
        let merge = json!({ "field": "authors", "names": ["Al"], "into": "Alan" });
        app.post(&writer, &path, merge).await;
        let expected = json!([[], { "colorist": ["Alan"] }]);
        assert_eq!(people(&app, &writer, book).await, expected);
    }

    #[sqlx::test]
    async fn people_survive_calibre(pool: PgPool) {
        let app = TestApp::new(pool);
        let (library, back) = (app.library().await, app.library().await);
        let writer = app.member(library, "read_write", false).await;
        let reader = app.member(back, "read", false).await;
        let mut sent = Vec::new();
        for edit in [
            json!({ "title": "A", "authors": ["Zoe", "Known, Un", "Ada"], "roles": {
                "writer": ["Zoe"], "artist": ["Bob", "Ada"], "inker": ["Dan", "Ada"],
                "colorist": ["Smith, Jr. & Co", "Ada"], "cover_artist": ["Bob"] } }),
            // Links that were made in another order than that of the names.
            json!({ "title": "B", "roles": { "colorist": ["Ada", "Smith, Jr. & Co"] } }),
            json!({ "title": "C", "authors": ["Eve"] }),
        ] {
            let book = app
                .book(library, "CBZ", edit["title"].as_str().unwrap().as_bytes())
                .await;
            let status = app.patch(&writer, &format!("/books/{book}"), edit).await;
            assert_eq!(status, StatusCode::OK);
            sent.push(people(&app, &writer, book).await);
        }

        let folder = std::env::temp_dir().join(format!("rayonne-roles-{}", Uuid::new_v4()));
        crate::export::export(&app.pool, &app.store, library, &folder)
            .await
            .unwrap();
        let exported = CalibreLibrary::open(&folder).unwrap();
        let db = rusqlite::Connection::open(folder.join("metadata.db")).unwrap();
        let labels: Vec<String> = db
            .prepare("SELECT label FROM custom_columns ORDER BY label")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        // Only the roles that someone has.
        let roles = [
            "artist",
            "colorist",
            "cover_artist",
            "inker",
            "type",
            "writer",
        ];
        assert_eq!(labels, roles.map(|role| format!("rayonne_{role}")));
        let authors = |title: &str| -> Vec<String> {
            let book = exported.books.iter().find(|b| b.title == title);
            book.unwrap().authors.clone()
        };
        assert_eq!(authors("A"), ["Zoe", "Known, Un", "Ada", "Bob"]);
        assert!(!authors("B").iter().any(|name| name == "Ada"));

        crate::import::import(&app.pool, &app.store, back, &exported)
            .await
            .unwrap();
        std::fs::remove_dir_all(&folder).ok();
        let list = app
            .get_json(&reader, &format!("/libraries/{back}/books"))
            .await;
        for (i, sent) in sent.iter().enumerate() {
            let id = list["books"][i]["id"].as_str().unwrap().parse().unwrap();
            assert_eq!(people(&app, &reader, id).await, *sent);
        }
    }
}
