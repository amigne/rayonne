//! Import of Calibre libraries over WebDAV, such as from Nextcloud.
//!
//! Users have no access to the files of the server, so what is needed is downloaded to a
//! temporary folder, then imported like any folder (`CalibreLibrary::open`).
//!
//! How it works:
//! - credentials are given at each call, and never stored nor logged;
//! - HTTPS is required;
//! - only metadata.db, then the files and covers it mentions, are downloaded, and not
//!   the whole remote folder;
//! - remote files that are missing are skipped.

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
use crate::error::AppError;

/// Largest `metadata.db`: about ten times that of 50,000 books.
const MAX_DATABASE_BYTES: u64 = 1 << 30;
/// Limit for all the files of an import, unless the server has another one.
const DEFAULT_MAX_BYTES: u64 = 20 << 30;
const MAX_DURATION: Duration = Duration::from_secs(6 * 60 * 60);

/// What the operator of the server decides, from the environment.
pub struct Limits {
    /// Hosts that may have an address of the local network.
    pub local_hosts: Vec<String>,
    /// Size of all files together, and of each book or cover.
    pub total: u64,
    pub file: u64,
}

impl Limits {
    pub fn from_env(file: u64) -> anyhow::Result<Self> {
        let read = |name| std::env::var(name).unwrap_or_default();
        let total = match read("RAYONNE_WEBDAV_MAX_BYTES").trim() {
            "" => DEFAULT_MAX_BYTES,
            text => text
                .parse()
                .context("RAYONNE_WEBDAV_MAX_BYTES is not a number of bytes")?,
        };
        Ok(Self {
            local_hosts: hosts(&read("RAYONNE_WEBDAV_LOCAL_HOSTS")),
            total,
            file,
        })
    }
}

fn hosts(list: &str) -> Vec<String> {
    let names = list.split(',').map(|host| host.trim().to_lowercase());
    names.filter(|host| !host.is_empty()).collect()
}

/// How to connect, given by the user and never stored.
#[derive(Deserialize)]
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
        let path = std::env::temp_dir().join(format!("rayonne-webdav-{}", uuid::Uuid::new_v4()));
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
fn file_url(base: &Url, remote_path: &str, rel: &str) -> Url {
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

#[derive(Debug, PartialEq)]
enum Got {
    File,
    Missing,
    TooLarge,
}

/// Writes a remote file to `path`, up to `limit` bytes.
async fn download(
    client: &reqwest::Client,
    url: Url,
    source: &WebDavSource,
    path: &Path,
    limit: u64,
    left: &mut u64,
) -> Result<Got, AppError> {
    // Never log the whole address, which tells the names of folders, nor the credentials.
    let request = client
        .get(url)
        .basic_auth(&source.username, Some(&source.password));
    let mut answer = request.send().await.map_err(|_| unreachable())?;
    match answer.status() {
        StatusCode::NOT_FOUND => return Ok(Got::Missing),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            let message = "the server refuses this user name or password";
            return Err(AppError::Rejected("webdav_refused", message.to_string()));
        }
        status if !status.is_success() => return Err(unreachable()),
        _ => {}
    }
    if answer.content_length().is_some_and(|size| size > limit) {
        return Ok(Got::TooLarge);
    }

    let mut file = tokio::fs::File::create(path).await.context("temp file")?;
    let mut size = 0;
    // The announced size may be missing or wrong.
    while let Some(piece) = answer.chunk().await.map_err(|_| unreachable())? {
        size += piece.len() as u64;
        *left = left.checked_sub(piece.len() as u64).ok_or_else(too_large)?;
        if size > limit {
            drop(file);
            tokio::fs::remove_file(path).await.context("temp file")?;
            return Ok(Got::TooLarge);
        }
        file.write_all(&piece).await.context("temp file")?;
    }
    file.flush().await.context("temp file")?;
    Ok(Got::File)
}

pub fn busy() -> AppError {
    let message = "another import of yours is in progress";
    AppError::Rejected("webdav_busy", message.to_string())
}

/// Users with an import in progress: several at once would add their limits up.
static IMPORTING: Mutex<Option<HashSet<uuid::Uuid>>> = Mutex::new(None);

struct Turn(uuid::Uuid);

impl Turn {
    fn take(user: uuid::Uuid) -> Result<Self, AppError> {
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
    _folder: TempDir,
    _turn: Turn,
}

/// Downloads what a report needs, or with `files`, what an import needs. Files
/// that are missing or too large are left out, and the import tells so.
pub async fn fetch(
    source: &WebDavSource,
    limits: &Limits,
    user: uuid::Uuid,
    files: bool,
) -> Result<Fetched, AppError> {
    let turn = Turn::take(user)?;
    let download = fetch_within(source, limits, files);
    let (library, folder) = tokio::time::timeout(MAX_DURATION, download)
        .await
        .map_err(|_| too_large())??;
    Ok(Fetched {
        library,
        _folder: folder,
        _turn: turn,
    })
}

async fn fetch_within(
    source: &WebDavSource,
    limits: &Limits,
    files: bool,
) -> Result<(CalibreLibrary, TempDir), AppError> {
    fetch_from(&https_url(&source.url)?, source, limits, files).await
}

pub async fn fetch_from(
    base: &Url,
    source: &WebDavSource,
    limits: &Limits,
    files: bool,
) -> Result<(CalibreLibrary, TempDir), AppError> {
    let client = connect(base, &limits.local_hosts).await?;
    let folder = TempDir::new()?;
    let mut left = limits.total;

    let url = file_url(base, &source.remote_path, "metadata.db");
    let path = folder.path().join("metadata.db");
    match download(&client, url, source, &path, MAX_DATABASE_BYTES, &mut left).await? {
        Got::File => {}
        Got::TooLarge => return Err(too_large()),
        Got::Missing => return Err(no_library()),
    }
    let library = CalibreLibrary::open_chosen(folder.path())?;
    if !files {
        return Ok((library, folder));
    }

    for book in &library.books {
        let names = book.formats.iter();
        let mut names: Vec<_> = names
            .map(|f| format!("{}.{}", f.name, f.format.to_lowercase()))
            .collect();
        if book.has_cover {
            names.push("cover.jpg".to_string());
        }
        let book_folder = folder.path().join(&book.path);
        std::fs::create_dir_all(&book_folder).context("temp folder")?;
        for name in names {
            let url = file_url(base, &source.remote_path, &format!("{}/{name}", book.path));
            let path = book_folder.join(&name);
            download(&client, url, source, &path, limits.file, &mut left).await?;
        }
    }
    Ok((library, folder))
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

    const LIMITS: Limits = Limits {
        local_hosts: Vec::new(),
        total: 1000,
        file: 100,
    };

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
        let allowed = Limits {
            local_hosts: hosts("127.0.0.1"),
            ..LIMITS
        };
        for limits in [&LIMITS, &allowed] {
            let answer = fetch(&source("https://127.0.0.1:1/"), limits, user, true).await;
            assert_eq!(code(answer), "webdav_unreachable");
        }
        let plain = fetch(&source("http://example.org/"), &LIMITS, user, true).await;
        assert_eq!(code(plain), "webdav_address");

        let turn = Turn::take(user).unwrap();
        let second = fetch(&source("https://127.0.0.1:1/"), &LIMITS, user, true).await;
        assert_eq!(code(second), "webdav_busy");
        drop(turn);
        assert!(Turn::take(user).is_ok());
    }

    /// Files below a folder, with their content.
    fn tree(root: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
        let mut files = std::collections::BTreeMap::new();
        let mut folders = vec![root.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    let name = path.strip_prefix(root).unwrap().to_path_buf();
                    files.insert(name, std::fs::read(path).unwrap());
                }
            }
        }
        files
    }

    #[tokio::test]
    async fn a_remote_library_arrives_whole() {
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
        let limits = Limits {
            local_hosts: hosts("localhost"),
            total: 10_000_000,
            file: 1_000_000,
        };
        let (library, folder) = fetch_from(&base, &source, &limits, true).await.unwrap();
        assert!(!library.books.is_empty());
        let (sent, received) = (tree(&root), tree(folder.path()));
        assert!(sent.len() > 1);
        assert_eq!(sent, received);

        // As Calibre 9 leaves it.
        crate::export::tests::upgrade_to_calibre_9(&root);
        let (library, folder) = fetch_from(&base, &source, &limits, false).await.unwrap();
        assert_eq!(library.books[0].isbn.as_deref(), Some("9782070000000"));
        assert_eq!(tree(folder.path()).len(), 1);
        let refused = fetch_from(&base, &source, &LIMITS, true).await;
        assert_eq!(code(refused), "webdav_unreachable");
        let short = Limits {
            total: 1000,
            ..limits
        };
        let refused = fetch_from(&base, &source, &short, true).await;
        assert_eq!(code(refused), "webdav_too_large");

        // Missing is not the same as unreadable.
        std::fs::write(root.join("metadata.db"), "not a database").unwrap();
        let refused = fetch_from(&base, &source, &short, true).await;
        assert_eq!(code(refused), "import_failed");
        std::fs::remove_file(root.join("metadata.db")).unwrap();
        let refused = fetch_from(&base, &source, &short, true).await;
        assert_eq!(code(refused), "webdav_no_library");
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
        let mut left = 1000;
        let get = async |name: &str, left: &mut u64| {
            let url = file_url(&base, "", name);
            let got = download(&client, url, &source, &path, 100, left).await;
            (got, path.exists())
        };

        let (got, _) = get("small", &mut left).await;
        assert_eq!((got.unwrap(), left), (Got::File, 990));
        assert_eq!(std::fs::read(&path).unwrap(), b"0123456789");
        assert_eq!(get("missing", &mut left).await.0.unwrap(), Got::Missing);
        assert_eq!(get("large", &mut left).await.0.unwrap(), Got::TooLarge);
        let (got, exists) = get("endless", &mut left).await;
        assert_eq!((got.unwrap(), exists), (Got::TooLarge, false));
        assert_eq!(code(get("endless", &mut 50).await.0), "webdav_too_large");
        assert_eq!(code(get("refused", &mut left).await.0), "webdav_refused");
        assert_eq!(code(get("broken", &mut left).await.0), "webdav_unreachable");
    }
}
