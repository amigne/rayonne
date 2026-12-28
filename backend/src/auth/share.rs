//! The share of each person in the work of the server.
//!
//! All requests share a few connections to the database. Some take long in large libraries,
//! and PostgreSQL goes on with a query when the person leaves: without a share, whoever sends
//! many of them stops the others.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{MatchedPath, Request};
use axum::http::request::Parts;
use axum::http::Method;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

use super::rights;
use crate::error::AppError;

/// Requests of one person at the same time. Others wait. A browser rarely has more.
const MAX_AT_ONCE: usize = 6;
const PATIENCE: Duration = Duration::from_secs(30);

type Shares = HashMap<Uuid, Arc<Semaphore>>;
static SHARES: Mutex<Option<Shares>> = Mutex::new(None);

/// Where a request keeps its place until its end.
#[derive(Clone, Default)]
struct Place(Arc<Mutex<Option<OwnedSemaphorePermit>>>);

/// Requests that wait for a file or for another server, and only ask the database for a few
/// rows. They have their own limits.
fn is_apart(method: &Method, path: &str) -> bool {
    matches!(
        (method.as_str(), path),
        ("POST", "/libraries/:id/books" | "/books/:id/formats")
            | ("GET" | "PUT", "/books/:id/cover")
            | (
                "GET",
                "/books/:id/formats/:format" | "/books/:id/formats/:format/read"
            )
            | (
                "GET",
                "/books/:id/formats/:format/pages" | "/books/:id/formats/:format/pages/:page"
            )
            | ("GET" | "POST", "/books/:id/proposals")
            | (
                "GET",
                "/books/:id/proposals/covers/:source/:cover"
                    | "/recommendations/covers/:source/:cover"
            )
    )
}

/// Middleware of the API: a request goes on until its end, even if the client leaves, since
/// its queries do. Only then does it give its place back.
pub async fn keep(path: MatchedPath, mut request: Request, next: Next) -> Response {
    if is_apart(request.method(), rights::below_api(path.as_str())) {
        return next.run(request).await;
    }
    let place = Place::default();
    request.extensions_mut().insert(place.clone());
    let work = async move {
        let response = next.run(request).await;
        drop(place.0.lock().unwrap().take());
        response
    };
    match tokio::spawn(work).await {
        Ok(response) => response,
        Err(e) => AppError::Internal(e.to_string()).into_response(),
    }
}

/// Waits for a place for this person, without a connection to the database.
pub async fn take(parts: &Parts, person: Uuid) -> Result<(), AppError> {
    let Some(place) = parts.extensions.get::<Place>() else {
        return Ok(());
    };
    // Several parts of a request ask who sent it.
    if place.0.lock().unwrap().is_some() {
        return Ok(());
    }
    let share = {
        let mut shares = SHARES.lock().unwrap();
        let shares = shares.get_or_insert_default();
        // Those that nobody uses.
        shares.retain(|id, share| *id == person || Arc::strong_count(share) > 1);
        let new = || Arc::new(Semaphore::new(MAX_AT_ONCE));
        shares.entry(person).or_insert_with(new).clone()
    };
    let permit = tokio::time::timeout(PATIENCE, share.acquire_owned()).await;
    let permit = permit.map_err(|_| AppError::TooManyRequests)?;
    *place.0.lock().unwrap() = Some(permit.map_err(anyhow::Error::from)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::routing::get;
    use axum::Router;
    use tokio::sync::Notify;
    use tower::ServiceExt;

    use super::*;

    #[tokio::test]
    async fn one_person_does_not_take_all_the_places() {
        let (busy, other) = (Uuid::new_v4(), Uuid::new_v4());
        let (started, end) = (Arc::new(Semaphore::new(0)), Arc::new(Semaphore::new(0)));
        let done = Arc::new(Notify::new());
        let work = {
            let (started, end, done) = (started.clone(), end.clone(), done.clone());
            move |request: Request| async move {
                let parts = request.into_parts().0;
                let person = parts.headers["person"].to_str().unwrap().parse().unwrap();
                // Twice, as some routes do.
                take(&parts, person).await?;
                take(&parts, person).await?;
                started.add_permits(1);
                end.acquire().await.unwrap().forget();
                done.notify_one();
                Ok::<_, AppError>(())
            }
        };
        let router = Router::new()
            .route("/api/slow", get(work))
            .route_layer(axum::middleware::from_fn(keep));
        let send = |who: Uuid| {
            let request = Request::get("/api/slow").header("person", who.to_string());
            let request = request.body(Body::empty()).unwrap();
            tokio::spawn(router.clone().oneshot(request))
        };
        let begun = |n: usize| {
            let started = started.clone();
            async move {
                let wait = started.acquire_many(n as u32);
                let wait = tokio::time::timeout(Duration::from_millis(500), wait).await;
                wait.map(|places| places.unwrap().forget()).is_ok()
            }
        };
        let sent: Vec<_> = (0..MAX_AT_ONCE).map(|_| send(busy)).collect();
        assert!(begun(MAX_AT_ONCE).await);
        // Those who leave do not make room: their work goes on.
        sent.iter().for_each(|request| request.abort());
        let next = send(busy);
        assert!(!begun(1).await);
        send(other);
        assert!(begun(1).await);
        // The end of a work does.
        end.add_permits(MAX_AT_ONCE + 2);
        done.notified().await;
        assert!(begun(1).await);
        assert!(next.await.unwrap().unwrap().status().is_success());
    }
}
