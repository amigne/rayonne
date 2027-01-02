//! Storage in an S3-compatible service.
//!
//! Implements [`crate::storage::ObjectStore`] over the REST API of S3 (PUT, GET and
//! DELETE of objects), and signs the requests itself (AWS Signature Version 4), without
//! an SDK. Encryption stays **on this side**: `EncryptedStore` gives bytes that are
//! already encrypted, under neutral names, so the bucket holds nothing readable.
//!
//! Settings, from the environment:
//! - `RAYONNE_S3_BUCKET`: name of the bucket. S3 is used when it is set;
//! - `RAYONNE_S3_REGION`: region (`us-east-1` by default);
//! - `RAYONNE_S3_ENDPOINT`: complete address, such as `https://s3.amazonaws.com`, or
//!   `http://minio:9000` for a compatible service;
//! - `RAYONNE_S3_ACCESS_KEY_ID` / `RAYONNE_S3_SECRET_ACCESS_KEY`: credentials;
//! - `RAYONNE_S3_PATH_STYLE`: `true` to put the bucket in the path (the default, right
//!   for MinIO and most compatible services).

use std::future::Future;
use std::io::Read;
use std::ops::Range;
use std::sync::{mpsc, LazyLock};
use std::time::{Duration, SystemTime};

use anyhow::{anyhow, ensure, Context, Result};
use axum::body::Bytes;
use hmac::{Hmac, Mac};
use reqwest::{Method, Response, StatusCode};
use sha2::{Digest, Sha256};
use tokio::runtime::Runtime;

use crate::outside;
use crate::storage::{self, Object, ObjectStore};

type HmacSha256 = Hmac<Sha256>;

const ALGORITHM: &str = "AWS4-HMAC-SHA256";
const SERVICE: &str = "s3";
/// Of an answer that is not a file. A list has a thousand names at most.
const MAX_ANSWER: u64 = 4 << 20;

/// Settings of the S3 storage, from the environment.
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

/// S3-compatible storage.
pub struct S3Store {
    cfg: S3Config,
    client: reqwest::Client,
    /// For what has a content, which takes long to leave on a slow line.
    sender: reqwest::Client,
    host: String,
    base: String,
}

impl S3Store {
    pub fn new(cfg: S3Config) -> Result<Self> {
        Self::with_wait(cfg, Duration::from_secs(60))
    }

    /// `wait` is how long the service can stay silent.
    fn with_wait(cfg: S3Config, wait: Duration) -> Result<Self> {
        let endpoint = cfg.endpoint.trim_end_matches('/').to_string();
        let host = endpoint
            .split("://")
            .nth(1)
            .ok_or_else(|| anyhow!("invalid RAYONNE_S3_ENDPOINT: {}", cfg.endpoint))?
            .to_string();
        // Bucket in the path: {endpoint}/{bucket}/{key}.
        // Bucket in the host: {scheme}://{bucket}.{host}/{key}.
        let base = if cfg.path_style {
            format!("{endpoint}/{}", cfg.bucket)
        } else {
            endpoint.clone()
        };
        // No limit on the whole time: a large file takes long on a slow line.
        let client = || {
            // A signature is only right for one address.
            let none = reqwest::redirect::Policy::none();
            let client = reqwest::Client::builder().redirect(none);
            client.connect_timeout(Duration::from_secs(10))
        };
        // This one also counts the time that a content takes to leave.
        let sender = client().timeout(SENDING).build();
        let client = client().read_timeout(wait).build();
        let client = client.context("HTTP client for S3")?;
        let sender = sender.context("HTTP client for S3")?;
        Ok(Self {
            cfg,
            client,
            sender,
            host,
            base,
        })
    }

    /// Host and canonical URI (encoded) of an object.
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
        query: &str,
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
            query,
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
                .map_err(|_| anyhow!("invalid Authorization header"))?,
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
    /// Sends a request, and gives its answer if it succeeds. Without a key, it is about the
    /// bucket. `query` is in alphabetical order.
    fn send(
        &self,
        method: Method,
        key: &str,
        query: &[(&str, &str)],
        payload: Bytes,
        range: Option<String>,
    ) -> Result<Answer> {
        let query: Vec<String> = query
            .iter()
            .map(|(name, value)| format!("{name}={}", uri_encode(value, false)))
            .collect();
        let query = query.join("&");
        let mut headers = self.signed_headers(method.as_str(), key, &query, &payload)?;
        if let Some(range) = range {
            headers.insert(reqwest::header::RANGE, range.parse()?);
        }
        let mut url = self.url(key);
        if !query.is_empty() {
            url = format!("{url}?{query}");
        }
        let client = match payload.is_empty() {
            true => &self.client,
            false => &self.sender,
        };
        let request = client
            .request(method.clone(), url)
            .headers(headers)
            .body(payload);
        let answer = wait(async move {
            let response = request.send().await?;
            let status = response.status();
            Ok::<_, reqwest::Error>(match status.is_success() {
                true => Ok(response),
                false => Err((status, outside::reason(response).await)),
            })
        })?;
        match answer.with_context(|| format!("{method} S3 {key}"))? {
            Ok(response) => Ok(Answer::Found(response)),
            // Without its bucket, nothing says that the object is gone.
            Err((StatusCode::NOT_FOUND, text)) if !text.contains("NoSuchBucket") => {
                Ok(Answer::Missing)
            }
            Err((status, text)) => Err(anyhow!("{method} S3 {key}: {status} {text}")),
        }
    }

    fn fetch(&self, key: &str, range: Option<String>) -> Result<Response> {
        match self.send(Method::GET, key, &[], Bytes::new(), range)? {
            Answer::Found(response) => Ok(response),
            Answer::Missing => Err(anyhow!("GET S3 {key}: there is no such object")),
        }
    }
}

/// Size of the parts of a large object. A service takes 10,000 of them at most, so 160 GB,
/// and 5 GB in one request.
const PART: usize = 16 << 20;
/// To send a part and get its answer: enough at 250 kbit/s.
const SENDING: Duration = Duration::from_secs(10 * 60);
/// Times that a part is sent, before the whole transfer fails.
const TRIES: u32 = 3;

/// Large objects are sent in parts, so that only one is in memory.
impl S3Store {
    fn put_whole(&self, key: &str, content: Bytes) -> Result<()> {
        match self.send(Method::PUT, key, &[], content, None)? {
            Answer::Found(_) => Ok(()),
            Answer::Missing => Err(anyhow!("PUT S3 {key}: there is no such bucket")),
        }
    }

    fn put_parts(&self, key: &str, first: Bytes, rest: &mut dyn Read) -> Result<()> {
        let started = self.ask(Method::POST, key, &[("uploads", "")], Bytes::new())?;
        let upload = value_of(&started, "UploadId")
            .with_context(|| format!("POST S3 {key}: no identifier of the transfer"))?;
        let sent = self.send_parts(key, &upload, first, rest);
        if sent.is_err() {
            if let Err(e) = self.abort(key, &upload) {
                tracing::warn!(key, error = %format!("{e:#}"), "unfinished transfer left in S3");
            }
        }
        sent
    }

    fn send_parts(&self, key: &str, upload: &str, first: Bytes, rest: &mut dyn Read) -> Result<()> {
        let mut parts = String::new();
        let mut part = first;
        for number in 1.. {
            let tag = self.send_part(key, upload, number, &part)?;
            let tag = tag.replace('&', "&amp;").replace('<', "&lt;");
            parts.push_str(&format!(
                "<Part><PartNumber>{number}</PartNumber><ETag>{tag}</ETag></Part>"
            ));
            part = read_part(rest)?;
            if part.is_empty() {
                break;
            }
        }
        let list = format!("<CompleteMultipartUpload>{parts}</CompleteMultipartUpload>");
        let answer = self.ask(Method::POST, key, &[("uploadId", upload)], list.into())?;
        // It can fail after it began to answer that all is well.
        anyhow::ensure!(
            answer.contains("<CompleteMultipartUploadResult"),
            "POST S3 {key}: {answer}"
        );
        Ok(())
    }

    /// Returns the tag that the service gives to this part.
    fn send_part(&self, key: &str, upload: &str, number: u32, part: &Bytes) -> Result<String> {
        let query = [("partNumber", &*number.to_string()), ("uploadId", upload)];
        let mut tries = 0;
        loop {
            tries += 1;
            match self.send(Method::PUT, key, &query, part.clone(), None) {
                Ok(Answer::Found(response)) => {
                    let tag = response.headers().get(reqwest::header::ETAG);
                    let tag = tag.and_then(|tag| tag.to_str().ok());
                    return tag
                        .map(str::to_string)
                        .with_context(|| format!("PUT S3 {key}: part {number} has no tag"));
                }
                Ok(Answer::Missing) => {
                    return Err(anyhow!("PUT S3 {key}: the transfer was stopped"));
                }
                Err(e) if tries >= TRIES => return Err(e),
                Err(_) => std::thread::sleep(Duration::from_secs(tries.into())),
            }
        }
    }

    fn abort(&self, key: &str, upload: &str) -> Result<()> {
        let query = [("uploadId", upload)];
        self.send(Method::DELETE, key, &query, Bytes::new(), None)
            .map(|_| ())
    }

    /// Sends a request, and reads its answer as a text.
    fn ask(
        &self,
        method: Method,
        key: &str,
        query: &[(&str, &str)],
        payload: Bytes,
    ) -> Result<String> {
        match self.send(method.clone(), key, query, payload, None)? {
            Answer::Found(response) => {
                let mut text = String::new();
                body(response)
                    .take(MAX_ANSWER + 1)
                    .read_to_string(&mut text)
                    .with_context(|| format!("{method} S3 {key}"))?;
                ensure!(
                    text.len() as u64 <= MAX_ANSWER,
                    "{method} S3 {key}: the answer is too long"
                );
                Ok(text)
            }
            Answer::Missing => Err(anyhow!("{method} S3 {key}: not found")),
        }
    }
}

/// The next part of a content, empty at its end.
fn read_part(content: &mut dyn Read) -> Result<Bytes> {
    let mut part = Vec::with_capacity(PART);
    content.take(PART as u64).read_to_end(&mut part)?;
    Ok(part.into())
}

/// The text of the first element with this name.
fn value_of(xml: &str, name: &str) -> Option<String> {
    let document = crate::xml::parse(xml).ok()?;
    text_of(document.root(), name)
}

fn text_of(node: roxmltree::Node, name: &str) -> Option<String> {
    let mut nodes = node.descendants();
    let found = nodes.find(|node| node.is_element() && node.tag_name().name() == name)?;
    found.text().map(str::to_string)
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
    fn put(&self, key: &str, content: &mut dyn Read) -> Result<()> {
        let first = read_part(content)?;
        match first.len() < PART {
            true => self.put_whole(key, first),
            false => self.put_parts(key, first, content),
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
        self.send(Method::DELETE, key, &[], Bytes::new(), None)
            .map(|_| ())
    }

    fn clean(&self, before: SystemTime, _: &dyn Fn(&str) -> bool) -> Result<usize> {
        let before = before.duration_since(SystemTime::UNIX_EPOCH)?.as_secs() as i64;
        let before = format_iso(before);
        let mut removed = 0;
        let mut after = (String::new(), String::new());
        loop {
            let query = [
                ("key-marker", &*after.0),
                ("upload-id-marker", &*after.1),
                ("uploads", ""),
            ];
            let from = if after.0.is_empty() { 2 } else { 0 };
            let list = self.ask(Method::GET, "", &query[from..], Bytes::new())?;
            let list = crate::xml::parse(&list).context("unfinished transfers")?;
            let uploads = list
                .descendants()
                .filter(|node| node.tag_name().name() == "Upload");
            for upload in uploads {
                let get = |name| text_of(upload, name).unwrap_or_default();
                let (key, since) = (get("Key"), get("Initiated"));
                // As `2026-12-27T10:00:00.000Z`: in the order of time.
                let is_old = since.get(..19).is_some_and(|since| since < &*before);
                if is_old && storage::is_name(&key) {
                    self.abort(&key, &get("UploadId"))?;
                    removed += 1;
                }
            }
            let get = |name| text_of(list.root(), name).unwrap_or_default();
            let next = (get("NextKeyMarker"), get("NextUploadIdMarker"));
            if get("IsTruncated") != "true" || next.0.is_empty() || next == after {
                return Ok(removed);
            }
            after = next;
        }
    }
}

/// URI encoding (RFC 3986). `preserve_slash` keeps `/`, for paths.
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
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC takes keys of any length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

/// Derives the SigV4 signing key, then signs the string.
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
    // Signed headers, sorted by lowercase name.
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

/// Current SigV4 timestamp: (`YYYYMMDDTHHMMSSZ`, `YYYYMMDD`).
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

/// `YYYY-MM-DDTHH:MM:SS`
fn format_iso(secs: i64) -> String {
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let s = secs.rem_euclid(86_400);
    let (h, mi, s) = (s / 3600, s % 3600 / 60, s % 60);
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}")
}

/// Days since the epoch → civil date (algorithm of Howard Hinnant).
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
        fn put(&self, key: &str, content: &mut dyn Read) -> Result<()> {
            self.0.put(key, content)
        }

        fn clean(&self, before: SystemTime, is_named: &dyn Fn(&str) -> bool) -> Result<usize> {
            self.0.clean(before, is_named)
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
        // 1440938160 = 2015-08-30T12:36:00Z (vector of the AWS test suite).
        assert_eq!(
            format_amz(1_440_938_160),
            ("20150830T123600Z".to_string(), "20150830".to_string())
        );
        assert_eq!(format_iso(1_440_938_160), "2015-08-30T12:36:00");
    }

    #[test]
    fn sigv4_matches_aws_get_vanilla_vector() {
        // Official "get-vanilla" vector of the AWS SigV4 test suite.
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

    #[test]
    fn a_content_can_take_long_to_leave() {
        use std::io::{BufRead, BufReader, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                std::thread::spawn(move || {
                    let lines = BufReader::new(stream.try_clone().unwrap()).lines();
                    lines.map_while(Result::ok).find(String::is_empty);
                    std::thread::sleep(Duration::from_secs(2));
                    let answer =
                        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    stream.write_all(answer).ok();
                });
            }
        });
        let config = S3Config {
            bucket: "books".to_string(),
            region: "us-east-1".to_string(),
            endpoint,
            access_key: "id".to_string(),
            secret_key: "secret".to_string(),
            path_style: true,
        };
        let store = S3Store::with_wait(config, Duration::from_secs(1)).unwrap();
        store.put("name", &mut &b"content"[..]).unwrap();
        assert!(store.get("name").is_err());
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
        S3Store::new(config.clone())
            .unwrap()
            .put("", &mut &b""[..])
            .unwrap();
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
        store.put("0123abcd", &mut &content[..]).unwrap();
        let (object, size) = store.get("0123abcd").unwrap();
        assert_eq!(size, Some(100_000));
        assert_eq!(all(object), content);
        let (part, total) = store.get_range("0123abcd", 500..700).unwrap();
        assert_eq!((all(part), total), (content[500..700].to_vec(), 100_000));

        store.delete("0123abcd").unwrap();
        assert!(store.get("0123abcd").is_err());
        store.delete("0123abcd").unwrap();

        // Nothing says that a file is gone when its bucket is not there.
        let nowhere = S3Store::new(S3Config {
            bucket: format!("test-{}", uuid::Uuid::new_v4()),
            ..config.clone()
        })
        .unwrap();
        let refused = format!("{:#}", nowhere.delete("0123abcd").unwrap_err());
        assert!(refused.contains("NoSuchBucket"), "{refused}");

        // The server checks who asks.
        let secret_key = "wrong".to_string();
        let stranger = S3Store::new(S3Config {
            secret_key,
            ..config
        })
        .unwrap();
        assert!(stranger.put("0123abcd", &mut &b"x"[..]).is_err());
    }

    /// Names of the transfers that are not finished.
    fn unfinished(store: &S3Store) -> String {
        store
            .ask(Method::GET, "", &[("uploads", "")], Bytes::new())
            .unwrap()
    }

    /// Fails once these bytes were read.
    struct Cut<'a>(&'a [u8]);

    impl Read for Cut<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.0.is_empty() {
                true => Err(std::io::Error::other("the source is gone")),
                false => self.0.read(buf),
            }
        }
    }

    #[test]
    fn large_objects_are_sent_in_parts() {
        let Some(config) = test_server() else { return };
        let store = S3Store::new(config).unwrap();
        let name = crate::storage::EncryptedStore::new_name();
        let content: Vec<u8> = (0..2 * PART as u32 + 1000)
            .map(|i| (i / 251) as u8)
            .collect();
        for size in [PART - 1, PART, PART + 1, 2 * PART, content.len()] {
            store.put(&name, &mut &content[..size]).unwrap();
            let (object, len) = store.get(&name).unwrap();
            assert_eq!(len, Some(size as u64));
            assert!(all(object) == content[..size], "{size}");
        }
        // Across two parts.
        let near = PART as u64 - 5..PART as u64 + 5;
        let (part, _) = store.get_range(&name, near).unwrap();
        assert_eq!(all(part), content[PART - 5..PART + 5]);

        // What is there does not change if the source fails, and nothing is left.
        assert!(store.put(&name, &mut Cut(&content[..PART + 9])).is_err());
        assert_eq!(store.get(&name).unwrap().1, Some(content.len() as u64));
        assert!(!unfinished(&store).contains(&name));
    }

    #[test]
    fn transfers_that_a_stop_left_are_removed() {
        let Some(config) = test_server() else { return };
        let store = S3Store::new(config).unwrap();
        let names = [
            crate::storage::EncryptedStore::new_name(),
            crate::storage::EncryptedStore::new_name(),
            "of-someone-else".to_string(),
        ];
        for name in &names {
            let started = store.ask(Method::POST, name, &[("uploads", "")], Bytes::new());
            let upload = value_of(&started.unwrap(), "UploadId").unwrap();
            store.send_part(name, &upload, 1, &"x".into()).unwrap();
        }
        let hour = Duration::from_secs(3600);
        assert_eq!(
            store.clean(SystemTime::now() - hour, &|_| false).unwrap(),
            0
        );
        assert!(names.iter().all(|name| unfinished(&store).contains(name)));
        assert_eq!(
            store.clean(SystemTime::now() + hour, &|_| false).unwrap(),
            2
        );
        let left = names.map(|name| unfinished(&store).contains(&name));
        assert_eq!(left, [false, false, true]);
    }

    /// Bytes that are not the same twice, and take no memory.
    struct Endless(u64);

    impl Read for Endless {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            for part in buf.chunks_mut(8) {
                self.0 = self
                    .0
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                part.copy_from_slice(&self.0.to_le_bytes()[..part.len()]);
            }
            Ok(buf.len())
        }
    }

    /// More than a service takes in one request. Uses the settings `RAYONNE_S3_*`, and
    /// removes the object. The memory of the process is measured on Linux.
    #[test]
    #[ignore = "sends 5.5 GB to a real bucket, and reads them back"]
    fn an_object_of_more_than_5_gb_goes_and_comes_back() {
        let size = std::env::var("RAYONNE_TEST_SIZE").map_or(5_500_000_000, |s| s.parse().unwrap());
        let config = S3Config::from_env().unwrap().expect("RAYONNE_S3_BUCKET");
        let store = crate::storage::EncryptedStore::new(
            Box::new(S3Store::new(config).unwrap()),
            [7; 32],
            None,
        );
        let memory = || {
            let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
            let most = status.lines().find(|line| line.starts_with("VmHWM"));
            most.unwrap_or_default().to_string()
        };
        let name = crate::storage::EncryptedStore::new_name();
        let start = std::time::Instant::now();
        let stored = store.store_from(&name, Endless(1).take(size));
        eprintln!("sent {name}: {:?}, {}", start.elapsed(), memory());
        let read = store.digest(&name);
        eprintln!("read: {:?}, {}", start.elapsed(), memory());
        store.delete(&name).unwrap();
        assert_eq!(stored.unwrap(), read.unwrap());
        // The server also has the right to look for what was interrupted.
        assert_eq!(store.clean(SystemTime::UNIX_EPOCH, &|_| false).unwrap(), 0);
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
