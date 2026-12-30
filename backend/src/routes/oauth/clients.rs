//! Who asks to connect: an assistant is known by the address of a document that describes it
//! (OAuth Client ID Metadata Documents). Anyone can publish such a document. It proves the
//! domain that it comes from, and nothing else.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::{header, redirect, Url};
use serde::Deserialize;

/// Such documents have less than one kilobyte.
const MAX_BYTES: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_ADDRESS_CHARS: usize = 2000;
const MAX_NAME_CHARS: usize = 60;
/// Documents that are kept.
const MANY: usize = 200;

/// An assistant, as its document describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Client {
    pub id: String,
    /// Chosen by its author, who can take the name of another.
    pub name: String,
    /// That the document comes from.
    pub domain: String,
    redirects: Vec<String>,
}

/// Where an answer goes.
#[derive(Debug, PartialEq)]
pub enum Destination {
    /// A website.
    Site(String),
    /// An application on the computer of the person. Another one can take its place.
    ThisComputer,
}

#[derive(Deserialize)]
struct Document {
    client_id: String,
    client_name: String,
    redirect_uris: Vec<String>,
    token_endpoint_auth_method: Option<String>,
    /// Comes before the former when both are there.
    token_endpoint_auth_methods_supported: Option<Vec<String>>,
}

impl Client {
    fn read(id: &Url, document: &[u8]) -> Result<Self, String> {
        let document: Document = serde_json::from_slice(document).map_err(|e| e.to_string())?;
        if document.client_id != id.as_str() {
            return Err("its document is about another client".to_string());
        }
        // Its secret or its signature would not be checked.
        let is_public = match (
            &document.token_endpoint_auth_methods_supported,
            document.token_endpoint_auth_method.as_deref(),
        ) {
            (Some(methods), _) => methods.iter().any(|method| method == "none"),
            (None, method) => method.is_none_or(|method| method == "none"),
        };
        if !is_public {
            return Err("it only authenticates in ways that this server does not know".to_string());
        }
        let name = shown(&document.client_name);
        if name.is_empty() {
            return Err("it has no name".to_string());
        }
        Ok(Self {
            id: document.client_id,
            name,
            domain: id.host_str().unwrap_or_default().to_string(),
            redirects: document.redirect_uris,
        })
    }

    /// Where this address leads, if the assistant has it. The addresses must be the same,
    /// except for the port of an application on the computer of the person, which changes.
    pub fn destination(&self, address: &str) -> Option<Destination> {
        let asked = Url::parse(address).ok()?;
        if asked.fragment().is_some() || !asked.username().is_empty() || asked.password().is_some()
        {
            return None;
        }
        let is_here = asked.scheme() == "http"
            && matches!(asked.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if !is_here && asked.scheme() != "https" {
            return None;
        }
        let same = |known: &String| {
            if !is_here {
                return known == address;
            }
            Url::parse(known).is_ok_and(|mut known| {
                known.set_port(asked.port()).is_ok() && known.as_str() == asked.as_str()
            })
        };
        self.redirects.iter().any(same).then(|| match is_here {
            true => Destination::ThisComputer,
            false => Destination::Site(asked.host_str().unwrap_or_default().to_string()),
        })
    }
}

/// A name on one line, without the characters that hide or turn others round.
fn shown(name: &str) -> String {
    let is_hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
    };
    let name = name.replace(is_hidden, " ");
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let name: String = name.chars().take(MAX_NAME_CHARS).collect();
    name.trim_end().to_string()
}

/// The address of a document, if it is one that can be asked for.
fn address(id: &str) -> Option<Url> {
    let url = Url::parse(id).ok()?;
    let is_plain = url.scheme() == "https"
        && url.host_str().is_some_and(is_name)
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.path() != "/"
        // No other way to write it: the address is the identity of the assistant.
        && url.as_str() == id;
    (is_plain && id.len() <= MAX_ADDRESS_CHARS).then_some(url)
}

/// Not the address of a machine. Reading a URL gives these their usual form.
fn is_name(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']);
    host.parse::<IpAddr>().is_err()
}

/// Whether an address is on the Internet. Otherwise, someone could make the server ask the
/// machines around it.
fn is_public(ip: IpAddr) -> bool {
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
struct Public;

impl Resolve for Public {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let public: Vec<SocketAddr> = found.filter(|found| is_public(found.ip())).collect();
            if public.is_empty() {
                return Err("this name has no address on the Internet".into());
            }
            Ok(Box::new(public.into_iter()) as Addrs)
        })
    }
}

/// Gets the documents of assistants, and keeps them for a while.
pub struct Clients {
    http: reqwest::Client,
    kept: Mutex<HashMap<String, (Client, Instant)>>,
    /// Documents that are not asked for, for tests.
    known: HashMap<String, String>,
}

impl Clients {
    pub fn new(known: HashMap<String, String>) -> Self {
        let http = reqwest::Client::builder()
            .dns_resolver(Arc::new(Public))
            // A proxy would look for the name by itself.
            .no_proxy()
            .https_only(true)
            // Could lead anywhere. The document must be where the assistant says.
            .redirect(redirect::Policy::none())
            .timeout(TIMEOUT)
            .user_agent("Rayonne")
            .build()
            .expect("an HTTP client");
        Self {
            http,
            kept: Mutex::default(),
            known,
        }
    }

    /// The assistant that has this identifier, or why there is none.
    pub async fn find(&self, id: &str) -> Result<Client, String> {
        let url = address(id).ok_or("its identifier is not the address of a document")?;
        if let Some(document) = self.known.get(id) {
            return Client::read(&url, document.as_bytes());
        }
        if let Some((client, end)) = self.kept.lock().unwrap().get(id) {
            if *end > Instant::now() {
                return Ok(client.clone());
            }
        }
        let (document, during) = self.fetch(url.clone()).await?;
        let client = Client::read(&url, &document)?;
        let mut kept = self.kept.lock().unwrap();
        let now = Instant::now();
        if kept.len() >= MANY {
            kept.retain(|_, (_, end)| *end > now);
        }
        if kept.len() >= MANY {
            // One person can ask for many: the others keep having theirs remembered.
            let first = kept.iter().min_by_key(|(_, (_, end))| *end);
            let first = first.map(|(id, _)| id.clone());
            first.map(|id| kept.remove(&id));
        }
        kept.insert(id.to_string(), (client.clone(), now + during));
        Ok(client)
    }

    async fn fetch(&self, url: Url) -> Result<(Vec<u8>, Duration), String> {
        let failed = |e: reqwest::Error| {
            tracing::info!(error = %format!("{:#}", anyhow::Error::from(e)), "document of an assistant");
            "its document cannot be read".to_string()
        };
        let request = self
            .http
            .get(url)
            .header(header::ACCEPT, "application/json");
        let mut answer = request.send().await.map_err(failed)?;
        if answer.status() != reqwest::StatusCode::OK {
            return Err(format!("its document answers {}", answer.status().as_u16()));
        }
        let during = answer.headers().get(header::CACHE_CONTROL);
        let during = freshness(during.and_then(|value| value.to_str().ok()));
        let mut document = Vec::new();
        while let Some(part) = answer.chunk().await.map_err(failed)? {
            if document.len() + part.len() > MAX_BYTES {
                return Err("its document is too large".to_string());
            }
            document.extend_from_slice(&part);
        }
        Ok((document, during))
    }
}

/// How long a document is kept. At least while someone reads the page that asks them, and at
/// most a day.
fn freshness(cache_control: Option<&str>) -> Duration {
    let mut parts = cache_control.unwrap_or_default().split(',').map(str::trim);
    let seconds = parts.find_map(|part| part.strip_prefix("max-age=")?.parse().ok());
    Duration::from_secs(seconds.unwrap_or(300_u64).clamp(60, 24 * 3600))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ID: &str = "https://assistant.example/oauth/client.json";

    fn read(document: serde_json::Value) -> Result<Client, String> {
        Client::read(&address(ID).unwrap(), document.to_string().as_bytes())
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
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "93.184.216.34",
            "100.128.0.1",
            "172.32.0.1",
            "2606:4700::1",
            "2001:4860::8",
            "64:ff9b::5db8:d822",
        ] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test]
    async fn a_document_is_never_asked_to_a_private_address() {
        let clients = Clients::new(HashMap::new());
        for id in [
            "http://assistant.example/client.json",
            "https://127.0.0.1/client.json",
            "https://2130706433/client.json",
            "https://[::1]/client.json",
            "https://assistant.example",
            "https://assistant.example/",
            "https://assistant.example:8443/client.json",
            "https://user@assistant.example/client.json",
            "https://assistant.example/client.json#part",
            "https://assistant.example/a/../client.json",
            "https://ASSISTANT.example/client.json",
            "file:///etc/passwd",
            "claude",
        ] {
            assert!(address(id).is_none(), "{id}");
            assert!(clients.find(id).await.is_err(), "{id}");
        }
        // Has the right form, but its name leads here.
        assert!(address("https://localhost/client.json").is_some());
        let refused = clients.http.get("https://localhost/client.json").send();
        let refused = anyhow::Error::from(refused.await.unwrap_err());
        assert!(
            format!("{refused:#}").contains("no address on the Internet"),
            "{refused:#}"
        );
    }

    #[test]
    fn a_document_describes_its_own_client() {
        let mut document = json!({
            "client_id": ID,
            "client_name": "  My\u{202e} assistant\n",
            "redirect_uris": ["https://assistant.example/back"],
        });
        let client = read(document.clone()).unwrap();
        assert_eq!(client.name, "My assistant");
        assert_eq!(client.domain, "assistant.example");

        // As that of ChatGPT.
        document["token_endpoint_auth_method"] = json!("private_key_jwt");
        assert!(read(document.clone()).is_err());
        document["token_endpoint_auth_methods_supported"] = json!(["none", "private_key_jwt"]);
        assert!(read(document.clone()).is_ok());

        document["client_name"] = json!("\u{200b}");
        assert!(read(document.clone()).is_err());
        document["client_name"] = json!("Other");
        document["client_id"] = json!("https://other.example/client.json");
        assert!(read(document).is_err());
        assert!(read(json!([])).is_err());
    }

    #[test]
    fn only_the_port_of_this_computer_can_differ() {
        let client = read(json!({
            "client_id": ID,
            "client_name": "Assistant",
            "redirect_uris": [
                "https://assistant.example/back?a=1", "http://localhost/callback",
                "http://127.0.0.1:3000/callback", "http://assistant.example/plain",
                "assistant://back", "https://assistant.example/#part",
            ],
        }));
        let client = client.unwrap();
        let site = Destination::Site("assistant.example".to_string());
        let to = |address: &str| client.destination(address);
        assert_eq!(to("https://assistant.example/back?a=1"), Some(site));
        for here in [
            "http://localhost/callback",
            "http://localhost:51234/callback",
            "http://127.0.0.1:51234/callback",
        ] {
            assert_eq!(to(here), Some(Destination::ThisComputer), "{here}");
        }
        for wrong in [
            "https://assistant.example/back",
            "https://assistant.example/back?a=1&b=2",
            "https://assistant.example:8443/back?a=1",
            "https://assistant.example./back?a=1",
            "https://other.example/back?a=1",
            "http://localhost/other",
            "https://localhost/callback",
            "http://localhost.other.example/callback",
            "http://localhost@other.example/callback",
            "http://[::1]/callback",
            "http://assistant.example/plain",
            "assistant://back",
            "https://assistant.example/#part",
            "",
        ] {
            assert_eq!(to(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_document_is_kept_as_long_as_it_says() {
        let seconds = |value| freshness(value).as_secs();
        assert_eq!(seconds(Some("public, max-age=600")), 600);
        assert_eq!(seconds(Some("max-age=0")), 60);
        assert_eq!(seconds(Some("max-age=99999999")), 24 * 3600);
        assert_eq!(seconds(None), 300);
    }
}
