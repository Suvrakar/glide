use crate::{b64, send_json, truncate, ModelError, ModelProvider, ModelRequest, Part, Role};
use async_trait::async_trait;
use serde_json::{json, Value};

/// OpenAI Chat Completions-compatible endpoint: OpenAI, DeepSeek, OpenRouter,
/// Ollama (`http://localhost:11434/v1`), vLLM, LM Studio.
pub struct OpenAiCompat {
    http: reqwest::Client,
    base_url: String,
    api_key: Option<String>,
    model: String,
}

impl OpenAiCompat {
    pub fn new(
        base_url: impl Into<String>,
        api_key: Option<String>,
        model: impl Into<String>,
    ) -> OpenAiCompat {
        OpenAiCompat {
            http: crate::http_client(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key,
            model: model.into(),
        }
    }
}

impl OpenAiCompat {
    /// Offline-safe client: rejects a non-loopback `base_url` (`ModelError::Config`),
    /// ignores HTTP(S)_PROXY/ALL_PROXY, never follows redirects, resolves
    /// `localhost` to 127.0.0.1 and ::1 without DNS, 300 s timeout.
    pub fn local(
        base_url: impl Into<String>,
        api_key: Option<String>,
        model: impl Into<String>,
    ) -> Result<OpenAiCompat, ModelError> {
        let base_url = base_url.into();
        Ok(OpenAiCompat {
            http: crate::local_http_client(&base_url)?,
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key,
            model: model.into(),
        })
    }
}

pub fn build_body(model: &str, req: &ModelRequest) -> Value {
    let mut messages = vec![json!({"role": "system", "content": req.system})];
    for m in &req.messages {
        let role = match m.role {
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        let content: Vec<Value> = m
            .parts
            .iter()
            .map(|p| match p {
                Part::Text(t) => json!({"type": "text", "text": t}),
                Part::Png(bytes) => json!({"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{}", b64(bytes))}}),
            })
            .collect();
        messages.push(json!({"role": role, "content": content}));
    }
    json!({"model": model, "messages": messages})
}

pub fn parse_response(v: &Value) -> Result<String, ModelError> {
    let msg = &v["choices"][0]["message"];
    if msg.is_null() {
        return Err(ModelError::BadResponse(format!(
            "no choices: {}",
            truncate(&v.to_string(), 2000)
        )));
    }
    if let Some(r) = msg["refusal"].as_str().filter(|r| !r.is_empty()) {
        return Err(ModelError::Refused(r.to_string()));
    }
    match &msg["content"] {
        Value::String(s) => Ok(s.clone()),
        Value::Array(parts) => Ok(parts
            .iter()
            .filter(|p| p["type"].as_str() == Some("text") || p["text"].is_string())
            .filter_map(|p| p["text"].as_str())
            .collect()),
        _ => Err(ModelError::BadResponse(format!(
            "no text content: {}",
            truncate(&v.to_string(), 2000)
        ))),
    }
}

#[async_trait]
impl ModelProvider for OpenAiCompat {
    fn name(&self) -> &str {
        "openai-compatible"
    }
    async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError> {
        let mut rb = self
            .http
            .post(format!("{}/chat/completions", self.base_url))
            .json(&build_body(&self.model, req));
        if let Some(k) = &self.api_key {
            rb = rb.bearer_auth(k);
        }
        parse_response(&send_json(rb).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Message;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn req() -> ModelRequest {
        ModelRequest {
            system: "sys".into(),
            messages: vec![Message::user(vec![
                Part::Text("hi".into()),
                Part::Png(vec![1, 2, 3]),
            ])],
        }
    }

    #[test]
    fn body_has_system_text_and_data_url_image() {
        assert_eq!(
            build_body("m", &req()),
            json!({
                "model": "m",
                "messages": [
                    {"role": "system", "content": "sys"},
                    {"role": "user", "content": [
                        {"type": "text", "text": "hi"},
                        {"type": "image_url", "image_url": {"url": "data:image/png;base64,AQID"}}
                    ]}
                ]
            })
        );
    }

    #[test]
    fn parses_first_choice_text() {
        let v = json!({"choices":[{"message":{"role":"assistant","content":"hello"}}]});
        assert_eq!(parse_response(&v).unwrap(), "hello");
        assert!(matches!(
            parse_response(&json!({"choices":[]})),
            Err(ModelError::BadResponse(_))
        ));
    }

    #[test]
    fn refusal_field_maps_to_refused() {
        let v = json!({"choices":[{"message":{"content":null,"refusal":"no"}}]});
        assert_eq!(parse_response(&v), Err(ModelError::Refused("no".into())));
    }

    #[test]
    fn parses_array_of_text_parts() {
        let v = json!({"choices":[{"message":{"content":[{"type":"text","text":"a"},{"type":"text","text":"b"}]}}]});
        assert_eq!(parse_response(&v).unwrap(), "ab");
    }

    #[test]
    fn empty_refusal_with_content_is_ok() {
        let v = json!({"choices":[{"message":{"content":"ok","refusal":""}}]});
        assert_eq!(parse_response(&v).unwrap(), "ok");
    }

    #[tokio::test]
    async fn posts_to_chat_completions_with_bearer_key() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(header("authorization", "Bearer k"))
            .and(body_partial_json(json!({"model": "m"})))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"choices":[{"message":{"content":"ok"}}]})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let p = OpenAiCompat::new(format!("{}/v1/", server.uri()), Some("k".into()), "m");
        assert_eq!(p.complete(&req()).await.unwrap(), "ok");
    }

    #[test]
    fn local_rejects_remote_base_url() {
        for u in [
            "http://192.168.1.5:11434/v1",
            "https://api.openai.com/v1",
            "http://localhost@evil.com/v1",
        ] {
            assert!(
                matches!(
                    OpenAiCompat::local(u, None, "m"),
                    Err(ModelError::Config(_))
                ),
                "{u}"
            );
        }
    }

    fn ok_reply() -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({"choices":[{"message":{"content":"ok"}}]}))
    }

    #[tokio::test]
    async fn local_reaches_localhost_via_pinned_resolve() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ok_reply())
            .expect(1)
            .mount(&server)
            .await;
        let port = server.address().port();
        let p = OpenAiCompat::local(format!("http://localhost:{port}/v1"), None, "m").unwrap();
        assert_eq!(p.complete(&req()).await.unwrap(), "ok");
    }

    /// One-shot HTTP server on [::1] answering a chat completion; None if
    /// this machine has no IPv6 loopback.
    fn ipv6_only_server() -> Option<u16> {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("[::1]:0").ok()?;
        let port = listener.local_addr().ok()?.port();
        std::thread::spawn(move || {
            let Ok((mut sock, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(sock.try_clone().unwrap());
            let mut len = 0usize;
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
                line.clear();
            }
            let mut body = vec![0; len];
            let _ = reader.read_exact(&mut body);
            let reply = r#"{"choices":[{"message":{"content":"ok6"}}]}"#;
            let _ = write!(
                sock,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
        });
        Some(port)
    }

    #[tokio::test]
    async fn local_localhost_also_reaches_ipv6_loopback() {
        let Some(port) = ipv6_only_server() else {
            eprintln!("no IPv6 loopback; skipping");
            return;
        };
        let p = OpenAiCompat::local(format!("http://localhost:{port}/v1"), None, "m").unwrap();
        assert_eq!(p.complete(&req()).await.unwrap(), "ok6");
    }

    #[tokio::test]
    async fn local_does_not_follow_redirects() {
        let b = MockServer::start().await;
        Mock::given(wiremock::matchers::any())
            .respond_with(ok_reply())
            .mount(&b)
            .await;
        let a = MockServer::start().await;
        Mock::given(wiremock::matchers::any())
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", format!("{}/v1/chat/completions", b.uri())),
            )
            .mount(&a)
            .await;
        let local = OpenAiCompat::local(format!("{}/v1", a.uri()), None, "m").unwrap();
        let r = local.complete(&req()).await;
        assert!(r.is_err(), "{r:?}");
        assert_eq!(b.received_requests().await.unwrap().len(), 0);
        // Sanity: the ordinary client follows the redirect to B.
        let normal = OpenAiCompat::new(format!("{}/v1", a.uri()), None, "m");
        let _ = normal.complete(&req()).await;
        assert!(!b.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn non_2xx_is_api_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(401).set_body_string("bad key"))
            .mount(&server)
            .await;
        let p = OpenAiCompat::new(server.uri(), None, "m");
        assert_eq!(
            p.complete(&req()).await,
            Err(ModelError::Api {
                status: 401,
                body: "bad key".into()
            })
        );
    }
}
