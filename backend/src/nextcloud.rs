//! Agreement of a user on the page of their own Nextcloud, with its Login Flow v2:
//! <https://docs.nextcloud.com/server/latest/developer_manual/client_apis/LoginFlow/>.
//!
//! Nextcloud gives an app password, which opens its WebDAV server. It is kept here, in
//! memory, for the analysis. An import then takes it (see [`crate::imports`]). Otherwise,
//! Nextcloud is asked to delete it: failure, cancellation or nothing at all.
//!
//! An agreement can still come after a cancellation, since the page of Nextcloud stays
//! open. So it is waited for until the end, to delete the password it would create.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::{Client, StatusCode, Url};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use tokio::time::Instant;
use uuid::Uuid;

use crate::error::AppError;
use crate::webdav::{self, WebDavSource};

/// Agreements that one user can have in progress, cancelled ones included.
const MAX_PER_USER: usize = 5;
const MAX_ANSWER_BYTES: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(20);

struct Times {
    /// Between two questions to Nextcloud.
    poll: Duration,
    /// How long Nextcloud waits for an agreement.
    sign_in: Duration,
    /// How long an agreement is kept without being used.
    idle: Duration,
}

pub struct Agreements {
    all: Mutex<HashMap<Uuid, Arc<Agreement>>>,
    times: Times,
}

impl Default for Agreements {
    fn default() -> Self {
        Self {
            all: Mutex::default(),
            times: Times {
                poll: Duration::from_secs(2),
                sign_in: Duration::from_secs(20 * 60),
                idle: Duration::from_secs(15 * 60),
            },
        }
    }
}

struct Agreement {
    user: Uuid,
    server: Server,
    state: tokio::sync::Mutex<State>,
    cancelled: AtomicBool,
    in_use: AtomicBool,
    used: Mutex<Instant>,
}

impl Agreement {
    /// One that is being changed still goes on.
    fn has_ended(&self) -> bool {
        let state = self.state.try_lock();
        state.is_ok_and(|state| matches!(&*state, State::Ended(..)))
    }
}

enum State {
    Waiting,
    Granted(Login),
    /// Why, and whether no app password is left in Nextcloud.
    Ended(End, bool),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    Refused,
    /// Too late, cancelled, or already used.
    Over,
    NotNextcloud,
}

impl From<End> for AppError {
    fn from(end: End) -> Self {
        match end {
            End::Refused => {
                AppError::rejected("nextcloud_refused", "Nextcloud did not give the access")
            }
            End::Over => over(),
            End::NotNextcloud => not_nextcloud(),
        }
    }
}

fn over() -> AppError {
    AppError::rejected("nextcloud_over", "this agreement is over: sign in again")
}

fn not_nextcloud() -> AppError {
    AppError::rejected(
        "nextcloud_not_found",
        "no Nextcloud answers at this address",
    )
}

struct Login {
    name: String,
    password: String,
    /// Identifier of the account, which can differ from the name used to sign in.
    id: String,
}

/// What the browser needs: where to agree, and what to ask about later.
pub struct Started {
    pub ticket: Uuid,
    pub login: String,
}

impl Agreements {
    /// Asks a Nextcloud for the page where the user agrees.
    pub async fn start(
        self: &Arc<Self>,
        user: Uuid,
        address: &str,
        local_hosts: &[String],
    ) -> Result<Started, AppError> {
        self.start_at(user, webdav::https_url(address)?, local_hosts)
            .await
    }

    async fn start_at(
        self: &Arc<Self>,
        user: Uuid,
        base: Url,
        local_hosts: &[String],
    ) -> Result<Started, AppError> {
        self.make_room(user)?;
        let client = webdav::connect(&base, local_hosts).await?;
        let (server, login) = Server::start(client, base).await?;
        let agreement = Arc::new(Agreement {
            user,
            server,
            state: tokio::sync::Mutex::new(State::Waiting),
            cancelled: AtomicBool::new(false),
            in_use: AtomicBool::new(false),
            used: Mutex::new(Instant::now()),
        });
        let ticket = Uuid::new_v4();
        self.make_room(user)?;
        let mut all = self.all.lock().unwrap();
        // Only the last one is of use.
        for other in all.values().filter(|a| a.user == user && !a.busy()) {
            let other = other.clone();
            tokio::spawn(async move { other.end(End::Over).await });
        }
        all.insert(ticket, agreement.clone());
        drop(all);
        tokio::spawn(self.clone().follow(ticket, agreement));
        Ok(Started { ticket, login })
    }

    fn make_room(&self, user: Uuid) -> Result<(), AppError> {
        let mut all = self.all.lock().unwrap();
        let full = |all: &HashMap<Uuid, Arc<Agreement>>| {
            all.values().filter(|a| a.user == user).count() >= MAX_PER_USER
        };
        if full(&all) {
            // Those that ended are only there to tell how.
            all.retain(|_, a| a.user != user || !a.has_ended());
        }
        if full(&all) {
            return Err(AppError::TooManyRequests);
        }
        Ok(())
    }

    /// Waits for the agreement, then for its end.
    async fn follow(self: Arc<Self>, ticket: Uuid, agreement: Arc<Agreement>) {
        let limit = Instant::now() + self.times.sign_in;
        loop {
            tokio::time::sleep(self.times.poll).await;
            if !agreement.ask(Instant::now() >= limit).await {
                break;
            }
        }
        loop {
            let unused = agreement.used.lock().unwrap().elapsed();
            if matches!(&*agreement.state.lock().await, State::Ended(..)) {
                break;
            }
            if unused >= self.times.idle && !agreement.busy() {
                agreement.end(End::Over).await;
                break;
            }
            let left = self.times.idle.saturating_sub(unused);
            tokio::time::sleep(left.max(self.times.poll)).await;
        }
        // Long enough to tell the user how it ended, unless it was cancelled.
        if !agreement.cancelled.load(Ordering::SeqCst) {
            tokio::time::sleep(self.times.idle).await;
        }
        self.all.lock().unwrap().remove(&ticket);
    }

    /// That of someone else is like one that does not exist.
    fn find(&self, ticket: Uuid, user: Uuid) -> Option<Arc<Agreement>> {
        let all = self.all.lock().unwrap();
        all.get(&ticket).filter(|a| a.user == user).cloned()
    }

    /// Whether the user has agreed. Fails once this cannot happen any more.
    pub async fn granted(&self, ticket: Uuid, user: Uuid) -> Result<bool, AppError> {
        let agreement = self.find(ticket, user).ok_or_else(over)?;
        let state = agreement.state.lock().await;
        match &*state {
            _ if agreement.cancelled.load(Ordering::SeqCst) => Err(over()),
            State::Waiting => Ok(false),
            State::Granted(_) => {
                agreement.touch();
                Ok(true)
            }
            State::Ended(end, _) => Err((*end).into()),
        }
    }

    /// Ends an agreement, and tells whether no app password is left in Nextcloud.
    pub async fn cancel(&self, ticket: Uuid, user: Uuid) -> Result<bool, AppError> {
        let Some(agreement) = self.find(ticket, user) else {
            // After a restart, the password is lost, and may still work.
            return Ok(false);
        };
        if agreement.busy() {
            return Err(webdav::busy());
        }
        Ok(agreement.end(End::Over).await)
    }

    /// How to download from Nextcloud, for an analysis.
    pub async fn open(
        &self,
        ticket: Uuid,
        user: Uuid,
        remote_path: &str,
    ) -> Result<(WebDavSource, Use), AppError> {
        let agreement = self.find(ticket, user).ok_or_else(over)?;
        let state = agreement.state.lock().await;
        let source = match &*state {
            State::Granted(login) => agreement.server.source(login, remote_path),
            State::Waiting => return Err(over()),
            State::Ended(end, _) => return Err((*end).into()),
        };
        if agreement.in_use.swap(true, Ordering::SeqCst) {
            return Err(webdav::busy());
        }
        drop(state);
        Ok((source, Use { agreement }))
    }

    /// Gives the access to an import, once `keep` has saved it. From then on, the import
    /// has to have the app password deleted. If `keep` fails, nothing changes.
    pub async fn hand_over<T>(
        &self,
        ticket: Uuid,
        user: Uuid,
        remote_path: &str,
        keep: impl AsyncFnOnce(WebDavSource, String) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let agreement = self.find(ticket, user).ok_or_else(over)?;
        let mut state = agreement.state.lock().await;
        let State::Granted(login) = &*state else {
            return Err(over());
        };
        if agreement.busy() {
            return Err(webdav::busy());
        }
        let source = agreement.server.source(login, remote_path);
        let kept = keep(source, agreement.server.base.to_string()).await?;
        *state = State::Ended(End::Over, true);
        Ok(kept)
    }
}

/// Asks a Nextcloud to delete an app password, and tells whether it does not work any
/// more.
pub async fn delete_password(
    base: &Url,
    name: &str,
    password: &str,
    local_hosts: &[String],
) -> bool {
    match webdav::connect(base, local_hosts).await {
        Ok(client) => delete(&client, base, name, password).await,
        Err(_) => false,
    }
}

/// While this exists, the agreement is not ended. It also covers requests that stop
/// half-way, when the browser goes away.
pub struct Use {
    agreement: Arc<Agreement>,
}

impl Use {
    /// Deletes the app password if it does not work.
    pub async fn finish(self, refused: bool) {
        if refused {
            self.agreement.end(End::Refused).await;
        }
    }
}

impl Drop for Use {
    fn drop(&mut self) {
        self.agreement.touch();
        self.agreement.in_use.store(false, Ordering::SeqCst);
    }
}

impl Agreement {
    fn busy(&self) -> bool {
        self.in_use.load(Ordering::SeqCst)
    }

    fn touch(&self) {
        *self.used.lock().unwrap() = Instant::now();
    }

    /// Asks Nextcloud once, and tells whether to ask again.
    async fn ask(&self, last: bool) -> bool {
        // Kept during the request, so that a cancellation knows how it ends.
        let mut state = self.state.lock().await;
        if !matches!(&*state, State::Waiting) {
            return false;
        }
        *state = match self.server.poll().await {
            Poll::Waiting if last => State::Ended(End::Over, true),
            Poll::Waiting => return true,
            Poll::Refused => State::Ended(End::Refused, true),
            Poll::Unreadable => State::Ended(End::NotNextcloud, false),
            Poll::Granted(mut login) => {
                let id = self.server.account(&login).await;
                let cancelled = self.cancelled.load(Ordering::SeqCst);
                match id {
                    Ok(id) if !cancelled => {
                        login.id = id;
                        self.touch();
                        State::Granted(login)
                    }
                    id => {
                        let deleted = self.server.delete(&login).await;
                        State::Ended(id.err().unwrap_or(End::Over), deleted)
                    }
                }
            }
        };
        false
    }

    /// Deletes the app password, and tells whether none is left.
    async fn end(&self, end: End) -> bool {
        self.cancelled.store(true, Ordering::SeqCst);
        let mut state = self.state.lock().await;
        let deleted = match &*state {
            // `ask` goes on, for an agreement that would come later.
            State::Waiting => return true,
            State::Ended(_, deleted) => return *deleted,
            State::Granted(login) => self.server.delete(login).await,
        };
        *state = State::Ended(end, deleted);
        deleted
    }
}

/// One Nextcloud, and the sign-in that it started.
struct Server {
    client: Client,
    base: Url,
    poll: Url,
    token: String,
}

enum Poll {
    Waiting,
    Refused,
    /// It agreed, but what it gave cannot be used.
    Unreadable,
    Granted(Login),
}

#[derive(Deserialize)]
struct Start {
    poll: StartPoll,
    login: String,
}

#[derive(Deserialize)]
struct StartPoll {
    token: String,
    endpoint: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Grant {
    login_name: String,
    app_password: String,
}

#[derive(Deserialize)]
struct Ocs {
    ocs: OcsData,
}

#[derive(Deserialize)]
struct OcsData {
    data: Account,
}

#[derive(Deserialize)]
struct Account {
    id: String,
}

/// Reads a short answer in JSON.
async fn json<T: DeserializeOwned>(mut answer: reqwest::Response) -> Option<T> {
    let mut body = Vec::new();
    while let Some(piece) = answer.chunk().await.ok()? {
        if body.len() + piece.len() > MAX_ANSWER_BYTES {
            return None;
        }
        body.extend_from_slice(&piece);
    }
    serde_json::from_slice(&body).ok()
}

/// Address of a page of Nextcloud, which can be in a folder of its server.
fn page(base: &Url, parts: &[&str]) -> Url {
    let mut url = base.clone();
    if let Ok(mut segments) = url.path_segments_mut() {
        segments.pop_if_empty().extend(parts);
    }
    url
}

impl Server {
    /// Also gives the address of the page where the user agrees.
    async fn start(client: Client, mut base: Url) -> Result<(Self, String), AppError> {
        base.set_query(None);
        base.set_fragment(None);
        let url = page(&base, &["index.php", "login", "v2"]);
        let answer = client.post(url).timeout(TIMEOUT).send().await;
        let answer = answer.map_err(|_| webdav::unreachable())?;
        if !answer.status().is_success() {
            return Err(not_nextcloud());
        }
        let start: Start = json(answer).await.ok_or_else(not_nextcloud)?;
        // The browser opens one and the server the other: both stay on this site, and
        // so in HTTPS.
        let same_site = |text: &str| {
            let url = Url::parse(text).ok();
            url.filter(|url| url.origin() == base.origin())
        };
        let login = same_site(&start.login).ok_or_else(not_nextcloud)?;
        let poll = same_site(&start.poll.endpoint).ok_or_else(not_nextcloud)?;
        let server = Self {
            client,
            base,
            poll,
            token: start.poll.token,
        };
        Ok((server, login.into()))
    }

    /// Nextcloud answers 404 until the user agrees, then gives the password once.
    async fn poll(&self) -> Poll {
        let request = self.client.post(self.poll.clone()).timeout(TIMEOUT);
        let Ok(answer) = request.form(&[("token", &self.token)]).send().await else {
            return Poll::Waiting;
        };
        match answer.status() {
            StatusCode::FORBIDDEN => Poll::Refused,
            status if status.is_success() => match json::<Grant>(answer).await {
                Some(grant) => Poll::Granted(Login {
                    name: grant.login_name,
                    password: grant.app_password,
                    id: String::new(),
                }),
                None => Poll::Unreadable,
            },
            _ => Poll::Waiting,
        }
    }

    async fn account(&self, login: &Login) -> Result<String, End> {
        let url = page(&self.base, &["ocs", "v1.php", "cloud", "user"]);
        let request = self.client.get(url).timeout(TIMEOUT);
        let answer = request
            .basic_auth(&login.name, Some(&login.password))
            .header("OCS-APIRequest", "true")
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|_| End::NotNextcloud)?;
        match answer.status() {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(End::Refused),
            status if status.is_success() => {
                let account: Option<Ocs> = json(answer).await;
                account.map(|a| a.ocs.data.id).ok_or(End::NotNextcloud)
            }
            _ => Err(End::NotNextcloud),
        }
    }

    fn source(&self, login: &Login, remote_path: &str) -> WebDavSource {
        let files = ["remote.php", "dav", "files", &login.id];
        WebDavSource {
            url: page(&self.base, &files).into(),
            username: login.name.clone(),
            password: login.password.clone(),
            remote_path: remote_path.to_string(),
        }
    }

    async fn delete(&self, login: &Login) -> bool {
        delete(&self.client, &self.base, &login.name, &login.password).await
    }
}

/// Whether the app password does not work any more.
async fn delete(client: &Client, base: &Url, name: &str, password: &str) -> bool {
    let url = page(base, &["ocs", "v2.php", "core", "apppassword"]);
    let answer = client
        .delete(url)
        .timeout(TIMEOUT)
        .basic_auth(name, Some(password))
        .header("OCS-APIRequest", "true")
        .send()
        .await;
    // 401: the user deleted it already.
    let deleted = answer.is_ok_and(|answer| {
        answer.status().is_success() || answer.status() == StatusCode::UNAUTHORIZED
    });
    if !deleted {
        tracing::warn!("Nextcloud did not delete the app password of an import");
    }
    deleted
}

#[cfg(test)]
mod tests {
    use axum::extract::State as Shared;
    use axum::http::{HeaderMap, Uri};
    use axum::routing::{any, delete, get, post};
    use axum::{Form, Json, Router};
    use serde_json::{json, Value};

    use super::*;

    /// What the simulated Nextcloud answers, and what it saw.
    #[derive(Default)]
    struct Fake {
        polled: Option<StatusCode>,
        account: Option<StatusCode>,
        deletion: Option<StatusCode>,
        elsewhere: bool,
        agent: String,
        deleted: usize,
        downloads: Vec<String>,
    }

    type Seen = Arc<Mutex<Fake>>;

    /// `me@example.org` with the password `app-secret`.
    fn signed_in(headers: &HeaderMap) -> bool {
        headers
            .get("authorization")
            .is_some_and(|value| value == "Basic bWVAZXhhbXBsZS5vcmc6YXBwLXNlY3JldA==")
    }

    async fn nextcloud() -> (Seen, Url) {
        let seen = Seen::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = Url::parse(&format!("http://localhost:{port}/cloud")).unwrap();
        let site = base.to_string();
        let start = move |Shared(seen): Shared<Seen>, headers: HeaderMap| async move {
            let mut seen = seen.lock().unwrap();
            seen.agent = headers["user-agent"].to_str().unwrap().to_string();
            let site = if seen.elsewhere {
                "https://example.org"
            } else {
                &site
            };
            Json(json!({
                "poll": { "token": "poll-token", "endpoint": format!("{site}/login/v2/poll") },
                "login": format!("{site}/login/v2/flow/abc"),
            }))
        };
        let poll = |Shared(seen): Shared<Seen>, Form(form): Form<HashMap<String, String>>| async move {
            assert_eq!(form["token"], "poll-token");
            let mut seen = seen.lock().unwrap();
            let status = seen.polled.unwrap_or(StatusCode::NOT_FOUND);
            if status == StatusCode::OK {
                // Given once.
                seen.polled = None;
            }
            let body = json!({ "server": "https://elsewhere.example.org",
                "loginName": "me@example.org", "appPassword": "app-secret" });
            (status, Json(body))
        };
        let account = |Shared(seen): Shared<Seen>, headers: HeaderMap| async move {
            assert!(signed_in(&headers) && headers["ocs-apirequest"] == "true");
            let status = seen.lock().unwrap().account.unwrap_or(StatusCode::OK);
            (
                status,
                Json(json!({ "ocs": { "meta": {}, "data": { "id": "id 1" } } })),
            )
        };
        let end = |Shared(seen): Shared<Seen>, headers: HeaderMap| async move {
            assert!(signed_in(&headers) && headers["ocs-apirequest"] == "true");
            let mut seen = seen.lock().unwrap();
            seen.deleted += 1;
            seen.deletion.unwrap_or(StatusCode::OK)
        };
        let files = |Shared(seen): Shared<Seen>, headers: HeaderMap, uri: Uri| async move {
            assert!(signed_in(&headers));
            seen.lock().unwrap().downloads.push(uri.path().to_string());
            StatusCode::NOT_FOUND
        };
        let app = Router::new()
            .route("/cloud/index.php/login/v2", post(start))
            .route("/cloud/login/v2/poll", post(poll))
            .route("/cloud/ocs/v1.php/cloud/user", get(account))
            .route("/cloud/ocs/v2.php/core/apppassword", delete(end))
            .route("/cloud/remote.php/*path", any(files))
            .with_state(seen.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (seen, base)
    }

    fn agreements(sign_in: u64, idle: u64) -> Arc<Agreements> {
        Arc::new(Agreements {
            all: Mutex::default(),
            times: Times {
                poll: Duration::from_millis(10),
                sign_in: Duration::from_millis(sign_in),
                idle: Duration::from_millis(idle),
            },
        })
    }

    const LONG: u64 = 60_000;

    fn local() -> Vec<String> {
        vec!["localhost".to_string()]
    }

    fn code<T>(result: Result<T, AppError>) -> &'static str {
        match result {
            Err(AppError::Rejected(code, _)) => code,
            Err(e) => panic!("{e:?}"),
            Ok(_) => "",
        }
    }

    async fn until(what: impl Fn() -> bool) {
        for _ in 0..500 {
            if what() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("this did not happen");
    }

    /// Waits for the end of the sign-in, and gives its code, empty if it worked.
    async fn outcome(all: &Agreements, ticket: Uuid, user: Uuid) -> &'static str {
        for _ in 0..500 {
            match all.granted(ticket, user).await {
                Ok(false) => tokio::time::sleep(Duration::from_millis(10)).await,
                other => return code(other),
            }
        }
        panic!("still waiting");
    }

    #[tokio::test]
    async fn one_agreement_serves_the_analysis_and_the_import() {
        let (seen, base) = nextcloud().await;
        let (all, user) = (agreements(LONG, LONG), Uuid::new_v4());
        let started = all.start_at(user, base.clone(), &local()).await.unwrap();
        assert_eq!(started.login, format!("{base}/login/v2/flow/abc"));
        // The name that Nextcloud shows for the app password.
        assert_eq!(seen.lock().unwrap().agent, "Rayonne");
        let ticket = started.ticket;
        assert!(!all.granted(ticket, user).await.unwrap());
        assert_eq!(
            code(all.open(ticket, user, "/Books").await),
            "nextcloud_over"
        );

        seen.lock().unwrap().polled = Some(StatusCode::OK);
        assert_eq!(outcome(&all, ticket, user).await, "");
        let other = Uuid::new_v4();
        assert_eq!(code(all.granted(ticket, other).await), "nextcloud_over");
        assert_eq!(
            code(all.open(ticket, other, "/Books").await),
            "nextcloud_over"
        );
        assert!(!all.cancel(ticket, other).await.unwrap());

        for _ in 0..2 {
            let (source, using) = all.open(ticket, user, "/Books").await.unwrap();
            // The identifier of the account, not the name used to sign in.
            assert_eq!(source.url, format!("{base}/remote.php/dav/files/id%201"));
            assert_eq!(source.username, "me@example.org");
            assert_eq!(code(all.cancel(ticket, user).await), "webdav_busy");
            assert_eq!(code(all.open(ticket, user, "/Books").await), "webdav_busy");
            let taken = all.hand_over(ticket, user, "/Books", async |_, _| Ok(()));
            assert_eq!(code(taken.await), "webdav_busy");
            using.finish(false).await;
        }

        // The import could not start: the access can still be used.
        let refuse = async |_, _| Err::<(), _>(webdav::busy());
        let taken = all.hand_over(ticket, user, "/Books", refuse).await;
        assert_eq!(code(taken), "webdav_busy");
        let keep = async |source: WebDavSource, base: String| Ok((source.password, base));
        let taken = all.hand_over(ticket, user, "/Books", keep).await.unwrap();
        assert_eq!(taken, ("app-secret".to_string(), base.to_string()));
        // From then on, the import deletes it.
        assert!(all.cancel(ticket, user).await.unwrap());
        assert_eq!(seen.lock().unwrap().deleted, 0);
        assert_eq!(
            code(all.open(ticket, user, "/Books").await),
            "nextcloud_over"
        );
        assert!(delete_password(&base, "me@example.org", "app-secret", &local()).await);
        assert_eq!(seen.lock().unwrap().deleted, 1);
        assert!(!delete_password(&base, "me@example.org", "app-secret", &[]).await);
    }

    #[tokio::test]
    async fn the_download_uses_the_address_of_the_account() {
        let (seen, base) = nextcloud().await;
        let (all, user) = (agreements(LONG, LONG), Uuid::new_v4());
        seen.lock().unwrap().polled = Some(StatusCode::OK);
        let started = all.start_at(user, base, &local()).await.unwrap();
        assert_eq!(outcome(&all, started.ticket, user).await, "");
        let open = all.open(started.ticket, user, "/My books");
        let (source, _using) = open.await.unwrap();
        let url = Url::parse(&source.url).unwrap();
        let answer = webdav::fetch_from(&url, &source, &local(), 1000, ()).await;
        assert_eq!(code(answer), "webdav_no_library");
        assert_eq!(
            seen.lock().unwrap().downloads,
            ["/cloud/remote.php/dav/files/id%201/My%20books/metadata.db"]
        );
    }

    #[tokio::test]
    async fn the_app_password_is_deleted_whatever_happens() {
        let user = Uuid::new_v4();
        let grant = |seen: &Seen| seen.lock().unwrap().polled = Some(StatusCode::OK);
        let deleted = |seen: &Seen| seen.lock().unwrap().deleted;

        // Cancelled.
        let (seen, base) = nextcloud().await;
        let all = agreements(LONG, LONG);
        grant(&seen);
        let ticket = all
            .start_at(user, base.clone(), &local())
            .await
            .unwrap()
            .ticket;
        assert_eq!(outcome(&all, ticket, user).await, "");
        assert!(all.cancel(ticket, user).await.unwrap());
        assert_eq!(deleted(&seen), 1);

        // Cancelled, and only then accepted.
        let (seen, base) = nextcloud().await;
        let ticket = all
            .start_at(user, base.clone(), &local())
            .await
            .unwrap()
            .ticket;
        assert!(all.cancel(ticket, user).await.unwrap());
        assert_eq!(code(all.granted(ticket, user).await), "nextcloud_over");
        grant(&seen);
        until(|| deleted(&seen) == 1).await;

        // Replaced by another one.
        let (seen, base) = nextcloud().await;
        grant(&seen);
        let ticket = all
            .start_at(user, base.clone(), &local())
            .await
            .unwrap()
            .ticket;
        assert_eq!(outcome(&all, ticket, user).await, "");
        all.start_at(user, base.clone(), &local()).await.unwrap();
        until(|| deleted(&seen) == 1).await;

        // Nothing happens, and it is then forgotten.
        let (seen, base) = nextcloud().await;
        let all = agreements(LONG, 300);
        grant(&seen);
        let ticket = all
            .start_at(user, base.clone(), &local())
            .await
            .unwrap()
            .ticket;
        assert_eq!(outcome(&all, ticket, user).await, "");
        until(|| deleted(&seen) == 1).await;
        until(|| all.all.lock().unwrap().is_empty()).await;

        // Nextcloud does not delete it, and the user is told so.
        let (seen, base) = nextcloud().await;
        let all = agreements(LONG, LONG);
        grant(&seen);
        seen.lock().unwrap().deletion = Some(StatusCode::BAD_GATEWAY);
        let ticket = all.start_at(user, base, &local()).await.unwrap().ticket;
        assert_eq!(outcome(&all, ticket, user).await, "");
        assert!(!all.cancel(ticket, user).await.unwrap());
        assert!(!all.cancel(ticket, user).await.unwrap());
    }

    #[tokio::test]
    async fn refusals_and_delays_are_told_apart() {
        let (seen, base) = nextcloud().await;
        let user = Uuid::new_v4();
        let ask = async |sign_in, change: &dyn Fn(&mut Fake)| {
            *seen.lock().unwrap() = Fake::default();
            change(&mut seen.lock().unwrap());
            let all = agreements(sign_in, LONG);
            let ticket = all.start_at(user, base.clone(), &local()).await?.ticket;
            Ok::<_, AppError>(outcome(&all, ticket, user).await)
        };
        let refused = ask(LONG, &|f| f.polled = Some(StatusCode::FORBIDDEN)).await;
        assert_eq!(refused.unwrap(), "nextcloud_refused");
        assert_eq!(ask(50, &|_| ()).await.unwrap(), "nextcloud_over");
        // Accepted, but the password does not work: it is deleted at once.
        let useless = |f: &mut Fake| {
            f.polled = Some(StatusCode::OK);
            f.account = Some(StatusCode::UNAUTHORIZED);
        };
        assert_eq!(ask(LONG, &useless).await.unwrap(), "nextcloud_refused");
        assert_eq!(seen.lock().unwrap().deleted, 1);
        // Pages of another site are not opened.
        assert_eq!(
            code(ask(LONG, &|f| f.elsewhere = true).await),
            "nextcloud_not_found"
        );
    }

    #[tokio::test]
    async fn wrong_addresses_are_refused() {
        let (_, base) = nextcloud().await;
        let (all, user) = (agreements(LONG, LONG), Uuid::new_v4());
        let elsewhere = base.join("/other").unwrap();
        let start = all.start_at(user, elsewhere, &local()).await;
        assert_eq!(code(start), "nextcloud_not_found");
        // Hosts of the local network, unless they are allowed.
        let start = all.start_at(user, base.clone(), &[]).await;
        assert_eq!(code(start), "webdav_unreachable");
        for address in ["http://example.org", "cloud", "javascript:alert(1)"] {
            assert_eq!(code(all.start(user, address, &[]).await), "webdav_address");
        }
        for _ in 0..MAX_PER_USER {
            all.start_at(user, base.clone(), &local()).await.unwrap();
        }
        let more = all.start_at(user, base, &local()).await;
        assert!(matches!(more, Err(AppError::TooManyRequests)));
        // Those that ended leave their place.
        let (_, base) = nextcloud().await;
        let all = agreements(10, LONG);
        for _ in 0..MAX_PER_USER {
            all.start_at(user, base.clone(), &local()).await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        all.start_at(user, base, &local()).await.unwrap();
    }

    #[test]
    fn answers_of_nextcloud_are_read() {
        let value: Value = json!({ "ocs": { "meta": { "status": "ok" }, "data": { "id": "a" } } });
        let account: Ocs = serde_json::from_value(value).unwrap();
        assert_eq!(account.ocs.data.id, "a");
    }
}
