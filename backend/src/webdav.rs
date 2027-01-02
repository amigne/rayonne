//! Calibre libraries on a WebDAV server, such as a Nextcloud.
//!
//! - HTTPS is required, and each connection checks the address again;
//! - credentials are never logged. Only an import keeps them (see [`crate::imports`]);
//! - an analysis only downloads `metadata.db`, to a temporary folder.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::Context;
use reqwest::{StatusCode, Url};
use serde::Deserialize;
use tokio::io::AsyncWriteExt;

use crate::calibre::CalibreLibrary;
use crate::content::WEBDAV;
use crate::error::AppError;

/// Largest `metadata.db`: about ten times that of 50,000 books.
pub const MAX_DATABASE_BYTES: u64 = 1 << 30;
/// What a download leaves free on the disk, looked at each time this many bytes came.
const RESERVE: u64 = 1 << 30;
const ROOM_EACH: u64 = 16 << 20;
/// Of an analysis.
const MAX_DURATION: Duration = Duration::from_secs(60 * 60);

/// Hosts that may have an address of the local network, which the operator of the
/// server decides.
pub fn local_hosts() -> Vec<String> {
    hosts(&std::env::var("RAYONNE_WEBDAV_LOCAL_HOSTS").unwrap_or_default())
}

fn hosts(list: &str) -> Vec<String> {
    let names = list.split(',').map(|host| host.trim().to_lowercase());
    names.filter(|host| !host.is_empty()).collect()
}

/// How to connect, given by the user.
#[derive(Clone, Deserialize)]
pub struct WebDavSource {
    /// Base address of the WebDAV server (HTTPS), such as
    /// `https://cloud.example.org/remote.php/dav/files/alice`.
    pub url: String,
    pub username: String,
    pub password: String,
    /// Remote folder of the Calibre library, which contains metadata.db.
    pub remote_path: String,
}

/// Temporary folder, removed when it is dropped.
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> anyhow::Result<Self> {
        let path = std::env::temp_dir().join(format!("{WEBDAV}{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).with_context(|| format!("creating {}", path.display()))?;
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// The same answer whether the address is refused, unknown, closed or silent, so
/// that it says nothing about the network of the server.
pub fn unreachable() -> AppError {
    let message = "this server does not answer, or its address is not allowed";
    AppError::Rejected("webdav_unreachable", message.to_string())
}

fn too_large() -> AppError {
    let message = "this library is too large to be imported this way";
    AppError::Rejected("webdav_too_large", message.to_string())
}

/// Checks the address of a server: HTTPS, with a host.
pub fn https_url(address: &str) -> Result<Url, AppError> {
    let url = Url::parse(address.trim().trim_end_matches('/')).ok();
    url.filter(|url| url.scheme() == "https" && url.host_str().is_some())
        .ok_or_else(|| {
            let message = "an address that starts with https:// is needed";
            AppError::Rejected("webdav_address", message.to_string())
        })
}

/// Address of a file, with each part of its path encoded.
pub fn file_url(base: &Url, remote_path: &str, rel: &str) -> Url {
    let mut url = base.clone();
    if let Ok(mut segments) = url.path_segments_mut() {
        let parts = remote_path.split('/').chain(rel.split('/'));
        segments.extend(parts.filter(|part| !part.is_empty()));
    }
    url
}

/// Whether an address belongs to the Internet, not to this computer, to its
/// network or to a special use.
fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

fn is_public_v4(address: Ipv4Addr) -> bool {
    !matches!(
        address.octets(),
        [0 | 10 | 127, ..]
            | [224..=255, ..]
            | [100, 64..=127, ..]
            | [169, 254, ..]
            | [172, 16..=31, ..]
            | [192, 168, ..]
            | [192, 0, 0 | 2, _]
            | [192, 88, 99, _]
            | [198, 18 | 19, ..]
            | [198, 51, 100, _]
            | [203, 0, 113, _]
    )
}

fn is_public_v6(address: Ipv6Addr) -> bool {
    let [a, b, c, d, e, f, g, h] = address.segments();
    let last = || {
        let [x, y] = g.to_be_bytes();
        let [z, t] = h.to_be_bytes();
        is_public_v4(Ipv4Addr::new(x, y, z, t))
    };
    match (a, b) {
        // IPv4 addresses, mapped or translated by the network (NAT64).
        (0, 0) => [c, d, e, f] == [0, 0, 0, 0xffff] && last(),
        (0x64, 0xff9b) => [c, d, e, f] == [0; 4] && last(),
        // Protocols and tunnels, which can hold any IPv4 address, and examples.
        (0x2001, 0..=0x1ff | 0xdb8) | (0x2002, _) | (0x3fff, 0..=0xfff) => false,
        _ => a & 0xe000 == 0x2000,
    }
}

/// The addresses to connect to, once and for all: asking for them again could
/// give others.
async fn addresses(url: &Url, local_hosts: &[String]) -> Result<Vec<SocketAddr>, AppError> {
    let host = url.host_str().unwrap_or_default();
    let port = url.port_or_known_default().unwrap_or(443);
    // The brackets of IPv6 addresses are not part of them.
    let name = host.trim_start_matches('[').trim_end_matches(']');
    let found = tokio::net::lookup_host((name, port)).await;
    let mut found: Vec<_> = found.map_err(|_| unreachable())?.collect();
    let local = local_hosts
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(name));
    if !local {
        found.retain(|address| is_public(address.ip()));
    }
    if found.is_empty() {
        return Err(unreachable());
    }
    Ok(found)
}

/// Only connects to `addresses`, whatever the name of the host means later.
fn client(url: &Url, addresses: &[SocketAddr]) -> anyhow::Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent("Rayonne")
        // A redirect could lead to plain HTTP or to an internal address.
        .redirect(reqwest::redirect::Policy::none())
        // A proxy would look for the address by itself.
        .no_proxy()
        .resolve_to_addrs(url.host_str().unwrap_or_default(), addresses)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(60))
        .build()
        .context("WebDAV client")
}

/// A client for this server only, if its address is allowed.
pub async fn connect(url: &Url, local_hosts: &[String]) -> Result<reqwest::Client, AppError> {
    Ok(client(url, &addresses(url, local_hosts).await?)?)
}

/// Downloads `metadata.db` to `path`.
async fn download(
    client: &reqwest::Client,
    url: Url,
    source: &WebDavSource,
    path: &Path,
    limit: u64,
) -> Result<(), AppError> {
    // Never log the whole address, which tells the names of folders, nor the credentials.
    let request = client
        .get(url)
        .basic_auth(&source.username, Some(&source.password));
    let mut answer = request.send().await.map_err(|_| unreachable())?;
    match answer.status() {
        StatusCode::NOT_FOUND => return Err(no_library()),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(refused()),
        status if !status.is_success() => return Err(unreachable()),
        _ => {}
    }
    if answer.content_length().is_some_and(|size| size > limit) {
        return Err(too_large());
    }
    let mut file = tokio::fs::File::create(path).await.context("temp file")?;
    let (mut size, mut checked) = (0, 0);
    // The announced size may be missing or wrong.
    while let Some(piece) = answer.chunk().await.map_err(|_| unreachable())? {
        size += piece.len() as u64;
        if size > limit {
            return Err(too_large());
        }
        if size - checked >= ROOM_EACH {
            let room = path.parent().and_then(crate::storage::room);
            if room.is_some_and(|room| room < RESERVE) {
                return Err(too_large());
            }
            checked = size;
        }
        file.write_all(&piece).await.context("temp file")?;
    }
    file.flush().await.context("temp file")?;
    Ok(())
}

fn refused() -> AppError {
    let message = "the server refuses this user name or password";
    AppError::Rejected("webdav_refused", message.to_string())
}

pub fn busy() -> AppError {
    let message = "another analysis of yours is in progress";
    AppError::Rejected("webdav_busy", message.to_string())
}

/// Users with an analysis in progress.
static IMPORTING: Mutex<Option<HashSet<uuid::Uuid>>> = Mutex::new(None);

/// The analysis of a library, for one person.
pub struct Turn(uuid::Uuid);

impl Turn {
    pub fn take(user: uuid::Uuid) -> Result<Self, AppError> {
        let mut importing = IMPORTING.lock().unwrap();
        if importing.get_or_insert_with(HashSet::new).insert(user) {
            return Ok(Self(user));
        }
        Err(busy())
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        if let Some(importing) = IMPORTING.lock().unwrap().as_mut() {
            importing.remove(&self.0);
        }
    }
}

/// A remote library, downloaded to a temporary folder. It is removed with this.
pub struct Fetched {
    pub library: CalibreLibrary,
    _held: (TempDir, Turn),
}

/// Downloads what a report needs.
pub async fn fetch(
    source: &WebDavSource,
    local_hosts: &[String],
    user: uuid::Uuid,
) -> Result<Fetched, AppError> {
    let turn = Turn::take(user)?;
    let base = https_url(&source.url)?;
    let download = fetch_from(&base, source, local_hosts, MAX_DATABASE_BYTES, turn);
    let (library, held) = tokio::time::timeout(MAX_DURATION, download)
        .await
        .map_err(|_| too_large())??;
    Ok(Fetched {
        library,
        _held: held,
    })
}

/// Keeps `turn` until the library is read, even if the person leaves.
pub async fn fetch_from<T: Send + 'static>(
    base: &Url,
    source: &WebDavSource,
    local_hosts: &[String],
    limit: u64,
    turn: T,
) -> Result<(CalibreLibrary, (TempDir, T)), AppError> {
    let client = connect(base, local_hosts).await?;
    let folder = TempDir::new()?;
    let url = file_url(base, &source.remote_path, "metadata.db");
    let path = folder.path().join("metadata.db");
    download(&client, url, source, &path, limit).await?;
    CalibreLibrary::open_apart(folder.path().to_path_buf(), (folder, turn)).await
}

fn no_library() -> AppError {
    let message = "there is no metadata.db in this remote folder";
    AppError::Rejected("webdav_no_library", message.to_string())
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::routing::get;
    use axum::Router;

    use super::*;

    fn source(url: &str) -> WebDavSource {
        WebDavSource {
            url: url.to_string(),
            username: "me".to_string(),
            password: "secret".to_string(),
            remote_path: "/Calibre".to_string(),
        }
    }

    fn code<T>(result: Result<T, AppError>) -> &'static str {
        match result {
            Err(AppError::Rejected(code, _)) => code,
            Err(e) => panic!("{e:?}"),
            Ok(_) => "",
        }
    }

    #[test]
    fn only_addresses_of_the_internet_are_public() {
        let public = |text: &str| is_public(text.parse().unwrap());
        for address in [
            "93.184.215.14",
            "172.32.0.1",
            "100.128.0.1",
            "192.0.1.1",
            "2606:2800:21f:cb07:6820:80da:af6b:8b2c",
            "::ffff:93.184.215.14",
            "64:ff9b::93.184.215.14",
        ] {
            assert!(public(address), "{address}");
        }
        for address in [
            "0.0.0.0",
            "10.1.2.3",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.1",
            "192.168.1.1",
            "198.18.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::127.0.0.1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.1.1",
            "64:ff9b::10.0.0.1",
            "64:ff9b:1::1",
            "2001::1",
            "2001:db8::1",
            "2002:7f00:1::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
        ] {
            assert!(!public(address), "{address}");
        }
    }

    #[tokio::test]
    async fn internal_hosts_are_refused_unless_allowed() {
        let find = |url: &str, local: &str| {
            let (url, local) = (Url::parse(url).unwrap(), hosts(local));
            async move { addresses(&url, &local).await }
        };
        for url in [
            "https://127.0.0.1/",
            "https://2130706433/",
            "https://0x7f.1/",
            "https://[::1]:8443/",
            "https://[::ffff:10.0.0.1]/",
            // A name, not only addresses.
            "https://localhost:8443/",
            "https://unknown.invalid/",
        ] {
            assert_eq!(code(find(url, "").await), "webdav_unreachable", "{url}");
            let others = find(url, "nas.example.org").await;
            assert_eq!(code(others), "webdav_unreachable", "{url}");
        }
        let allowed = " nas.example.org, LocalHost ,::1";
        let found = find("https://localhost:8443/", allowed).await.unwrap();
        assert!(found
            .iter()
            .all(|a| a.port() == 8443 && a.ip().is_loopback()));
        assert_eq!(find("https://[::1]/", allowed).await.unwrap().len(), 1);
        assert_eq!(find("https://9.9.9.9/", "").await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_refused_address_is_like_a_closed_one() {
        let user = uuid::Uuid::new_v4();
        // Nothing listens on this port, and the address is allowed.
        for local in ["", "127.0.0.1"] {
            let answer = fetch(&source("https://127.0.0.1:1/"), &hosts(local), user).await;
            assert_eq!(code(answer), "webdav_unreachable");
        }
        let plain = fetch(&source("http://example.org/"), &[], user).await;
        assert_eq!(code(plain), "webdav_address");

        let turn = Turn::take(user).unwrap();
        let second = fetch(&source("https://127.0.0.1:1/"), &[], user).await;
        assert_eq!(code(second), "webdav_busy");
        drop(turn);
        assert!(Turn::take(user).is_ok());
    }

    #[tokio::test]
    async fn an_analysis_only_downloads_the_catalogue() {
        let remote = TempDir::new().unwrap();
        let root = remote.path().join("Calibre");
        crate::export::tests::calibre_library(&root);
        let app =
            Router::new().fallback_service(tower_http::services::ServeDir::new(remote.path()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        // By name, so that the checked address is really the one in use.
        let base = Url::parse(&format!("http://localhost:{port}")).unwrap();
        let source = source("https://example.org");
        let allowed = hosts("localhost");
        let get = |local, limit| fetch_from(&base, &source, local, limit, ());
        // As Calibre 9 leaves it.
        crate::export::tests::upgrade_to_calibre_9(&root);
        let (library, (folder, ())) = get(&allowed, 1_000_000).await.unwrap();
        assert_eq!(library.books[0].isbn.as_deref(), Some("9782070000000"));
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
        assert_eq!(code(get(&[], 1_000_000).await), "webdav_unreachable");
        assert_eq!(code(get(&allowed, 1000).await), "webdav_too_large");

        // Missing is not the same as unreadable.
        std::fs::write(root.join("metadata.db"), "not a database").unwrap();
        assert_eq!(code(get(&allowed, 1000).await), "import_failed");
        std::fs::remove_file(root.join("metadata.db")).unwrap();
        assert_eq!(code(get(&allowed, 1000).await), "webdav_no_library");
    }

    #[tokio::test]
    async fn downloads_stop_at_the_limits() {
        // Without an announced size, as an endless answer would be.
        let endless = || async {
            let pieces = std::iter::repeat_with(|| Ok::<_, std::io::Error>("0123456789"));
            Body::from_stream(futures_util::stream::iter(pieces))
        };
        let app = Router::new()
            .route("/small", get(|| async { "0123456789" }))
            .route("/large", get(|| async { "0".repeat(101) }))
            .route("/endless", get(endless))
            .route("/refused", get(|| async { StatusCode::UNAUTHORIZED }))
            .route("/broken", get(|| async { StatusCode::BAD_GATEWAY }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        tokio::spawn(async { axum::serve(listener, app).await.unwrap() });

        let folder = TempDir::new().unwrap();
        let path = folder.path().join("file");
        let client = reqwest::Client::new();
        let source = source("https://example.org");
        let get = async |name: &str| {
            let url = file_url(&base, "", name);
            code(download(&client, url, &source, &path, 100).await)
        };

        assert_eq!(get("small").await, "");
        assert_eq!(std::fs::read(&path).unwrap(), b"0123456789");
        assert_eq!(get("missing").await, "webdav_no_library");
        assert_eq!(get("large").await, "webdav_too_large");
        assert_eq!(get("endless").await, "webdav_too_large");
        assert_eq!(get("refused").await, "webdav_refused");
        assert_eq!(get("broken").await, "webdav_unreachable");
    }
}
