//! Vision-model providers behind one trait.
pub mod anthropic;
pub mod gemini;
pub mod openai;

pub use self::anthropic::{Claude, DEFAULT_CLAUDE_MODEL};
pub use gemini::{Gemini, GEMINI_BASE_URL};
pub use openai::OpenAiCompat;

use async_trait::async_trait;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Text(String),
    /// PNG-encoded image bytes.
    Png(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub role: Role,
    pub parts: Vec<Part>,
}

impl Message {
    pub fn user(parts: Vec<Part>) -> Message {
        Message {
            role: Role::User,
            parts,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRequest {
    pub system: String,
    pub messages: Vec<Message>,
}

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum ModelError {
    #[error("network error: {0}")]
    Http(String),
    #[error("API error {status}: {body}")]
    Api { status: u16, body: String },
    #[error("unexpected response: {0}")]
    BadResponse(String),
    #[error("model refused: {0}")]
    Refused(String),
    #[error("configuration error: {0}")]
    Config(String),
}

/// How a model expresses points on a screenshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CoordSpace {
    /// Integer pixels of the attached screenshot.
    #[default]
    Pixels,
    /// Integers 0-1000 normalized to the screenshot ((0,0) top-left,
    /// (1000,1000) bottom-right), Gemini's native convention.
    Normalized1000,
}

/// A model that turns a request (text + screenshots) into reply text.
#[async_trait]
pub trait ModelProvider: Send + Sync {
    fn name(&self) -> &str;
    /// The coordinate convention this model points in most accurately.
    fn coord_space(&self) -> CoordSpace {
        CoordSpace::Pixels
    }
    async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError>;
}

/// Shared HTTP helper: maps reqwest errors and non-2xx statuses to `ModelError`.
pub(crate) async fn send_json(
    rb: reqwest::RequestBuilder,
) -> Result<serde_json::Value, ModelError> {
    let resp = rb
        .send()
        .await
        .map_err(|e| ModelError::Http(e.to_string()))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| ModelError::Http(e.to_string()))?;
    if !status.is_success() {
        return Err(ModelError::Api {
            status: status.as_u16(),
            body: truncate(&text, 2000),
        });
    }
    serde_json::from_str(&text)
        .map_err(|e| ModelError::BadResponse(format!("{e}: {}", truncate(&text, 2000))))
}

/// Cut `s` to at most `max` bytes at a char boundary, appending a marker if cut.
pub(crate) fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…(truncated)", &s[..end])
}

/// Shared HTTP client with a request timeout. 300 s leaves room for a local
/// model (e.g. Ollama on CPU) loading on its first request.
pub(crate) fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .expect("reqwest client with timeout")
}

/// True for an http/https URL whose host is `localhost`, an IPv4 address in
/// 127.0.0.0/8, or IPv6 `::1`. Parsed with `reqwest::Url`, so userinfo
/// (`http://localhost@evil.com`) and look-alike hosts are not fooled.
pub fn is_loopback_url(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url.trim()) else {
        return false;
    };
    if !matches!(u.scheme(), "http" | "https") {
        return false;
    }
    // `Url` lowercases the host and normalizes IPv4; IPv6 keeps its brackets.
    match u.host_str() {
        Some(h) if h.eq_ignore_ascii_case("localhost") => true,
        Some(h) if h.starts_with('[') => h
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::Ipv6Addr>()
            .is_ok_and(|ip| ip.is_loopback()),
        Some(h) => h
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback()),
        None => false,
    }
}

/// Client for a local endpoint only: no proxies (HTTP(S)_PROXY/ALL_PROXY are
/// ignored), no redirects, `localhost` pinned to 127.0.0.1 and ::1 (no DNS lookup),
/// 300 s timeout. Refuses a non-loopback `base_url`.
pub(crate) fn local_http_client(base_url: &str) -> Result<reqwest::Client, ModelError> {
    if !is_loopback_url(base_url) {
        return Err(ModelError::Config(format!(
            "{base_url} is not a local address (localhost, 127.0.0.1, ::1)"
        )));
    }
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(
            "localhost",
            &[
                std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
                std::net::SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 0)),
            ],
        )
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| ModelError::Config(e.to_string()))
}

pub(crate) fn b64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::{is_loopback_url, truncate};

    #[test]
    fn loopback_detection() {
        for u in [
            "http://localhost:11434/v1",
            "http://LOCALHOST:1/",
            "http://127.0.0.1/",
            "http://127.8.9.10:5/",
            "http://[::1]:11434/v1",
            "https://localhost/",
        ] {
            assert!(is_loopback_url(u), "{u} should be loopback");
        }
        for u in [
            "http://localhost.evil.com/",
            "http://localhost@evil.com/",
            "http://evil.com/?localhost",
            "http://0.0.0.0:11434/",
            "http://192.168.1.5:11434/",
            "http://[::ffff:8.8.8.8]/",
            "http://127.0.0.1.evil.com/",
            "ftp://localhost/",
            "file:///x",
            "",
        ] {
            assert!(!is_loopback_url(u), "{u} must not be loopback");
        }
    }

    #[test]
    fn truncate_is_bounded_and_char_safe() {
        let s = "é".repeat(5000);
        let t = truncate(&s, 2001);
        assert!(t.len() <= 2001 + "…(truncated)".len());
        assert!(t.ends_with("…(truncated)"));
        assert_eq!(truncate("short", 2000), "short");
    }
}
