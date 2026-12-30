//! Requests to other servers: where they can lead, and how much of an answer is read.

use reqwest::redirect::Policy;
use reqwest::{Response, Url};
use serde::de::DeserializeOwned;

/// What tells why a request failed.
const MAX_REASON: usize = 64 << 10;

/// Why an answer could not be read.
#[derive(Debug)]
pub enum Unread {
    TooLong,
    /// It is not what was expected.
    Unclear(serde_json::Error),
    Cut(reqwest::Error),
}

/// The content of an answer, which has this many bytes at most.
pub async fn read(mut response: Response, max: usize) -> Result<Vec<u8>, Unread> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(Unread::Cut)? {
        if bytes.len() + chunk.len() > max {
            return Err(Unread::TooLong);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub async fn json<T: DeserializeOwned>(response: Response, max: usize) -> Result<T, Unread> {
    let bytes = read(response, max).await?;
    serde_json::from_slice(&bytes).map_err(Unread::Unclear)
}

/// The start of what an answer says, such as the reason of a refusal.
pub async fn reason(mut response: Response) -> String {
    let mut bytes = Vec::new();
    while let Ok(Some(chunk)) = response.chunk().await {
        bytes.extend_from_slice(&chunk);
        if bytes.len() >= MAX_REASON {
            bytes.truncate(MAX_REASON);
            break;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Follows the redirections of a public service: to itself, or to another public name with
/// HTTPS. An answer cannot lead to the servers around this one.
pub fn to_public_names() -> Policy {
    Policy::custom(|attempt| {
        let previous = attempt.previous();
        if previous.len() > 5 {
            return attempt.error("too many redirections");
        }
        let is_same = previous
            .last()
            .is_some_and(|from| is_same_server(from, attempt.url()));
        match is_same || is_public(attempt.url()) {
            true => attempt.follow(),
            false => attempt.stop(),
        }
    })
}

fn is_same_server(from: &Url, to: &Url) -> bool {
    let is_safer = (from.scheme(), to.scheme()) == ("http", "https")
        && (from.port(), to.port()) == (None, None);
    from.host() == to.host()
        && (is_safer
            || from.scheme() == to.scheme()
                && from.port_or_known_default() == to.port_or_known_default())
}

fn is_public(url: &Url) -> bool {
    let Some(name) = url.domain().map(|name| name.trim_end_matches('.')) else {
        return false;
    };
    let last = name.rsplit_once('.').map(|(_, last)| last);
    let is_local =
        |last: &str| ["local", "localhost", "internal", "lan", "home", "arpa"].contains(&last);
    url.scheme() == "https" && url.port().is_none() && last.is_some_and(|last| !is_local(last))
}

#[cfg(test)]
mod tests {
    use axum::routing::get;
    use axum::Router;

    use super::*;

    #[test]
    fn answers_only_lead_to_public_servers() {
        let url = |url: &str| Url::parse(url).unwrap();
        for public in ["https://archive.org/a", "https://ia800.us.archive.org/b?c"] {
            assert!(is_public(&url(public)), "{public}");
        }
        for other in [
            "http://archive.org/",
            "https://archive.org:8443/",
            "https://127.0.0.1/",
            "https://[::1]/",
            "https://192.168.1.1/",
            "https://localhost/",
            "https://localhost./",
            "https://database/",
            "https://nas.local/",
            "https://metadata.google.internal./",
        ] {
            assert!(!is_public(&url(other)), "{other}");
        }
        let same = |from: &str, to: &str| is_same_server(&url(from), &url(to));
        assert!(same("http://nas:81/a", "http://nas:81/b"));
        assert!(same("http://books.example/a", "https://books.example/a"));
        assert!(!same("http://nas:81/a", "http://nas:82/a"));
        assert!(!same("https://books.example/a", "http://books.example/a"));
        assert!(!same("http://nas/a", "http://other/a"));
    }

    #[tokio::test]
    async fn long_answers_are_not_read() {
        let app = Router::new().route("/", get(|| async { "a".repeat(200_000) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let ask = async || reqwest::get(&address).await.unwrap();
        assert_eq!(read(ask().await, 200_000).await.unwrap().len(), 200_000);
        assert!(matches!(
            read(ask().await, 199_999).await,
            Err(Unread::TooLong)
        ));
        assert_eq!(reason(ask().await).await.len(), MAX_REASON);
        let unclear = json::<Vec<u8>>(ask().await, 1 << 20).await;
        assert!(matches!(unclear, Err(Unread::Unclear(_))));
    }
}
