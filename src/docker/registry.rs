//! Minimal OCI / Docker Registry HTTP API v2 client.
//!
//! Only reads public metadata: the digest a tag currently points to and the
//! list of tags of a repository. Anonymous bearer tokens are requested the same
//! way the Docker CLI does; registries that require a login return an error so
//! the caller can fall back to the Docker CLI, which knows the user's
//! credentials.

use super::ImageRef;
use anyhow::{Context, Result, anyhow, bail, ensure};
use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::Read,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const MANIFEST_TYPES: &str = "application/vnd.oci.image.index.v1+json, \
application/vnd.docker.distribution.manifest.list.v2+json, \
application/vnd.oci.image.manifest.v1+json, \
application/vnd.docker.distribution.manifest.v2+json";

/// Upper bound for tags read from one repository (Docker Hub repositories such
/// as `node` have several thousand).
const MAX_TAGS: usize = 10_000;

pub struct Registry {
    agent: ureq::Agent,
    tokens: Mutex<HashMap<String, String>>,
}

impl Registry {
    pub fn new(timeout: Duration) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .timeout_connect(Some(timeout.min(Duration::from_secs(8))))
            .timeout_recv_response(Some(timeout.min(Duration::from_secs(12))))
            .http_status_as_error(false)
            .max_redirects(5)
            .user_agent(concat!("deguenv/", env!("CARGO_PKG_VERSION")))
            .tls_config(crate::process::tls())
            .build()
            .new_agent();
        Self {
            agent,
            tokens: Mutex::new(HashMap::new()),
        }
    }

    /// Digest of the manifest (or manifest list / OCI index) that `image`'s
    /// tag points to right now.
    pub fn digest(&self, image: &ImageRef) -> Result<String> {
        let url = format!(
            "{}/v2/{}/manifests/{}",
            image.api_base(),
            image.repository,
            image.reference()
        );
        let response = self.call(image, "HEAD", &url, MANIFEST_TYPES)?;
        if let Some(digest) = header(&response, "docker-content-digest")
            && valid_digest(&digest)
        {
            return Ok(digest);
        }
        // Some registries omit the header on HEAD: hash the manifest body.
        let mut response = self.call(image, "GET", &url, MANIFEST_TYPES)?;
        if let Some(digest) = header(&response, "docker-content-digest")
            && valid_digest(&digest)
        {
            return Ok(digest);
        }
        let mut body = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(8 * 1024 * 1024)
            .read_to_end(&mut body)?;
        Ok(format!("sha256:{:x}", Sha256::digest(&body)))
    }

    /// Every tag of the repository, following `Link: rel="next"` pagination.
    pub fn tags(&self, image: &ImageRef, cancel: &AtomicBool) -> Result<Vec<String>> {
        let base = image.api_base();
        let mut url = format!("{base}/v2/{}/tags/list?n=1000", image.repository);
        let mut tags = Vec::new();
        for _ in 0..(MAX_TAGS / 1000) {
            ensure!(!cancel.load(Ordering::Relaxed), "Đã hủy");
            let mut response = self.call(image, "GET", &url, "application/json")?;
            let next = header(&response, "link").and_then(|link| next_link(&link));
            let value: Value = response
                .body_mut()
                .with_config()
                .limit(16 * 1024 * 1024)
                .read_json()?;
            if let Some(items) = value.get("tags").and_then(Value::as_array) {
                tags.extend(items.iter().filter_map(Value::as_str).map(str::to_owned));
            }
            match next {
                Some(path) if tags.len() < MAX_TAGS => {
                    url = if path.starts_with("http://") || path.starts_with("https://") {
                        path
                    } else {
                        format!("{base}{path}")
                    };
                }
                _ => break,
            }
        }
        Ok(tags)
    }

    fn call(
        &self,
        image: &ImageRef,
        method: &str,
        url: &str,
        accept: &str,
    ) -> Result<ureq::http::Response<ureq::Body>> {
        let key = format!("{}/{}", image.registry, image.repository);
        for attempt in 0..2 {
            let token = self.tokens.lock().ok().and_then(|t| t.get(&key).cloned());
            let response = self.send(method, url, accept, token.as_deref())?;
            let status = response.status().as_u16();
            if status == 401 && attempt == 0 {
                let challenge = header(&response, "www-authenticate").unwrap_or_default();
                let token = self.token(&challenge, image)?;
                if let Ok(mut tokens) = self.tokens.lock() {
                    tokens.insert(key.clone(), token);
                }
                continue;
            }
            return match status {
                200..=299 => Ok(response),
                401 | 403 => Err(anyhow!(LoginRequired)),
                404 => bail!("Registry không có {}", image.display()),
                429 => bail!("Registry giới hạn số lần gọi (HTTP 429)"),
                code => bail!("Registry trả về HTTP {code}"),
            };
        }
        Err(anyhow!(LoginRequired))
    }

    fn send(
        &self,
        method: &str,
        url: &str,
        accept: &str,
        token: Option<&str>,
    ) -> Result<ureq::http::Response<ureq::Body>> {
        let auth = token.map(|token| format!("Bearer {token}"));
        let response = if method == "HEAD" {
            let mut request = self.agent.head(url).header("Accept", accept);
            if let Some(auth) = &auth {
                request = request.header("Authorization", auth);
            }
            request.call()
        } else {
            let mut request = self.agent.get(url).header("Accept", accept);
            if let Some(auth) = &auth {
                request = request.header("Authorization", auth);
            }
            request.call()
        };
        response.map_err(|error| anyhow!(error).context("Không kết nối được registry"))
    }

    fn token(&self, challenge: &str, image: &ImageRef) -> Result<String> {
        let params = parse_challenge(challenge);
        let realm = params
            .get("realm")
            .filter(|_| challenge.trim_start().to_lowercase().starts_with("bearer"))
            .ok_or_else(|| anyhow!(LoginRequired))?;
        ensure!(
            realm.starts_with("https://") || realm.starts_with("http://"),
            "Registry trả về địa chỉ xác thực không hợp lệ"
        );
        let scope = params
            .get("scope")
            .cloned()
            .unwrap_or_else(|| format!("repository:{}:pull", image.repository));
        let mut url = format!("{realm}?scope={}", encode(&scope));
        if let Some(service) = params.get("service") {
            url.push_str(&format!("&service={}", encode(service)));
        }
        let mut response = self
            .agent
            .get(&url)
            .header("Accept", "application/json")
            .call()
            .context("Không lấy được token ẩn danh từ registry")?;
        if !response.status().is_success() {
            return Err(anyhow!(LoginRequired));
        }
        let value: Value = response
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_json()?;
        value
            .get("token")
            .or_else(|| value.get("access_token"))
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| anyhow!(LoginRequired))
    }
}

/// Marker error: the registry wants credentials the anonymous client does not
/// have. Callers fall back to the Docker CLI, which uses `docker login`.
#[derive(Debug)]
pub struct LoginRequired;

impl std::fmt::Display for LoginRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Registry yêu cầu đăng nhập (docker login)")
    }
}

impl std::error::Error for LoginRequired {}

fn header(response: &ureq::http::Response<ureq::Body>, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.trim().to_owned())
}

pub fn valid_digest(text: &str) -> bool {
    static DIGEST: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^sha(256:[0-9a-f]{64}|512:[0-9a-f]{128})$").unwrap());
    DIGEST.is_match(text)
}

fn parse_challenge(header: &str) -> HashMap<String, String> {
    static PAIR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"([A-Za-z_]+)\s*=\s*"([^"]*)""#).unwrap());
    PAIR.captures_iter(header)
        .map(|caps| (caps[1].to_lowercase(), caps[2].to_owned()))
        .collect()
}

fn next_link(link: &str) -> Option<String> {
    link.split(',').find_map(|part| {
        let (target, params) = part.split_once(';')?;
        params.contains("rel=\"next\"").then(|| {
            target
                .trim()
                .trim_start_matches('<')
                .trim_end_matches('>')
                .to_owned()
        })
    })
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b':' | b'/' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    #[test]
    fn challenge_links_and_digests_parse() {
        let params = parse_challenge(
            r#"Bearer realm="https://auth.docker.io/token",service="registry.docker.io",scope="repository:library/nginx:pull""#,
        );
        assert_eq!(params["realm"], "https://auth.docker.io/token");
        assert_eq!(params["service"], "registry.docker.io");
        assert_eq!(params["scope"], "repository:library/nginx:pull");
        assert_eq!(
            next_link(r#"</v2/library/node/tags/list?last=9&n=1000>; rel="next""#).as_deref(),
            Some("/v2/library/node/tags/list?last=9&n=1000")
        );
        assert!(next_link(r#"</x>; rel="prev""#).is_none());
        assert!(valid_digest(&format!("sha256:{}", "a".repeat(64))));
        assert!(!valid_digest("sha256:short"));
        assert_eq!(encode("repository:a b&c"), "repository:a%20b%26c");
    }

    /// Serves a fake registry that demands a bearer token, like Docker Hub.
    fn fake_registry(requests: usize) -> (String, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let base = format!("127.0.0.1:{}", address.port());
        let realm = format!("http://{base}/token");
        let handle = thread::spawn(move || {
            let mut seen = Vec::new();
            for stream in listener.incoming().take(requests) {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request_line = String::new();
                reader.read_line(&mut request_line).unwrap();
                let mut authorized = false;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    if line
                        .to_lowercase()
                        .starts_with("authorization: bearer good")
                    {
                        authorized = true;
                    }
                }
                seen.push(request_line.trim().to_owned());
                let path = request_line.split_whitespace().nth(1).unwrap_or("");
                let (status, headers, body) = if path.starts_with("/token") {
                    ("200 OK", String::new(), r#"{"token":"good"}"#.to_owned())
                } else if !authorized {
                    (
                        "401 Unauthorized",
                        format!(
                            "WWW-Authenticate: Bearer realm=\"{realm}\",service=\"fake\",scope=\"repository:team/app:pull\"\r\n"
                        ),
                        String::new(),
                    )
                } else if path.contains("/manifests/") {
                    (
                        "200 OK",
                        format!("Docker-Content-Digest: sha256:{}\r\n", "b".repeat(64)),
                        String::new(),
                    )
                } else if path.contains("last=") {
                    (
                        "200 OK",
                        String::new(),
                        r#"{"tags":["1.3.0","2.0.0"]}"#.into(),
                    )
                } else {
                    (
                        "200 OK",
                        "Link: </v2/team/app/tags/list?n=1000&last=1.2.0>; rel=\"next\"\r\n".into(),
                        r#"{"tags":["1.1.0","1.2.0"]}"#.into(),
                    )
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
            seen
        });
        (base, handle)
    }

    #[test]
    fn anonymous_token_flow_digest_and_paginated_tags() {
        let (base, server) = fake_registry(5);
        let image = super::super::parse_reference(&format!("{base}/team/app:1.1.0")).unwrap();
        assert!(image.api_base().starts_with("http://127.0.0.1"));
        let registry = Registry::new(Duration::from_secs(5));
        assert_eq!(
            registry.digest(&image).unwrap(),
            format!("sha256:{}", "b".repeat(64))
        );
        let cancel = AtomicBool::new(false);
        let tags = registry.tags(&image, &cancel).unwrap();
        assert_eq!(tags, ["1.1.0", "1.2.0", "1.3.0", "2.0.0"]);
        cancel.store(true, Ordering::Relaxed);
        assert!(registry.tags(&image, &cancel).is_err());
        let seen = server.join().unwrap();
        // 401 → token → retried HEAD, then two tag pages reuse the cached token.
        assert!(seen[0].starts_with("HEAD /v2/team/app/manifests/1.1.0"));
        assert!(seen[1].starts_with("GET /token?scope=repository:team/app:pull&service=fake"));
        assert!(seen[2].starts_with("HEAD /v2/team/app/manifests/1.1.0"));
        assert_eq!(seen.len(), 5);
    }
}
