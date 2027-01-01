//! Requests to other servers: where they can lead, and how much of an answer is read.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::Policy;
use reqwest::{header, Client, ClientBuilder, IntoUrl, RequestBuilder, Response, StatusCode, Url};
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

/// Asks a source, whose address the administrator can choose, and follows its redirections: to
/// itself, or to another public name with HTTPS. An answer cannot lead to the servers around this
/// one, whatever the DNS says of this name.
pub struct Follower {
    first: Client,
    others: Client,
}

const MAX_REDIRECTIONS: usize = 5;

impl Follower {
    pub fn new(builder: impl Fn() -> ClientBuilder) -> Self {
        let build = |builder: ClientBuilder| {
            let builder = builder.redirect(Policy::none());
            builder.build().expect("an HTTP client")
        };
        Self {
            first: build(builder()),
            others: build(only_public(builder())),
        }
    }

    pub fn get(&self, address: impl IntoUrl) -> RequestBuilder {
        self.first.get(address)
    }

    /// The answer is that of a redirection when it is not followed.
    pub async fn send(&self, request: RequestBuilder) -> reqwest::Result<Response> {
        let mut request = request.build()?;
        let mut client = &self.first;
        for _ in 0..MAX_REDIRECTIONS {
            let again = request.try_clone();
            let response = client.execute(request).await?;
            let (Some(to), Some(mut next)) = (redirection(&response), again) else {
                return Ok(response);
            };
            if !is_same_server(response.url(), &to) {
                if !is_public(&to) {
                    return Ok(response);
                }
                client = &self.others;
                // It was for the first one.
                next.headers_mut().remove(header::AUTHORIZATION);
            }
            *next.url_mut() = to;
            request = next;
        }
        client.execute(request).await
    }
}

/// Where an answer sends to.
fn redirection(response: &Response) -> Option<Url> {
    let is_one = matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308);
    let to = response
        .headers()
        .get(header::LOCATION)
        .filter(|_| is_one)?;
    response.url().join(to.to_str().ok()?).ok()
}

/// Never goes to the servers around this one. A proxy looks for the names by itself.
pub fn only_public(builder: ClientBuilder) -> ClientBuilder {
    let is_proxy = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    let names = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"];
    match names.into_iter().any(is_proxy) {
        true => builder,
        false => builder.dns_resolver(Arc::new(PublicNames)),
    }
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
    url.scheme() == "https" && url.port().is_none() && has_public_name(url)
}

/// Whether the server of an address has a name, that is not one of a local network. What this
/// name leads to is for [`PublicNames`] to check.
fn has_public_name(url: &Url) -> bool {
    let Some(name) = url.domain().map(|name| name.trim_end_matches('.')) else {
        return false;
    };
    let last = name.rsplit_once('.').map(|(_, last)| last);
    let is_local =
        |last: &str| ["local", "localhost", "internal", "lan", "home", "arpa"].contains(&last);
    last.is_some_and(|last| !is_local(last))
}

/// Whether an address is on the Internet. Otherwise, someone could make the server ask the
/// machines around it.
fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        || a == 0
        || a >= 224
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 88 && c == 99)
        || (a == 198 && (18..20).contains(&b)))
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let parts = ip.segments();
    // Networks without IPv4 reach it with these.
    if parts[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        let [.., a, b, c, d] = ip.octets();
        return is_public_v4(Ipv4Addr::new(a, b, c, d));
    }
    let is_global = parts[0] & 0xe000 == 0x2000;
    let is_special = (parts[0] == 0x2001 && (parts[1] < 0x200 || parts[1] == 0xdb8))
        || parts[0] == 0x2002
        || (parts[0] == 0x3fff && parts[1] < 0x1000);
    is_global && !is_special
}

/// Finds the addresses of a name, and only gives those of the Internet. The connection uses
/// what is given here: a second answer of the DNS cannot change it.
pub struct PublicNames;

impl Resolve for PublicNames {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let public: Vec<SocketAddr> = found.filter(|found| is_public_ip(found.ip())).collect();
            if public.is_empty() {
                return Err("this name has no address on the Internet".into());
            }
            Ok(Box::new(public.into_iter()) as Addrs)
        })
    }
}

/// Why there is nothing from an address that someone gave.
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// It is not one of a public website.
    Address,
    /// The same whatever happens: more would tell what is around this server.
    Unreachable,
    TooLarge,
}

/// For the whole answer, with its redirections.
const VISIT: Duration = Duration::from_secs(15);
const MAX_ADDRESS_CHARS: usize = 4000;
/// Many websites refuse programs that do not say who they are.
const USER_AGENT: &str = concat!(
    "Rayonne/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/amigne/rayonne)"
);

/// Goes to the addresses that people give. They only lead to public websites: neither a
/// redirection nor the DNS can lead to the servers around this one.
pub struct Visitor {
    http: Client,
    accepts: fn(&Url) -> bool,
}

impl Visitor {
    pub fn new() -> Self {
        Self::with(is_of_website, Arc::new(PublicNames), VISIT)
    }

    fn with<R: Resolve + 'static>(
        accepts: fn(&Url) -> bool,
        names: Arc<R>,
        longest: Duration,
    ) -> Self {
        let redirect = Policy::custom(move |attempt| {
            if attempt.previous().len() > 5 {
                return attempt.error("too many redirections");
            }
            // An address without a name would not go through the resolver.
            match accepts(attempt.url()) {
                true => attempt.follow(),
                false => attempt.error("it leads to an address that is not public"),
            }
        });
        let http = Client::builder()
            .dns_resolver(names)
            // A proxy would look for the name by itself.
            .no_proxy()
            .redirect(redirect)
            .referer(false)
            .timeout(longest)
            .pool_max_idle_per_host(0)
            .user_agent(USER_AGENT)
            .build()
            .expect("an HTTP client");
        Self { http, accepts }
    }

    /// What is at an address, which has this many bytes at most. `accept` is what is wanted.
    pub async fn get(&self, address: &str, accept: &str, max: usize) -> Result<Vec<u8>, Refused> {
        let address = address.trim();
        let url = Url::parse(address).map_err(|_| Refused::Address)?;
        if address.len() > MAX_ADDRESS_CHARS || !(self.accepts)(&url) {
            return Err(Refused::Address);
        }
        let failed = |e: reqwest::Error| {
            let error = format!("{:#}", anyhow::Error::from(e.without_url()));
            tracing::info!(error, "nothing from the address that someone gave");
            Refused::Unreachable
        };
        let request = self.http.get(url).header(header::ACCEPT, accept);
        let response = request.send().await.map_err(failed)?;
        if response.status() != StatusCode::OK {
            tracing::info!(status = %response.status(), "nothing from the address that someone gave");
            return Err(Refused::Unreachable);
        }
        read(response, max).await.map_err(|unread| match unread {
            Unread::TooLong => Refused::TooLarge,
            Unread::Cut(e) => failed(e),
            Unread::Unclear(_) => Refused::Unreachable,
        })
    }
}

/// Whether an address is one of a website, on the usual ports, and says nothing secret.
fn is_of_website(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && has_public_name(url)
}

#[cfg(test)]
mod tests {
    use axum::routing::get;
    use axum::Router;

    use super::*;

    #[tokio::test]
    async fn a_source_leads_to_itself_but_not_to_the_servers_around() {
        use axum::http::HeaderMap;
        use axum::response::Redirect;

        async fn serve(app: Router) -> String {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            address
        }
        let secret = serve(Router::new().route("/", get(|| async { "secret" }))).await;
        let app = Router::new()
            .route("/moved", get(|| async { Redirect::temporary("/here") }))
            .route("/loop", get(|| async { Redirect::temporary("/loop") }))
            .route("/out", get(|| async move { Redirect::temporary(&secret) }))
            .route(
                "/here",
                get(|sent: HeaderMap| async move {
                    let key = sent.get(header::AUTHORIZATION);
                    key.map_or("", |key| key.to_str().unwrap()).to_string()
                }),
            );
        let source = serve(app).await;
        let follower = Follower::new(Client::builder);
        let ask = async |path: &str| {
            let request = follower.get(format!("{source}{path}"));
            let request = request.header(header::AUTHORIZATION, "Token t");
            follower.send(request).await.unwrap()
        };
        assert_eq!(ask("/moved").await.text().await.unwrap(), "Token t");
        for path in ["/out", "/loop"] {
            assert_eq!(ask(path).await.status(), 307, "{path}");
        }
    }

    #[test]
    fn only_addresses_of_the_internet_are_public() {
        for ip in [
            "0.0.0.0",
            "10.1.2.3",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "192.0.0.8",
            "192.168.1.1",
            "198.18.0.1",
            "203.0.113.5",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:10.0.0.1",
            "::ffff:93.184.216.34",
            "64:ff9b::a00:1",
            "64:ff9b:1::1",
            "2001::1",
            "2001:db8::1",
            "2002:a00:1::1",
            "fc00::1",
            "fe80::1",
            "ff02::1",
        ] {
            assert!(!is_public_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "93.184.216.34",
            "100.128.0.1",
            "172.32.0.1",
            "2606:4700::1",
            "2001:4860::8",
            "64:ff9b::5db8:d822",
        ] {
            assert!(is_public_ip(ip.parse().unwrap()), "{ip}");
        }
    }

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

    #[test]
    fn people_can_only_give_addresses_of_websites() {
        let is = |url: &str| is_of_website(&Url::parse(url).unwrap());
        for good in [
            "https://books.example/cover.jpg",
            "http://books.example/cover.jpg?size=large",
            "https://books.example:443/a",
        ] {
            assert!(is(good), "{good}");
        }
        for bad in [
            "ftp://books.example/a",
            "file:///etc/passwd",
            "data:image/png;base64,AA",
            "http://books.example:8080/a",
            "https://me:secret@books.example/a",
            "https://me@books.example/a",
            "http://localhost/a",
            "http://printer/a",
            "http://nas.local/a",
            "http://metadata.google.internal/a",
            "http://127.0.0.1/a",
            // Other ways to write this one.
            "http://2130706433/a",
            "http://0x7f.1/a",
            "http://0177.0.0.1/a",
            "http://127.0.0.1./a",
            "http://169.254.169.254/latest/meta-data/",
            "http://93.184.216.34/a",
            "http://[::1]/a",
            "http://[::ffff:127.0.0.1]/a",
        ] {
            assert!(!is(bad), "{bad}");
        }
    }

    /// Names that all lead to this computer, as a website could have in the DNS. Those that
    /// start with `inside` go through the real check.
    struct Here;

    impl Resolve for Here {
        fn resolve(&self, name: Name) -> Resolving {
            if name.as_str().starts_with("inside") {
                return PublicNames.resolve("localhost".parse().unwrap());
            }
            let here = SocketAddr::from(([127, 0, 0, 1], 0));
            Box::pin(async move { Ok(Box::new(std::iter::once(here)) as Addrs) })
        }
    }

    /// As the real one, but with any port.
    fn is_of_test(url: &Url) -> bool {
        let mut url = url.clone();
        url.set_port(None).is_ok() && is_of_website(&url)
    }

    #[tokio::test]
    async fn addresses_of_people_do_not_lead_inside() {
        use axum::extract::{Query, State};
        use axum::response::Redirect;
        use std::collections::HashMap;
        use std::sync::atomic::{AtomicUsize, Ordering};

        type Seen = Arc<AtomicUsize>;
        let seen = Seen::default();
        let image = |State(seen): State<Seen>| async move {
            seen.fetch_add(1, Ordering::Relaxed);
            "image"
        };
        let to = |Query(query): Query<HashMap<String, String>>| async move {
            Redirect::temporary(&query["to"])
        };
        let slow = || async {
            tokio::time::sleep(Duration::from_secs(60)).await;
            "late"
        };
        let app = Router::new()
            .route("/image", get(image))
            .route("/to", get(to))
            .route("/round", get(|| async { Redirect::temporary("/round") }))
            .route("/large", get(|| async { "a".repeat(2000) }))
            .route("/slow", get(slow))
            .with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let visitor = Visitor::with(is_of_test, Arc::new(Here), Duration::from_secs(2));
        let ask = async |address: String| visitor.get(&address, "image/*", 1000).await;
        let site = format!("http://books.example:{port}");
        assert_eq!(ask(format!(" {site}/image\n")).await.unwrap(), b"image");
        let other = format!("{site}/to?to=http://other.example:{port}/image");
        assert_eq!(ask(other).await.unwrap(), b"image");
        assert_eq!(seen.swap(0, Ordering::Relaxed), 2);

        for (address, why) in [
            (format!("http://127.0.0.1:{port}/image"), Refused::Address),
            (format!("http://localhost:{port}/image"), Refused::Address),
            ("no address".to_string(), Refused::Address),
            // The DNS says that this public name is here.
            (
                format!("http://inside.example:{port}/image"),
                Refused::Unreachable,
            ),
            (
                format!("{site}/to?to=http://127.0.0.1:{port}/image"),
                Refused::Unreachable,
            ),
            (
                format!("{site}/to?to=http://[::1]:{port}/image"),
                Refused::Unreachable,
            ),
            (
                format!("{site}/to?to=http://inside.example:{port}/image"),
                Refused::Unreachable,
            ),
            (format!("{site}/round"), Refused::Unreachable),
            (format!("{site}/nothing"), Refused::Unreachable),
            (format!("{site}/slow"), Refused::Unreachable),
            (format!("{site}/large"), Refused::TooLarge),
        ] {
            assert_eq!(ask(address.clone()).await, Err(why), "{address}");
        }
        assert_eq!(seen.load(Ordering::Relaxed), 0);
    }
}
