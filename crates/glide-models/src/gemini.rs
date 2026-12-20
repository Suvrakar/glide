use crate::{
    b64, send_json, truncate, CoordSpace, ModelError, ModelProvider, ModelRequest, Part, Role,
};
use async_trait::async_trait;
use serde_json::{json, Value};

pub const GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com";

pub struct Gemini {
    http: reqwest::Client,
    base_url: String,
    api_key: String,
    model: String,
}

impl Gemini {
    pub fn new(base_url: impl Into<String>, api_key: String, model: impl Into<String>) -> Gemini {
        Gemini {
            http: crate::http_client(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key,
            model: model.into(),
        }
    }
}

pub fn build_body(req: &ModelRequest) -> Value {
    let contents: Vec<Value> = req
        .messages
        .iter()
        .map(|m| {
            let role = match m.role {
                Role::User => "user",
                Role::Assistant => "model",
            };
            let parts: Vec<Value> = m
                .parts
                .iter()
                .map(|p| match p {
                    Part::Text(t) => json!({"text": t}),
                    Part::Png(b) => {
                        json!({"inlineData": {"mimeType": "image/png", "data": b64(b)}})
                    }
                })
                .collect();
            json!({"role": role, "parts": parts})
        })
        .collect();
    json!({"systemInstruction": {"parts": [{"text": req.system}]}, "contents": contents})
}

pub fn parse_response(v: &Value) -> Result<String, ModelError> {
    if let Some(reason) = v["promptFeedback"]["blockReason"].as_str() {
        return Err(ModelError::Refused(reason.to_string()));
    }
    let parts = v["candidates"][0]["content"]["parts"]
        .as_array()
        .ok_or_else(|| {
            ModelError::BadResponse(format!(
                "no candidate parts: {}",
                truncate(&v.to_string(), 2000)
            ))
        })?;
    Ok(parts.iter().filter_map(|p| p["text"].as_str()).collect())
}

#[async_trait]
impl ModelProvider for Gemini {
    fn name(&self) -> &str {
        "gemini"
    }
    /// Gemini points accurately only in its native 0-1000 normalized space;
    /// asked for pixels it is off by ~15 px on a 960x540 shot.
    fn coord_space(&self) -> CoordSpace {
        CoordSpace::Normalized1000
    }
    async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError> {
        let rb = self
            .http
            .post(format!(
                "{}/v1beta/models/{}:generateContent",
                self.base_url, self.model
            ))
            .header("x-goog-api-key", &self.api_key)
            .json(&build_body(req));
        parse_response(&send_json(rb).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Message;
    use wiremock::matchers::{header, method, path};

    #[test]
    fn bad_response_message_is_truncated() {
        let v = json!({"junk": "x".repeat(100_000)});
        match parse_response(&v) {
            Err(ModelError::BadResponse(m)) => assert!(m.len() < 2100, "{}", m.len()),
            other => panic!("expected BadResponse, got {other:?}"),
        }
    }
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
    fn gemini_points_in_normalized_1000() {
        let g = Gemini::new("http://x", "k".into(), "g1");
        assert_eq!(g.coord_space(), CoordSpace::Normalized1000);
    }

    #[test]
    fn body_has_system_instruction_and_inline_image() {
        assert_eq!(
            build_body(&req()),
            json!({
                "systemInstruction": {"parts": [{"text": "sys"}]},
                "contents": [{"role": "user", "parts": [
                    {"text": "hi"},
                    {"inlineData": {"mimeType": "image/png", "data": "AQID"}}
                ]}]
            })
        );
    }

    #[test]
    fn joins_text_parts_of_first_candidate() {
        let v = json!({"candidates":[{"content":{"parts":[{"text":"a"},{"text":"b"}]}}]});
        assert_eq!(parse_response(&v).unwrap(), "ab");
        let blocked = json!({"promptFeedback":{"blockReason":"SAFETY"}});
        assert_eq!(
            parse_response(&blocked),
            Err(ModelError::Refused("SAFETY".into()))
        );
    }

    #[tokio::test]
    async fn posts_generate_content_with_key_header() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1beta/models/g1:generateContent"))
            .and(header("x-goog-api-key", "k"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"candidates":[{"content":{"parts":[{"text":"ok"}]}}]})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let g = Gemini::new(server.uri(), "k".into(), "g1");
        assert_eq!(g.complete(&req()).await.unwrap(), "ok");
    }
}
