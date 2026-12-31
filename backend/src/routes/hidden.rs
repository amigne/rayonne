//! Libraries that someone hides from their own screen. See `auth/hidden.rs`.

use axum::extract::{Path, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::second_factor::confirm;
use super::AppState;
use crate::auth::{self, hidden, SessionUser};
use crate::error::AppError;

const MINUTES: std::ops::RangeInclusive<i16> = 1..=240;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/me/hidden", get(state_now).put(change))
        .route("/me/hidden/show", post(show))
        .route("/me/hidden/hide", post(hide))
        .route("/me/hidden/open", post(open))
        .route("/libraries/:id/hidden", put(add).delete(remove))
}

async fn answer(state: &AppState, user: &auth::AuthUser) -> Result<Json<Value>, AppError> {
    Ok(Json(json!(hidden::state(&state.pool, user).await?)))
}

async fn state_now(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
) -> Result<Json<Value>, AppError> {
    answer(&state, &user).await
}

#[derive(Deserialize)]
struct Delay {
    minutes: i16,
}

/// Counts from the next time that the password is given.
async fn change(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(delay): Json<Delay>,
) -> Result<Json<Value>, AppError> {
    if !MINUTES.contains(&delay.minutes) {
        return Err(AppError::rejected(
            "hidden_minutes",
            "the delay is from 1 to 240 minutes",
        ));
    }
    sqlx::query("UPDATE users SET hidden_minutes = $2 WHERE id = $1")
        .bind(user.id)
        .bind(delay.minutes)
        .execute(&state.pool)
        .await?;
    answer(&state, &user).await
}

#[derive(Deserialize)]
struct Password {
    password: String,
}

/// The answer is the same for those who hide nothing.
async fn show(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(given): Json<Password>,
) -> Result<Json<Value>, AppError> {
    confirm(&state, &user, &given.password).await?;
    hidden::show(&state.pool, &user).await?;
    answer(&state, &user).await
}

async fn hide(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
) -> Result<Json<Value>, AppError> {
    hidden::hide(&state.pool, &user).await?;
    answer(&state, &user).await
}

#[derive(Deserialize)]
struct Open {
    /// Made by the page when it loads.
    page: Uuid,
    /// The library that it shows. Null once it left it.
    library: Option<Uuid>,
    /// The book that it shows, which matters more.
    book: Option<Uuid>,
}

async fn open(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(open): Json<Open>,
) -> Result<Json<Value>, AppError> {
    let what = (open.library, open.book);
    let is_here = hidden::open(&state.pool, &user, open.page, what).await?;
    let Json(mut answer) = answer(&state, &user).await?;
    answer["here"] = json!(is_here);
    Ok(Json(answer))
}

/// Any member can: it changes nothing for the others.
async fn set(
    state: &AppState,
    user: &auth::AuthUser,
    library: Uuid,
    is_hidden: bool,
) -> Result<Json<Value>, AppError> {
    auth::library_access(&state.pool, user, library).await?;
    sqlx::query("UPDATE library_members SET hidden = $3 WHERE user_id = $1 AND library_id = $2")
        .bind(user.id)
        .bind(library)
        .bind(is_hidden)
        .execute(&state.pool)
        .await?;
    answer(state, user).await
}

async fn add(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Path(library): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    set(&state, &user, library, true).await
}

/// Only while it is shown: otherwise, the library does not exist for this session.
async fn remove(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Path(library): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    set(&state, &user, library, false).await
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use sqlx::PgPool;

    use super::*;
    use crate::auth::{hash_password, token_hash};
    use crate::test_support::{TestApp, Token};

    const PASSWORD: &str = "a good password";
    const SECRET: &str = "Zanzibar";

    async fn with_password(app: &TestApp, who: &Token) {
        sqlx::query(
            "UPDATE users SET password_hash = $2 WHERE id = \
             (SELECT user_id FROM sessions WHERE token_hash = $1)",
        )
        .bind(token_hash(&who.0))
        .bind(hash_password(PASSWORD).unwrap())
        .execute(&app.pool)
        .await
        .unwrap();
    }

    /// Another session of the same person.
    async fn another(app: &TestApp, who: &Token) -> Token {
        let token = Token(Uuid::new_v4().to_string());
        sqlx::query(
            "INSERT INTO sessions (token_hash, user_id, expires_at) \
             SELECT $2, user_id, expires_at FROM sessions WHERE token_hash = $1",
        )
        .bind(token_hash(&who.0))
        .bind(token_hash(&token.0))
        .execute(&app.pool)
        .await
        .unwrap();
        token
    }

    async fn later(app: &TestApp, minutes: i32) {
        for change in [
            "UPDATE sessions SET shown_until = shown_until - make_interval(mins => $1)",
            "UPDATE session_pages SET seen_at = seen_at - make_interval(mins => $1)",
        ] {
            sqlx::query(change)
                .bind(minutes)
                .execute(&app.pool)
                .await
                .unwrap();
        }
    }

    async fn names(app: &TestApp, who: &Token) -> Vec<String> {
        let libraries = app.get_json(who, "/libraries").await;
        let libraries = libraries["libraries"].as_array().unwrap().iter();
        libraries
            .map(|l| l["name"].as_str().unwrap().to_string())
            .collect()
    }

    /// A person with a library that all see and a secret one, which has something of
    /// everything.
    struct Home {
        app: TestApp,
        owner: Token,
        open: Uuid,
        secret: Uuid,
        book: Uuid,
    }

    async fn home(pool: PgPool) -> Home {
        let app = TestApp::new(pool);
        let (open, secret) = (app.library().await, app.library().await);
        let owner = app.member(open, "admin", true).await;
        app.join(secret, &owner, "admin", true).await;
        with_password(&app, &owner).await;
        sqlx::query("UPDATE libraries SET name = $2 WHERE id = $1")
            .bind(secret)
            .bind(format!("{SECRET} library"))
            .execute(&app.pool)
            .await
            .unwrap();
        let visible = app.book(open, "EPUB", b"one").await;
        let book = app.book(secret, "EPUB", b"two").await;
        let trashed = app.book(secret, "EPUB", b"three").await;
        let record = |title: &str| {
            json!({ "title": title, "authors": [format!("{title} author")], "tags": [title],
                "series": title, "publisher": title, "comments": title })
        };
        for (id, title) in [(visible, "Plain"), (book, SECRET), (trashed, SECRET)] {
            let path = format!("/books/{id}");
            assert_eq!(
                app.patch(&owner, &path, record(title)).await,
                StatusCode::OK
            );
        }
        let rating = json!({ "criterion": "overall", "rating": 5, "review": SECRET });
        app.put_json(&owner, &format!("/books/{book}/appreciation"), rating)
            .await;
        let note = json!({ "format": "EPUB", "location": { "cfi": "a" }, "note": SECRET });
        app.post(&owner, &format!("/books/{book}/annotations"), note)
            .await;
        app.post(&owner, &format!("/books/{trashed}/trash"), json!({}))
            .await;
        for (name, libraries) in [("Both", vec![open, secret]), (SECRET, vec![secret])] {
            app.post_json(
                &owner,
                "/catalogues",
                json!({ "name": name, "libraries": libraries }),
            )
            .await;
        }
        sqlx::query(
            "INSERT INTO imports (library_id, user_id, source, folder, state, title) \
             SELECT $1, user_id, 'server', '/', 'running', $2 FROM library_members \
             WHERE library_id = $1",
        )
        .bind(secret)
        .bind(SECRET)
        .execute(&app.pool)
        .await
        .unwrap();
        app.program(&owner, Some(&["catalogue"]), Some(&[open, secret]))
            .await;
        Home {
            app,
            owner,
            open,
            secret,
            book,
        }
    }

    impl Home {
        async fn hide(&self) {
            let path = format!("/libraries/{}/hidden", self.secret);
            let status = self.app.put_json(&self.owner, &path, json!({})).await;
            assert_eq!(status, StatusCode::OK);
        }

        async fn show(&self) {
            let given = json!({ "password": PASSWORD });
            let shown = self.app.post_json(&self.owner, "/me/hidden/show", given);
            assert_eq!(shown.await["libraries"], json!([self.secret]));
        }

        async fn sees(&self, who: &Token) -> bool {
            let book = self.app.get(who, &format!("/books/{}", self.book)).await.0;
            let listed = names(&self.app, who).await.len() == 2;
            assert_eq!(book == StatusCode::OK, listed);
            listed
        }

        async fn opened(&self, page: Uuid, library: Option<Uuid>) -> Value {
            let open = json!({ "page": page, "library": library });
            self.app
                .post_json(&self.owner, "/me/hidden/open", open)
                .await
        }
    }

    /// Asks every route that reads something, and gives those that tell of the library.
    async fn leaks(home: &Home, who: &Token) -> Vec<String> {
        let mut told = Vec::new();
        let spec = crate::routes::openapi::spec();
        for (path, operations) in spec["paths"].as_object().unwrap() {
            if operations.get("get").is_none() || path.contains("openapi") || path == "/docs" {
                continue;
            }
            let of_library = path.starts_with("/libraries/{id}") || path == "/opds/libraries/{id}";
            let id = if of_library { home.secret } else { home.book };
            let asked = path
                .replace("{id}", &id.to_string())
                .replace("{format}", "EPUB");
            for query in ["", &format!("?q={SECRET}&library={}", home.secret)] {
                let (status, body) = home.app.get(who, &format!("{asked}{query}")).await;
                let text = String::from_utf8_lossy(&body);
                let names_it = text.contains(&home.secret.to_string()) || text.contains(SECRET);
                // What is about this library alone is refused, as that of someone else.
                let of_it = asked.contains(&id.to_string()) && status == StatusCode::OK;
                if names_it || of_it {
                    told.push(format!("{asked}{query}: {status} {text:.200}"));
                }
            }
        }
        told
    }

    #[sqlx::test]
    async fn no_route_tells_of_a_hidden_library(pool: PgPool) {
        let home = home(pool).await;
        let (app, owner) = (&home.app, &home.owner);
        sqlx::query("UPDATE users SET is_global_admin = true")
            .execute(&app.pool)
            .await
            .unwrap();
        // The check sees what there is to see.
        let before = leaks(&home, owner).await;
        assert!(before.len() > 25, "{before:#?}");
        home.hide().await;
        assert_eq!(leaks(&home, owner).await, Vec::<String>::new());
        assert_eq!(names(app, owner).await, ["Test"]);

        // Nor can it be changed, or anything be put in it.
        let (secret, book) = (home.secret, home.book);
        let catalogue = json!({ "name": "New", "libraries": [secret] });
        for (path, body) in [
            ("/catalogues".to_string(), catalogue),
            (
                format!("/libraries/{secret}/books/trash"),
                json!({ "books": [book] }),
            ),
            (
                format!("/books/{book}/move"),
                json!({ "library": home.open }),
            ),
            (format!("/books/{book}/trash"), json!({})),
            (format!("/libraries/{secret}/export"), json!({})),
            (
                format!("/books/{book}/annotations"),
                json!({ "format": "EPUB", "location": {} }),
            ),
        ] {
            let status = app.post(owner, &path, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        }
        let title = json!({ "title": "Other" });
        let status = app.patch(owner, &format!("/books/{book}"), title).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let path = format!("/libraries/{secret}/hidden");
        assert_eq!(app.delete(owner, &path).await, StatusCode::FORBIDDEN);

        // A catalogue keeps it, although it is changed in the meantime.
        let list = app.get_json(owner, "/catalogues").await;
        let list = list["catalogues"].as_array().unwrap().clone();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["libraries"], json!([home.open]));
        let path = format!("/catalogues/{}", list[0]["id"].as_str().unwrap());
        let renamed = json!({ "name": "Renamed", "libraries": [home.open] });
        assert_eq!(app.put_json(owner, &path, renamed).await, StatusCode::OK);
        home.show().await;
        let list = app.get_json(owner, "/catalogues").await;
        assert_eq!(list["catalogues"].as_array().unwrap().len(), 2);
        assert_eq!(
            list["catalogues"][0]["libraries"].as_array().unwrap().len(),
            2
        );
        assert!(home.sees(owner).await);
        // Shown, it can stop being hidden.
        let path = format!("/libraries/{secret}/hidden");
        assert_eq!(app.delete(owner, &path).await, StatusCode::OK);
        app.post_json(owner, "/me/hidden/hide", json!({})).await;
        assert!(home.sees(owner).await);
    }

    #[sqlx::test]
    async fn only_the_password_shows_them_and_only_here(pool: PgPool) {
        let home = home(pool).await;
        let (app, owner) = (&home.app, &home.owner);
        let other = app.member(home.secret, "read", false).await;
        app.join(home.open, &other, "read", false).await;
        let elsewhere = another(app, owner).await;
        let program = app.program(owner, Some(&["catalogue"]), None).await;
        let old = app.program(owner, None, Some(&[home.secret])).await;
        home.hide().await;
        for who in [owner, &elsewhere, &program] {
            assert!(!home.sees(who).await);
        }
        assert_eq!(names(app, &old).await, Vec::<String>::new());
        // Nothing changes for the others.
        assert!(home.sees(&other).await);

        // Those who hide nothing get the same answers.
        with_password(app, &other).await;
        let state = app.get_json(owner, "/me/hidden").await;
        assert_eq!(state, app.get_json(&other, "/me/hidden").await);
        let show = "/me/hidden/show";
        for who in [owner, &other] {
            let (status, answer) = app.post_any(who, show, json!({ "password": "no" })).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(answer["code"], "wrong_password");
        }
        // The session goes on.
        assert!(!home.sees(owner).await);
        home.show().await;
        let state = app
            .post_json(&other, show, json!({ "password": PASSWORD }))
            .await;
        assert_eq!(state["libraries"], json!([]));
        assert!(state["seconds_left"].as_i64().unwrap() > 290);

        assert!(home.sees(owner).await);
        for who in [&elsewhere, &program] {
            assert!(!home.sees(who).await);
        }
        for path in ["/me/hidden", "/me/hidden/show"] {
            let status = app.post(&old, path, json!({ "password": PASSWORD })).await;
            assert!(!status.is_success(), "{path}");
        }

        // Attempts are slowed down.
        app.post_json(owner, "/me/hidden/hide", json!({})).await;
        assert!(!home.sees(owner).await);
        let mut last = StatusCode::OK;
        for _ in 0..20 {
            last = app.post(owner, show, json!({ "password": "no" })).await;
        }
        assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
        let right = json!({ "password": PASSWORD });
        assert_eq!(
            app.post(owner, show, right).await,
            StatusCode::TOO_MANY_REQUESTS
        );
    }

    #[sqlx::test]
    async fn they_hide_again_unless_a_page_has_them_open(pool: PgPool) {
        let home = home(pool).await;
        let (app, owner) = (&home.app, &home.owner);
        home.hide().await;
        let wrong = json!({ "minutes": 0 });
        let status = app.put_json(owner, "/me/hidden", wrong).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        home.show().await;
        later(app, 4).await;
        assert!(home.sees(owner).await);
        later(app, 2).await;
        assert!(!home.sees(owner).await);

        let delay = json!({ "minutes": 20 });
        assert_eq!(
            app.put_json(owner, "/me/hidden", delay).await,
            StatusCode::OK
        );
        home.show().await;
        later(app, 19).await;
        assert!(home.sees(owner).await);

        // Two pages have it open at the end of the delay.
        let (one, two) = (Uuid::new_v4(), Uuid::new_v4());
        home.opened(one, Some(home.secret)).await;
        home.opened(two, Some(home.secret)).await;
        later(app, 2).await;
        let state = home.opened(one, Some(home.secret)).await;
        assert_eq!(state["seconds_left"], Value::Null);
        assert_eq!(state["libraries"], json!([home.secret]));
        assert!(home.sees(owner).await);
        home.opened(two, Some(home.secret)).await;
        home.opened(one, None).await;
        assert!(home.sees(owner).await);
        // The last one leaves it: it cannot come back.
        home.opened(two, Some(home.open)).await;
        assert!(!home.sees(owner).await);
        let state = home.opened(two, Some(home.secret)).await;
        assert_eq!(state["libraries"], json!([]));
        assert!(!home.sees(owner).await);

        // A page that says nothing any more was closed.
        home.show().await;
        later(app, 19).await;
        home.opened(one, Some(home.secret)).await;
        later(app, 2).await;
        assert!(home.sees(owner).await);
        later(app, 1).await;
        assert!(!home.sees(owner).await);

        // At once, whatever is open.
        home.show().await;
        home.opened(one, Some(home.secret)).await;
        let state = app.post_json(owner, "/me/hidden/hide", json!({})).await;
        assert_eq!(state, app.get_json(owner, "/me/hidden").await);
        assert!(!home.sees(owner).await);
        home.opened(one, Some(home.secret)).await;
        assert!(!home.sees(owner).await);
    }

    #[sqlx::test]
    async fn books_move_there_and_links_follow(pool: PgPool) {
        let home = home(pool).await;
        let (app, owner) = (&home.app, &home.owner);
        home.hide().await;
        home.show().await;
        let export = format!("/libraries/{}/export", home.secret);
        let link = app.post_json(owner, &export, json!({})).await;
        let link = format!("/exports/{}", link["ticket"].as_str().unwrap());
        let moved = app.book(home.open, "EPUB", b"four").await;
        let to = json!({ "library": home.secret });
        app.post_json(owner, &format!("/books/{moved}/move"), to)
            .await;
        let path = format!("/books/{moved}");
        assert_eq!(app.get(owner, &path).await.0, StatusCode::OK);
        app.post_json(owner, "/me/hidden/hide", json!({})).await;
        assert_eq!(app.get(owner, &path).await.0, StatusCode::FORBIDDEN);
        // A link that was made in the meantime is over.
        assert_eq!(app.get(owner, &link).await.0, StatusCode::BAD_REQUEST);
        home.show().await;
        assert_eq!(app.get(owner, &link).await.0, StatusCode::OK);
    }
}
