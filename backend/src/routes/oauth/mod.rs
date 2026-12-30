//! Lets people connect an AI assistant by signing in to Rayonne, instead of copying a token:
//! the part of OAuth 2.1 that the Model Context Protocol asks for. See `docs/mcp.md`.
//!
//! It is written here because no maintained library in Rust makes such a server: `oxide-auth`,
//! the nearest, has had no version since 2024, and knows neither the documents of assistants
//! nor the replacement of refresh tokens. It only has what assistants need: a code with a
//! proof (PKCE, S256), then the refresh of tokens.
//!
//! The page that asks the person, `/oauth/authorize`, is of the interface. Their session is
//! not in a cookie: another site cannot answer in their place.

mod clients;
mod secrets;
#[cfg(test)]
mod tests;

use axum::extract::rejection::FormRejection;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Form, Json, Router};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use reqwest::Url;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tower_http::cors::{AllowOrigin, Any, CorsLayer};
use uuid::Uuid;

pub use clients::Clients;
use clients::{Client, Destination};
use secrets::{Given, Proof};

use super::{mcp, tokens, AppState};
use crate::audit;
use crate::auth::{self, rights::Right, AuthUser, SessionUser};
use crate::error::AppError;
use crate::settings;

/// Each person, each connection, and all those that nobody knows together.
pub const REQUESTS_EACH_MINUTE: u32 = 30;

/// What an assistant can be given. No tool deletes for good, nor reads personal data.
const RIGHTS: [Right; 6] = [
    Right::Catalogue,
    Right::ReadOnline,
    Right::Download,
    Right::Add,
    Right::Edit,
    Right::Trash,
];
/// What it needs to be of use. The person chooses the others by themselves.
const USUAL: [Right; 2] = [Right::Catalogue, Right::ReadOnline];

const RESOURCE: &str = "/api/mcp";
const RESOURCE_METADATA: &str = "/.well-known/oauth-protected-resource/api/mcp";

pub fn routes(state: &AppState) -> Router<AppState> {
    let from_browsers = CorsLayer::new()
        .allow_origin(AllowOrigin::list(state.origins.iter().cloned()))
        .allow_methods([Method::POST])
        .allow_headers([header::CONTENT_TYPE]);
    Router::new()
        .route("/oauth/request", post(describe))
        .route("/oauth/decision", post(decide))
        .route("/oauth/token", post(token).layer(from_browsers))
        .layer(DefaultBodyLimit::max(super::MAX_SMALL_BODY))
}

/// Where assistants look for what they need to know, at the root of the server.
pub fn well_known() -> Router<AppState> {
    // They hold no secret.
    let everywhere = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([Method::GET]);
    Router::new()
        .route(RESOURCE_METADATA, get(resource))
        .route("/.well-known/oauth-protected-resource", get(resource))
        .route("/.well-known/oauth-authorization-server", get(server))
        // Not the interface: programs try several addresses.
        .route(
            "/.well-known/*other",
            any(|| async { StatusCode::NOT_FOUND }),
        )
        .layer(everywhere)
}

/// Whether assistants can connect that way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    On,
    Off,
    /// Assistants cannot use the server at all.
    McpOff,
    /// The server does not know its own address, or it is not in HTTPS.
    NoAddress,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
            Self::McpOff => "mcp_off",
            Self::NoAddress => "no_address",
        }
    }
}

pub async fn status(state: &AppState) -> Result<Status, AppError> {
    Ok(if !mcp::is_on(state).await? {
        Status::McpOff
    } else if !is_wanted(state).await? {
        Status::Off
    } else if issuer(state).is_none() {
        Status::NoAddress
    } else {
        Status::On
    })
}

pub async fn is_wanted(state: &AppState) -> Result<bool, AppError> {
    state.settings.get_bool(settings::MCP_SIGN_IN, true).await
}

/// The address of the server, as its administrator wrote it: never that of a request, which
/// whoever sends it chooses. Codes and tokens need HTTPS, except on one's own computer.
fn issuer(state: &AppState) -> Option<&str> {
    let address = state.address.as_deref()?;
    let url = Url::parse(address).ok()?;
    let is_here = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    (url.scheme() == "https" || is_here).then_some(address)
}

/// The address of the server, if assistants can connect.
async fn open(state: &AppState) -> Result<&str, AppError> {
    let is_on = status(state).await? == Status::On;
    issuer(state)
        .filter(|_| is_on)
        .ok_or_else(|| AppError::rejected("sign_in_off", "assistants cannot connect by signing in"))
}

/// The same. None if they cannot, which is not a failure of the server.
async fn if_open(state: &AppState) -> Result<Option<&str>, AppError> {
    match open(state).await {
        Ok(address) => Ok(Some(address)),
        Err(AppError::Rejected(..)) => Ok(None),
        Err(e) => Err(e),
    }
}

fn names(rights: &[Right]) -> Vec<&'static str> {
    rights.iter().map(|right| right.name()).collect()
}

async fn resource(State(state): State<AppState>) -> Result<Response, AppError> {
    let Some(address) = if_open(&state).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    Ok(Json(json!({
        "resource": format!("{address}{RESOURCE}"),
        "authorization_servers": [address],
        "scopes_supported": names(&USUAL),
        "bearer_methods_supported": ["header"],
        "resource_name": "Rayonne",
    }))
    .into_response())
}

async fn server(State(state): State<AppState>) -> Result<Response, AppError> {
    let Some(address) = if_open(&state).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    Ok(Json(json!({
        "issuer": address,
        "authorization_endpoint": format!("{address}/oauth/authorize"),
        "token_endpoint": format!("{address}/api/oauth/token"),
        "scopes_supported": names(&RIGHTS),
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "client_id_metadata_document_supported": true,
        "authorization_response_iss_parameter_supported": true,
    }))
    .into_response())
}

/// What tells an assistant how to connect, for the header `WWW-Authenticate`. None when it
/// needs a token that someone made.
pub async fn challenge_header(
    state: &AppState,
    missing: Option<(&AuthUser, &str)>,
) -> Option<HeaderValue> {
    let address = if_open(state).await.unwrap_or_else(|e| {
        tracing::error!(error = ?e, "whether assistants can sign in is not known");
        None
    })?;
    let mut scope = names(&USUAL).join(" ");
    let mut error = "";
    if let Some((user, right)) = missing {
        // With those that it has: the next connection replaces this one.
        let has = RIGHTS.iter().filter(|known| user.has(**known));
        let mut all: Vec<&str> = has.map(|right| right.name()).collect();
        all.push(right);
        scope = all.join(" ");
        error = "error=\"insufficient_scope\", ";
    }
    let metadata = format!("{address}{RESOURCE_METADATA}");
    let value = format!("Bearer {error}resource_metadata=\"{metadata}\", scope=\"{scope}\"");
    HeaderValue::from_str(&value).ok()
}

/// Whether a person can give this right on the page that asks them.
pub fn can_give(right: &str) -> bool {
    RIGHTS.iter().any(|known| known.name() == right)
}

/// Who an assistant acts for, from its access token. It is refused everywhere but here: only
/// the server of assistants looks for it.
pub async fn connected(state: &AppState, access: &str) -> Result<Option<AuthUser>, AppError> {
    let Some(connection) = secrets::connected(&state.pool, access).await? else {
        return Ok(None);
    };
    let Some(user) = auth::token_owner(&state.pool, connection).await? else {
        return Ok(None);
    };
    // The connection stays, for when it is on again.
    open(state).await?;
    auth::count(state, connection).await?;
    Ok(Some(user))
}

/// What an assistant asks for, in the address of the page. Each value is checked again with
/// the decision.
#[derive(Deserialize)]
struct Asked {
    client_id: Option<String>,
    redirect_uri: Option<String>,
    response_type: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    resource: Option<String>,
    scope: Option<String>,
    state: Option<String>,
}

struct Request {
    client: Client,
    destination: Destination,
    /// Where the answer goes, checked.
    redirect_uri: String,
    /// The proof to ask for, or what is wrong: a code of OAuth and its explanation.
    challenge: Result<String, (&'static str, &'static str)>,
    rights: Vec<Right>,
    state: Option<String>,
}

impl Request {
    /// Reads what is asked. Without a known address, the answer is only for the person.
    async fn read(state: &AppState, asked: Asked, issuer: &str) -> Result<Self, AppError> {
        let id = asked.client_id.unwrap_or_default();
        let client = state.clients.find(&id).await;
        let client = client.map_err(|reason| {
            let message = format!("this assistant cannot be identified: {reason}");
            AppError::Rejected("assistant_unknown", message)
        })?;
        let redirect_uri = asked.redirect_uri.unwrap_or_default();
        let destination = client.destination(&redirect_uri).ok_or_else(|| {
            let message = "this address is not one of those of the assistant";
            AppError::rejected("assistant_address", message)
        })?;
        let challenge = match asked.code_challenge {
            _ if asked.response_type.as_deref() != Some("code") => Err((
                "unsupported_response_type",
                "only the response type `code` is supported",
            )),
            _ if !asked.resource.is_some_and(|r| is_resource(&r, issuer)) => Err((
                "invalid_target",
                "`resource` must be the address of the MCP server",
            )),
            Some(challenge)
                if asked.code_challenge_method.as_deref() == Some("S256")
                    && URL_SAFE_NO_PAD
                        .decode(&challenge)
                        .is_ok_and(|h| h.len() == 32) =>
            {
                Ok(challenge)
            }
            _ => Err(("invalid_request", "a PKCE challenge with S256 is needed")),
        };
        let scope = asked.scope.unwrap_or_default();
        let wanted: Vec<&str> = scope.split(' ').collect();
        let rights = RIGHTS.iter().filter(|r| wanted.contains(&r.name()));
        Ok(Self {
            client,
            destination,
            redirect_uri,
            challenge,
            rights: rights.copied().collect(),
            state: asked.state,
        })
    }

    /// The address that takes an answer to the assistant.
    fn answer(&self, issuer: &str, values: &[(&str, &str)]) -> Result<String, AppError> {
        let mut url = Url::parse(&self.redirect_uri).map_err(AppError::malformed)?;
        let state = self.state.as_deref().map(|state| ("state", state));
        url.query_pairs_mut()
            .extend_pairs(values)
            .extend_pairs(state)
            .append_pair("iss", issuer);
        Ok(url.into())
    }

    fn refusal(&self, issuer: &str, error: &str, reason: &str) -> Result<String, AppError> {
        self.answer(issuer, &[("error", error), ("error_description", reason)])
    }
}

fn is_resource(address: &str, issuer: &str) -> bool {
    // Reading it puts the name of the server in lower case.
    Url::parse(address).is_ok_and(|url| url.as_str() == format!("{issuer}{RESOURCE}"))
}

fn count(state: &AppState, who: &str) -> Result<(), u64> {
    state.sign_in_rate.spend(who)
}

/// Tells the person who asks, for what, and where the answer goes.
async fn describe(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(asked): Json<Asked>,
) -> Result<Json<Value>, AppError> {
    let issuer = open(&state).await?;
    count(&state, &user.id.to_string()).map_err(AppError::TooFast)?;
    let request = Request::read(&state, asked, issuer).await?;
    // Nothing is sent before the person says so, even an error.
    let refused = match &request.challenge {
        Ok(_) => None,
        Err((error, reason)) => Some(json!({
            "reason": reason, "redirect": request.refusal(issuer, error, reason)?,
        })),
    };
    Ok(Json(json!({
        "name": request.client.name,
        "domain": request.client.domain,
        // Null for an application on the computer of the person.
        "destination": match &request.destination {
            Destination::Site(name) => Some(name),
            Destination::ThisComputer => None,
        },
        "asked": names(&request.rights),
        "rights": names(&RIGHTS),
        "refused": refused,
    })))
}

#[derive(Deserialize)]
struct Decision {
    request: Asked,
    /// What the person gives. Null when they refuse.
    given: Option<Limits>,
    /// The account that the page shows, if it says so. Another tab may have changed it.
    user: Option<Uuid>,
}

#[derive(Deserialize)]
struct Limits {
    rights: Vec<Right>,
    /// Null for all those of the person, later ones included.
    libraries: Option<Vec<Uuid>>,
    /// Null for never.
    expires_at: Option<String>,
}

/// Connects the assistant or not, and gives the address that takes the answer to it.
async fn decide(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(decision): Json<Decision>,
) -> Result<Json<Value>, AppError> {
    if decision.given.is_none() {
        audit::action_is("assistant.refuse");
    }
    if decision.user.is_some_and(|shown| shown != user.id) {
        return Err(AppError::Forbidden);
    }
    let issuer = open(&state).await?;
    count(&state, &user.id.to_string()).map_err(AppError::TooFast)?;
    let request = Request::read(&state, decision.request, issuer).await?;
    let client = &request.client;
    audit::target("token", None, &client.name);
    audit::detail("domain", client.domain.as_str());
    let Some(given) = decision.given else {
        let redirect = request.refusal(issuer, "access_denied", "the person refused")?;
        return Ok(Json(json!({ "redirect": redirect })));
    };
    let challenge = request.challenge.as_ref();
    let challenge = challenge.map_err(|(_, reason)| AppError::malformed(reason))?;
    if !given.rights.iter().all(|right| RIGHTS.contains(right)) {
        let message = "an assistant cannot have this right";
        return Err(AppError::rejected("token_rights", message));
    }
    secrets::forget(&state.pool).await?;
    let mut tx = state.pool.begin().await?;
    let limits = tokens::Limits {
        rights: &given.rights,
        libraries: given.libraries.as_deref(),
        expires_at: given.expires_at.as_deref(),
    };
    let secret = tokens::Secret::Assistant(&client.id);
    let id = tokens::insert(&mut tx, user.id, &client.name, secret, limits).await?;
    let code = secrets::code(&mut tx, id, &request.redirect_uri, challenge).await?;
    tx.commit().await?;
    audit::target("token", Some(id), &client.name);
    let redirect = request.answer(issuer, &[("code", &code)])?;
    Ok(Json(json!({ "redirect": redirect })))
}

#[derive(Deserialize)]
struct TokenRequest {
    grant_type: Option<String>,
    client_id: Option<String>,
    code: Option<String>,
    redirect_uri: Option<String>,
    code_verifier: Option<String>,
    refresh_token: Option<String>,
    resource: Option<String>,
}

/// An error as OAuth writes them.
fn error(status: StatusCode, error: &str, reason: &str) -> Response {
    let body = json!({ "error": error, "error_description": reason });
    (status, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

fn wrong(kind: &str, reason: &str) -> Response {
    error(StatusCode::BAD_REQUEST, kind, reason)
}

/// Gives tokens to an assistant, for a code or for a refresh token.
async fn token(
    State(state): State<AppState>,
    form: Result<Form<TokenRequest>, FormRejection>,
) -> Result<Response, AppError> {
    let Ok(Form(asked)) = form else {
        return Ok(wrong("invalid_request", "a form is expected"));
    };
    let Some(issuer) = if_open(&state).await? else {
        // The connections stay: they work again once this is on.
        let status = StatusCode::SERVICE_UNAVAILABLE;
        let reason = "assistants cannot connect at the moment";
        return Ok(error(status, "temporarily_unavailable", reason));
    };
    // The grant is already for this address only.
    if asked.resource.is_some_and(|r| !is_resource(&r, issuer)) {
        let reason = "`resource` must be the address of the MCP server";
        return Ok(wrong("invalid_target", reason));
    }
    let Some(client) = asked.client_id else {
        return Ok(wrong("invalid_request", "`client_id` is missing"));
    };
    let secret = match asked.grant_type.as_deref() {
        Some("authorization_code") => asked.code,
        Some("refresh_token") => asked.refresh_token,
        Some(_) => {
            return Ok(wrong(
                "unsupported_grant_type",
                "this grant is not supported",
            ))
        }
        None => return Ok(wrong("invalid_request", "`grant_type` is missing")),
    };
    let Some(secret) = secret else {
        return Ok(wrong("invalid_request", "the code or the token is missing"));
    };
    // Those that nobody knows wait together, without a wait for the others.
    let connection = secrets::connection(&state.pool, &secret).await?;
    let who = connection.map_or("unknown".to_string(), |id| id.to_string());
    if let Err(seconds) = count(&state, &who) {
        let status = StatusCode::TOO_MANY_REQUESTS;
        let mut response = error(status, "temporarily_unavailable", "too many requests");
        let headers = response.headers_mut();
        headers.insert(header::RETRY_AFTER, seconds.into());
        return Ok(response);
    }
    let given = if asked.grant_type.as_deref() == Some("refresh_token") {
        secrets::refresh(&state.pool, &secret, &client).await?
    } else {
        let proof = Proof {
            client: &client,
            redirect_uri: &asked.redirect_uri.unwrap_or_default(),
            verifier: &asked.code_verifier.unwrap_or_default(),
        };
        secrets::exchange(&state.pool, &secret, proof).await?
    };
    Ok(match given {
        Some(given) => told(given),
        None => wrong("invalid_grant", "ask the person to connect again"),
    })
}

fn told(given: Given) -> Response {
    let body = json!({
        "access_token": given.access,
        "token_type": "Bearer",
        "expires_in": given.seconds,
        "refresh_token": given.refresh,
        "scope": given.rights.join(" "),
    });
    ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

/// What proves that this verifier is the one of a request (PKCE). None if it is not written
/// as it must.
fn challenge(verifier: &str) -> Option<String> {
    let is_allowed = |c: u8| c.is_ascii_alphanumeric() || b"-._~".contains(&c);
    let is_written = (43..=128).contains(&verifier.len()) && verifier.bytes().all(is_allowed);
    is_written.then(|| URL_SAFE_NO_PAD.encode(Sha256::digest(verifier)))
}
