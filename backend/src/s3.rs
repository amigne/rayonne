//! Dorsal de stockage objet compatible S3.
//!
//! Implémente le trait [`crate::storage::ObjectStore`] au-dessus de l'API REST
//! S3 (PUT/GET/DELETE d'objet) avec signature AWS Signature Version 4 faite
//! main (aucun SDK lourd). Le chiffrement reste **côté client** : ce dorsal ne
//! reçoit et ne rend que des octets déjà chiffrés par `EncryptedStore`, sous
//! des noms d'objets neutres. Le bucket ne contient donc que du chiffré.
//!
//! Configuration (variables d'environnement) :
//! - `RAYONNE_S3_BUCKET`   : nom du bucket (active le dorsal S3 s'il est défini) ;
//! - `RAYONNE_S3_REGION`   : région (défaut `us-east-1`) ;
//! - `RAYONNE_S3_ENDPOINT` : endpoint complet (ex. `https://s3.amazonaws.com`
//!   ou `http://minio:9000` pour un compatible) ;
//! - `RAYONNE_S3_ACCESS_KEY_ID` / `RAYONNE_S3_SECRET_ACCESS_KEY` : identifiants ;
//! - `RAYONNE_S3_PATH_STYLE` : `true` pour l'adressage « path-style »
//!   (recommandé pour MinIO et la plupart des compatibles ; défaut `true`).

use std::future::Future;
use std::io::Read;
use std::ops::Range;
use std::sync::{mpsc, LazyLock};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use axum::body::Bytes;
use hmac::{Hmac, Mac};
use reqwest::{Method, Response, StatusCode};
use sha2::{Digest, Sha256};
use tokio::runtime::Runtime;

use crate::storage::{Object, ObjectStore};

type HmacSha256 = Hmac<Sha256>;

const ALGORITHM: &str = "AWS4-HMAC-SHA256";
const SERVICE: &str = "s3";

/// Configuration du dorsal S3, lue depuis l'environnement.
#[derive(Clone)]
pub struct S3Config {
    pub bucket: String,
    pub region: String,
    pub endpoint: String,
    pub access_key: String,
    pub secret_key: String,
    pub path_style: bool,
}

impl S3Config {
    /// Reads the settings from the environment. Returns None without a bucket:
    /// files then go to the local disk.
    pub fn from_env() -> Result<Option<Self>> {
        Self::read(|name| std::env::var(name).ok())
    }

    fn read(variable: impl Fn(&str) -> Option<String>) -> Result<Option<Self>> {
        // Docker Compose passes the variables that are not set as empty ones.
        let read = |name: &str| {
            let value = variable(&format!("RAYONNE_S3_{name}"))?;
            Some(value.trim().to_string()).filter(|value| !value.is_empty())
        };
        let Some(bucket) = read("BUCKET") else {
            return Ok(None);
        };
        let needed = |name: &str| {
            read(name).with_context(|| {
                format!("RAYONNE_S3_{name} is not set: the bucket {bucket} needs it")
            })
        };
        Ok(Some(Self {
            access_key: needed("ACCESS_KEY_ID")?,
            secret_key: needed("SECRET_ACCESS_KEY")?,
            region: read("REGION").unwrap_or_else(|| "us-east-1".to_string()),
            endpoint: read("ENDPOINT").unwrap_or_else(|| "https://s3.amazonaws.com".to_string()),
            path_style: read("PATH_STYLE").is_none_or(|value| value != "false"),
            bucket,
        }))
    }
}

/// Dorsal S3-compatible.
pub struct S3Store {
    cfg: S3Config,
    client: reqwest::Client,
    host: String,
    base: String,
}

impl S3Store {
    pub fn new(cfg: S3Config) -> Result<Self> {
        let endpoint = cfg.endpoint.trim_end_matches('/').to_string();
        let host = endpoint
            .split("://")
            .nth(1)
            .ok_or_else(|| anyhow!("RAYONNE_S3_ENDPOINT invalide : {}", cfg.endpoint))?
            .to_string();
        // Adressage path-style : {endpoint}/{bucket}/{key}.
        // Adressage vhost : {scheme}://{bucket}.{host}/{key}.
        let base = if cfg.path_style {
            format!("{endpoint}/{}", cfg.bucket)
        } else {
            endpoint.clone()
        };
        // No limit on the whole time: a large file takes long on a slow line.
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(60))
            .build()
            .context("client HTTP S3")?;
        Ok(Self {
            cfg,
            client,
            host,
            base,
        })
    }

    /// Hôte et URI canonique (encodée) pour une clé d'objet donnée.
    fn host_and_uri(&self, key: &str) -> (String, String) {
        if self.cfg.path_style {
            (
                self.host.clone(),
                format!(
                    "/{}/{}",
                    uri_encode(&self.cfg.bucket, true),
                    uri_encode(key, true)
                ),
            )
        } else {
            (
                format!("{}.{}", self.cfg.bucket, self.host),
                format!("/{}", uri_encode(key, true)),
            )
        }
    }

    fn url(&self, key: &str) -> String {
        if self.cfg.path_style {
            format!("{}/{}", self.base, key)
        } else {
            let scheme = self.cfg.endpoint.split("://").next().unwrap_or("https");
            format!("{scheme}://{}.{}/{}", self.cfg.bucket, self.host, key)
        }
    }

    fn signed_headers(
        &self,
        method: &str,
        key: &str,
        payload: &[u8],
    ) -> Result<reqwest::header::HeaderMap> {
        let (host, canonical_uri) = self.host_and_uri(key);
        let (amz_date, datestamp) = now_amz();
        let payload_hash = hex::encode(Sha256::digest(payload));

        let headers = [
            ("host", host.as_str()),
            ("x-amz-content-sha256", payload_hash.as_str()),
            ("x-amz-date", amz_date.as_str()),
        ];
        let authorization = sign_v4(
            method,
            &canonical_uri,
            "",
            &headers,
            &payload_hash,
            &self.cfg.access_key,
            &self.cfg.secret_key,
            &self.cfg.region,
            SERVICE,
            &amz_date,
            &datestamp,
        )?;

        let mut map = reqwest::header::HeaderMap::new();
        map.insert("x-amz-content-sha256", payload_hash.parse().unwrap());
        map.insert("x-amz-date", amz_date.parse().unwrap());
        map.insert(
            reqwest::header::AUTHORIZATION,
            authorization
                .parse()
                .map_err(|_| anyhow!("en-tête Authorization invalide"))?,
        );
        Ok(map)
    }
}

/// Runs the requests. They have their own threads, because the storage is called
/// from everywhere: a client that waits by itself refuses to work in the
/// asynchronous part of the server.
static REQUESTS: LazyLock<Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("s3")
        .enable_all()
        .build()
        .expect("threads for S3")
});

/// Waits for a request.
fn wait<T: Send + 'static>(work: impl Future<Output = T> + Send + 'static) -> Result<T> {
    let (done, result) = mpsc::sync_channel(1);
    REQUESTS.spawn(async move {
        // Nobody listens any more if the caller has gone.
        done.send(work.await).ok();
    });
    result.recv().context("S3 request interrupted")
}

/// The content of an object, read as it arrives.
struct Body {
    /// None once all has arrived, or after an error.
    rest: Option<Response>,
    chunk: Bytes,
}

impl Read for Body {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        while self.chunk.is_empty() {
            let Some(mut response) = self.rest.take() else {
                return Ok(0);
            };
            let next = async move { (response.chunk().await, response) };
            let (chunk, response) = wait(next).map_err(std::io::Error::other)?;
            match chunk.map_err(std::io::Error::other)? {
                Some(chunk) => (self.chunk, self.rest) = (chunk, Some(response)),
                None => return Ok(0),
            }
        }
        let size = into.len().min(self.chunk.len());
        into[..size].copy_from_slice(&self.chunk.split_to(size));
        Ok(size)
    }
}

impl S3Store {
    /// Sends a request, and gives its answer if it succeeds.
    fn send(
        &self,
        method: Method,
        key: &str,
        payload: &[u8],
        range: Option<String>,
    ) -> Result<Answer> {
        let mut headers = self.signed_headers(method.as_str(), key, payload)?;
        if let Some(range) = range {
            headers.insert(reqwest::header::RANGE, range.parse()?);
        }
        let request = self
            .client
            .request(method.clone(), self.url(key))
            .headers(headers)
            .body(payload.to_vec());
        let answer = wait(async move {
            let response = request.send().await?;
            let status = response.status();
            Ok::<_, reqwest::Error>(match status.is_success() {
                true => Ok(response),
                false => Err((status, response.text().await.unwrap_or_default())),
            })
        })?;
        match answer.with_context(|| format!("{method} S3 {key}"))? {
            Ok(response) => Ok(Answer::Found(response)),
            Err((StatusCode::NOT_FOUND, _)) => Ok(Answer::Missing),
            Err((status, text)) => Err(anyhow!("{method} S3 {key} : {status} {text}")),
        }
    }

    fn fetch(&self, key: &str, range: Option<String>) -> Result<Response> {
        match self.send(Method::GET, key, b"", range)? {
            Answer::Found(response) => Ok(response),
            Answer::Missing => Err(anyhow!("GET S3 {key}: there is no such object")),
        }
    }
}

enum Answer {
    Found(Response),
    Missing,
}

fn body(response: Response) -> Box<dyn Read + Send> {
    Box::new(Body {
        rest: Some(response),
        chunk: Bytes::new(),
    })
}

impl ObjectStore for S3Store {
    fn put(&self, key: &str, bytes: &[u8]) -> Result<()> {
        match self.send(Method::PUT, key, bytes, None)? {
            Answer::Found(_) => Ok(()),
            Answer::Missing => Err(anyhow!("PUT S3 {key}: there is no such bucket")),
        }
    }

    fn get(&self, key: &str) -> Result<Object> {
        let response = self.fetch(key, None)?;
        let len = response.content_length();
        Ok((body(response), len))
    }

    fn get_range(&self, key: &str, range: Range<u64>) -> Result<(Box<dyn Read + Send>, u64)> {
        let bytes = format!("bytes={}-{}", range.start, range.end - 1);
        let response = self.fetch(key, Some(bytes))?;
        let total = response
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|value| value.to_str().ok()?.rsplit('/').next()?.parse().ok())
            .with_context(|| format!("GET S3 {key}: the server does not support ranges"))?;
        Ok((body(response), total))
    }

    fn delete(&self, key: &str) -> Result<()> {
        // One that is already gone is not an error.
        self.send(Method::DELETE, key, b"", None).map(|_| ())
    }
}

/// Encodage URI RFC 3986 ; `preserve_slash` conserve `/` (segments de chemin).
fn uri_encode(input: &str, preserve_slash: bool) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        let unreserved = b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'~')
            || (preserve_slash && b == b'/');
        if unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepte toute longueur de clé");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

/// Dérive la clé de signature SigV4 puis signe la chaîne à signer.
#[allow(clippy::too_many_arguments)]
fn sign_v4(
    method: &str,
    canonical_uri: &str,
    canonical_query: &str,
    headers: &[(&str, &str)],
    payload_hash: &str,
    access_key: &str,
    secret_key: &str,
    region: &str,
    service: &str,
    amz_date: &str,
    datestamp: &str,
) -> Result<String> {
    // En-têtes signés, triés par nom (minuscule).
    let mut sorted = headers.to_vec();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let canonical_headers: String = sorted
        .iter()
        .map(|(k, v)| format!("{}:{}\n", k.to_lowercase(), v.trim()))
        .collect();
    let signed_headers = sorted
        .iter()
        .map(|(k, _)| k.to_lowercase())
        .collect::<Vec<_>>()
        .join(";");

    let canonical_request = format!(
        "{method}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let scope = format!("{datestamp}/{region}/{service}/aws4_request");
    let string_to_sign = format!(
        "{ALGORITHM}\n{amz_date}\n{scope}\n{}",
        hex::encode(Sha256::digest(canonical_request.as_bytes()))
    );

    let k_date = hmac(format!("AWS4{secret_key}").as_bytes(), datestamp.as_bytes());
    let k_region = hmac(&k_date, region.as_bytes());
    let k_service = hmac(&k_region, service.as_bytes());
    let k_signing = hmac(&k_service, b"aws4_request");
    let signature = hex::encode(hmac(&k_signing, string_to_sign.as_bytes()));

    Ok(format!(
        "{ALGORITHM} Credential={access_key}/{scope}, SignedHeaders={signed_headers}, Signature={signature}"
    ))
}

/// Horodatage SigV4 courant : (`YYYYMMDDTHHMMSSZ`, `YYYYMMDD`).
fn now_amz() -> (String, String) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    format_amz(secs)
}

fn format_amz(secs: i64) -> (String, String) {
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (h, mi, s) = (sod / 3600, (sod % 3600) / 60, sod % 60);
    let (y, m, d) = civil_from_days(days);
    (
        format!("{y:04}{m:02}{d:02}T{h:02}{mi:02}{s:02}Z"),
        format!("{y:04}{m:02}{d:02}"),
    )
}

/// Conversion jours-depuis-epoch → date civile (algorithme de Howard Hinnant).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::http::StatusCode;

    use super::*;
    use crate::test_support::TestApp;

    /// A bucket that the test and the application both use.
    struct Shared(Arc<S3Store>);

    impl ObjectStore for Shared {
        fn put(&self, key: &str, bytes: &[u8]) -> Result<()> {
            self.0.put(key, bytes)
        }

        fn get(&self, key: &str) -> Result<Object> {
            self.0.get(key)
        }

        fn get_range(&self, key: &str, range: Range<u64>) -> Result<(Box<dyn Read + Send>, u64)> {
            self.0.get_range(key, range)
        }

        fn delete(&self, key: &str) -> Result<()> {
            self.0.delete(key)
        }
    }

    #[test]
    fn date_formatting() {
        // 1440938160 = 2015-08-30T12:36:00Z (vecteur de la suite de test AWS).
        assert_eq!(
            format_amz(1_440_938_160),
            ("20150830T123600Z".to_string(), "20150830".to_string())
        );
    }

    #[test]
    fn sigv4_matches_aws_get_vanilla_vector() {
        // Vecteur officiel « get-vanilla » de la suite de test AWS SigV4.
        let payload_hash = hex::encode(Sha256::digest(b""));
        let auth = sign_v4(
            "GET",
            "/",
            "",
            &[
                ("host", "example.amazonaws.com"),
                ("x-amz-date", "20150830T123600Z"),
            ],
            &payload_hash,
            "AKIDEXAMPLE",
            "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
            "us-east-1",
            "service",
            "20150830T123600Z",
            "20150830",
        )
        .unwrap();
        assert_eq!(
            auth,
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, \
             SignedHeaders=host;x-amz-date, \
             Signature=5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
        );
    }

    #[test]
    fn ranges_are_asked_for_and_read() {
        use std::io::{BufRead, BufReader, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request: Vec<String> = BufReader::new(stream.try_clone().unwrap())
                .lines()
                .map_while(|line| line.ok().filter(|line| !line.is_empty()))
                .collect();
            stream
                .write_all(
                    b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 10-13/99\r\n\
                      Content-Length: 4\r\nConnection: close\r\n\r\nabcd",
                )
                .unwrap();
            request
        });
        let store = S3Store::new(S3Config {
            bucket: "books".to_string(),
            region: "us-east-1".to_string(),
            endpoint,
            access_key: "id".to_string(),
            secret_key: "secret".to_string(),
            path_style: true,
        })
        .unwrap();
        let (mut part, total) = store.get_range("name", 10..14).unwrap();
        let mut content = String::new();
        part.read_to_string(&mut content).unwrap();
        assert_eq!((content.as_str(), total), ("abcd", 99));
        let request = server.join().unwrap().join("\n").to_lowercase();
        assert!(request.contains("range: bytes=10-13"), "{request}");
    }

    fn settings(set: &[(&str, &str)]) -> Result<Option<S3Config>> {
        S3Config::read(|name| {
            let found = set.iter().find(|(known, _)| *known == name);
            found.map(|(_, value)| value.to_string())
        })
    }

    #[test]
    fn empty_settings_are_like_absent_ones() {
        // As `docker-compose.yml` passes them with only a bucket and keys.
        let config = settings(&[
            ("RAYONNE_S3_BUCKET", "books"),
            ("RAYONNE_S3_REGION", ""),
            ("RAYONNE_S3_ENDPOINT", " "),
            ("RAYONNE_S3_ACCESS_KEY_ID", "id"),
            ("RAYONNE_S3_SECRET_ACCESS_KEY", "secret"),
            ("RAYONNE_S3_PATH_STYLE", ""),
        ]);
        let config = config.unwrap().unwrap();
        assert_eq!(config.region, "us-east-1");
        assert_eq!(config.endpoint, "https://s3.amazonaws.com");
        assert!(config.path_style);
        let store = S3Store::new(config).unwrap();
        assert_eq!(store.url("name"), "https://s3.amazonaws.com/books/name");

        for none in [&[][..], &[("RAYONNE_S3_BUCKET", " ")]] {
            assert!(settings(none).unwrap().is_none());
        }
    }

    #[test]
    fn missing_keys_are_named() {
        let mut set = vec![("RAYONNE_S3_BUCKET", "books")];
        for (missing, value) in [
            ("RAYONNE_S3_ACCESS_KEY_ID", "id"),
            ("RAYONNE_S3_SECRET_ACCESS_KEY", "secret"),
        ] {
            let error = settings(&set).err().unwrap().to_string();
            assert!(error.contains(missing), "{error}");
            set.push((missing, " "));
            assert!(settings(&set).is_err());
            set.pop();
            set.push((missing, value));
        }
        assert!(settings(&set).unwrap().is_some());
    }

    /// The real server of the tests, with a new bucket. See AGENTS.md.
    fn test_server() -> Option<S3Config> {
        let Ok(endpoint) = std::env::var("RAYONNE_TEST_S3") else {
            // Nobody would notice that CI no longer runs these tests.
            assert!(std::env::var("CI").is_err(), "RAYONNE_TEST_S3 is not set");
            eprintln!("not tested: RAYONNE_TEST_S3 is not set");
            return None;
        };
        let config = S3Config {
            bucket: format!("test-{}", uuid::Uuid::new_v4()),
            region: "us-east-1".to_string(),
            endpoint,
            access_key: "test-access".to_string(),
            secret_key: "test-secret".to_string(),
            path_style: true,
        };
        // Written without a name, it is the bucket itself.
        S3Store::new(config.clone()).unwrap().put("", b"").unwrap();
        Some(config)
    }

    fn all(mut object: Box<dyn Read + Send>) -> Vec<u8> {
        let mut content = Vec::new();
        object.read_to_end(&mut content).unwrap();
        content
    }

    #[test]
    fn objects_go_to_a_real_server_and_back() {
        let Some(config) = test_server() else { return };
        let store = S3Store::new(config.clone()).unwrap();
        let content: Vec<u8> = (0..100_000u32).map(|i| i as u8).collect();
        store.put("0123abcd", &content).unwrap();
        let (object, size) = store.get("0123abcd").unwrap();
        assert_eq!(size, Some(100_000));
        assert_eq!(all(object), content);
        let (part, total) = store.get_range("0123abcd", 500..700).unwrap();
        assert_eq!((all(part), total), (content[500..700].to_vec(), 100_000));

        store.delete("0123abcd").unwrap();
        assert!(store.get("0123abcd").is_err());
        store.delete("0123abcd").unwrap();

        // The server checks who asks.
        let secret_key = "wrong".to_string();
        let stranger = S3Store::new(S3Config {
            secret_key,
            ..config
        })
        .unwrap();
        assert!(stranger.put("0123abcd", b"x").is_err());
    }

    #[sqlx::test]
    async fn a_book_lives_encrypted_in_the_bucket(pool: sqlx::PgPool) {
        let Some(config) = test_server() else { return };
        // Opened here as the server does when it starts.
        let bucket = Arc::new(S3Store::new(config).unwrap());
        let app = TestApp::with_storage(pool.clone(), Box::new(Shared(bucket.clone())));
        let library = app.library().await;
        let admin = app.member(library, "admin", true).await;
        let content = b"%PDF-1.4 The Count of Monte Cristo";
        let status = app
            .upload(&admin, library, "monte-cristo.pdf", content)
            .await;
        assert_eq!(status, StatusCode::OK);

        let (book, name, sha256): (uuid::Uuid, String, String) =
            sqlx::query_as("SELECT book_id, object_key, sha256 FROM book_formats")
                .fetch_one(&pool)
                .await
                .unwrap();
        // The name tells nothing, not even that the content is a known one.
        assert!(name.bytes().all(|b| b.is_ascii_hexdigit()), "{name}");
        assert_ne!(name, sha256);
        let stored = all(bucket.get(&name).unwrap().0);
        let holds = |text: &[u8]| stored.windows(text.len()).any(|part| part == text);
        assert!(!holds(b"%PDF") && !holds(b"Monte") && !holds(b"monte"));

        let path = format!("/books/{book}/formats/PDF");
        let (status, read) = app.get(&admin, &path).await;
        assert_eq!((status, read.as_slice()), (StatusCode::OK, &content[..]));

        app.post(
            &admin,
            &format!("/books/{book}/trash"),
            serde_json::json!({}),
        )
        .await;
        let status = app.delete(&admin, &format!("/books/{book}")).await;
        assert_eq!(status, StatusCode::OK);
        assert!(bucket.get(&name).is_err());
    }

    #[test]
    fn uri_encode_rules() {
        assert_eq!(uri_encode("abc-_.~", true), "abc-_.~");
        assert_eq!(uri_encode("a/b", true), "a/b");
        assert_eq!(uri_encode("a/b", false), "a%2Fb");
        assert_eq!(uri_encode("a b", true), "a%20b");
    }
}
