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

use std::io::Read;
use std::ops::Range;

use anyhow::{anyhow, Context, Result};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use crate::storage::{Object, ObjectStore};

type HmacSha256 = Hmac<Sha256>;

const ALGORITHM: &str = "AWS4-HMAC-SHA256";
const SERVICE: &str = "s3";

/// Configuration du dorsal S3, lue depuis l'environnement.
#[derive(Clone, Debug)]
pub struct S3Config {
    pub bucket: String,
    pub region: String,
    pub endpoint: String,
    pub access_key: String,
    pub secret_key: String,
    pub path_style: bool,
}

impl S3Config {
    /// Lit la configuration S3 depuis l'environnement. Renvoie `None` si
    /// `RAYONNE_S3_BUCKET` n'est pas défini (le stockage local reste alors
    /// le dorsal par défaut).
    pub fn from_env() -> Option<Self> {
        let bucket = std::env::var("RAYONNE_S3_BUCKET")
            .ok()
            .filter(|v| !v.trim().is_empty())?;
        let region = std::env::var("RAYONNE_S3_REGION").unwrap_or_else(|_| "us-east-1".to_string());
        let endpoint = std::env::var("RAYONNE_S3_ENDPOINT")
            .unwrap_or_else(|_| "https://s3.amazonaws.com".to_string());
        let access_key = std::env::var("RAYONNE_S3_ACCESS_KEY_ID").unwrap_or_default();
        let secret_key = std::env::var("RAYONNE_S3_SECRET_ACCESS_KEY").unwrap_or_default();
        let path_style = std::env::var("RAYONNE_S3_PATH_STYLE")
            .map(|v| v != "false")
            .unwrap_or(true);
        Some(Self {
            bucket,
            region,
            endpoint,
            access_key,
            secret_key,
            path_style,
        })
    }
}

/// Dorsal S3-compatible.
pub struct S3Store {
    cfg: S3Config,
    client: reqwest::blocking::Client,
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
        let client = reqwest::blocking::Client::builder()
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

impl ObjectStore for S3Store {
    fn put(&self, key: &str, bytes: &[u8]) -> Result<()> {
        let headers = self.signed_headers("PUT", key, bytes)?;
        let resp = self
            .client
            .put(self.url(key))
            .headers(headers)
            .body(bytes.to_vec())
            .send()
            .with_context(|| format!("PUT S3 de l'objet {key}"))?;
        check(resp, key, "PUT")
    }

    fn get(&self, key: &str) -> Result<Object> {
        let headers = self.signed_headers("GET", key, b"")?;
        let resp = self
            .client
            .get(self.url(key))
            .headers(headers)
            .send()
            .with_context(|| format!("GET S3 de l'objet {key}"))?;
        let resp = ok_resp(resp, key, "GET")?;
        let len = resp.content_length();
        Ok((Box::new(resp), len))
    }

    fn get_range(&self, key: &str, range: Range<u64>) -> Result<(Box<dyn Read + Send>, u64)> {
        let headers = self.signed_headers("GET", key, b"")?;
        let bytes = format!("bytes={}-{}", range.start, range.end - 1);
        let resp = self
            .client
            .get(self.url(key))
            .headers(headers)
            .header(reqwest::header::RANGE, bytes)
            .send()
            .with_context(|| format!("GET S3 de l'objet {key}"))?;
        let resp = ok_resp(resp, key, "GET")?;
        let total = resp
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|value| value.to_str().ok()?.rsplit('/').next()?.parse().ok())
            .with_context(|| format!("GET S3 {key}: the server does not support ranges"))?;
        Ok((Box::new(resp), total))
    }

    fn delete(&self, key: &str) -> Result<()> {
        let headers = self.signed_headers("DELETE", key, b"")?;
        let resp = self
            .client
            .delete(self.url(key))
            .headers(headers)
            .send()
            .with_context(|| format!("DELETE S3 de l'objet {key}"))?;
        // Un objet déjà absent (404) n'est pas une erreur (idempotence).
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(());
        }
        check(resp, key, "DELETE")
    }
}

fn ok_resp(
    resp: reqwest::blocking::Response,
    key: &str,
    op: &str,
) -> Result<reqwest::blocking::Response> {
    if resp.status().is_success() {
        Ok(resp)
    } else {
        let code = resp.status();
        let body = resp.text().unwrap_or_default();
        Err(anyhow!("{op} S3 {key} : {code} {body}"))
    }
}

fn check(resp: reqwest::blocking::Response, key: &str, op: &str) -> Result<()> {
    ok_resp(resp, key, op).map(|_| ())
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
    use super::*;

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

    #[test]
    fn uri_encode_rules() {
        assert_eq!(uri_encode("abc-_.~", true), "abc-_.~");
        assert_eq!(uri_encode("a/b", true), "a/b");
        assert_eq!(uri_encode("a/b", false), "a%2Fb");
        assert_eq!(uri_encode("a b", true), "a%20b");
    }
}
