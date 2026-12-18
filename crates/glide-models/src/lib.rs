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

/// A model that turns a request (text + screenshots) into reply text.
#[async_trait]
pub trait ModelProvider: Send + Sync {
    fn name(&self) -> &str;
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

pub(crate) fn b64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::truncate;

    #[test]
    fn truncate_is_bounded_and_char_safe() {
        let s = "é".repeat(5000);
        let t = truncate(&s, 2001);
        assert!(t.len() <= 2001 + "…(truncated)".len());
        assert!(t.ends_with("…(truncated)"));
        assert_eq!(truncate("short", 2000), "short");
    }
}
