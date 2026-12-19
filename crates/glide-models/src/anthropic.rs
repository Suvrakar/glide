use crate::{ModelError, ModelProvider, ModelRequest, Part, Role};
use async_trait::async_trait;

pub const DEFAULT_CLAUDE_MODEL: &str = "claude-opus-5-5";

/// Claude via the official `anthropic` SDK (beta Messages endpoint, for server-side refusal fallbacks).
pub struct Claude {
    client: ::anthropic::Client,
    model: String,
}

impl Claude {
    pub fn new(client: ::anthropic::Client, model: impl Into<String>) -> Claude {
        Claude {
            client,
            model: model.into(),
        }
    }

    /// Uses ANTHROPIC_API_KEY, or the `ant auth login` profile.
    pub fn from_env(model: impl Into<String>) -> Result<Claude, ModelError> {
        let client =
            ::anthropic::Client::from_env().map_err(|e| ModelError::Config(e.to_string()))?;
        Ok(Claude::new(client, model))
    }
}

#[async_trait]
impl ModelProvider for Claude {
    fn name(&self) -> &str {
        "claude"
    }
    async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError> {
        use ::anthropic::types::beta::messages::{
            BetaBase64ImageSource, BetaBase64ImageSourceMediaType, BetaContentBlock,
            BetaContentBlockParam, BetaEffortLevel, BetaFallbacksParam, BetaImageBlockParam,
            BetaMessageParam, BetaOutputConfig, BetaStopReason, BetaTextBlockParam,
            BetaThinkingConfigAdaptive, MessageCreateParams,
        };
        let messages: Vec<BetaMessageParam> = req
            .messages
            .iter()
            .map(|m| {
                let blocks: Vec<BetaContentBlockParam> = m
                    .parts
                    .iter()
                    .map(|p| match p {
                        Part::Text(t) => BetaTextBlockParam::new(t.clone()).into(),
                        Part::Png(b) => BetaImageBlockParam::new(
                            BetaBase64ImageSource::builder()
                                .data(crate::b64(b))
                                .media_type(BetaBase64ImageSourceMediaType::Png)
                                .build(),
                        )
                        .into(),
                    })
                    .collect();
                match m.role {
                    Role::User => BetaMessageParam::user(blocks),
                    Role::Assistant => BetaMessageParam::assistant(blocks),
                }
            })
            .collect();
        let params = MessageCreateParams::new(self.model.clone(), messages, 16000)
            .system(req.system.clone())
            .thinking(BetaThinkingConfigAdaptive::new())
            .output_config(BetaOutputConfig::new().effort(BetaEffortLevel::Medium))
            .add_beta("server-side-fallback-2026-07-01")
            .fallbacks(BetaFallbacksParam::Default);
        let msg = self
            .client
            .beta()
            .messages()
            .create(params)
            .await
            .map_err(|e| match &e {
                ::anthropic::CallError::Api(a) => ModelError::Api {
                    status: a.status().as_u16(),
                    body: crate::truncate(&e.to_string(), 2000),
                },
                _ => ModelError::Http(e.to_string()),
            })?;
        if matches!(msg.stop_reason, Some(BetaStopReason::Refusal)) {
            return Err(ModelError::Refused(format!("{:?}", msg.stop_details)));
        }
        // Blocks before a `fallback` block came from the model that refused: keep only what follows.
        let start = msg
            .content
            .iter()
            .rposition(|b| matches!(b, BetaContentBlock::Fallback(_)))
            .map_or(0, |i| i + 1);
        let text: String = msg.content[start..]
            .iter()
            .filter_map(|b| match b {
                BetaContentBlock::Text(t) => Some(t.text.as_str()),
                _ => None,
            })
            .collect();
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Message;
    use serde_json::json;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn reply(content: serde_json::Value) -> serde_json::Value {
        json!({
            "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-opus-5-5",
            "content": content, "stop_reason": "end_turn", "stop_sequence": null,
            "usage": {"input_tokens": 1, "output_tokens": 1}
        })
    }

    async fn claude_at(server: &MockServer) -> Claude {
        let client = ::anthropic::Client::builder()
            .api_key("k")
            .base_url(server.uri())
            .build()
            .unwrap();
        Claude::new(client, DEFAULT_CLAUDE_MODEL)
    }

    fn req() -> ModelRequest {
        ModelRequest {
            system: "sys".into(),
            messages: vec![Message::user(vec![
                Part::Text("hi".into()),
                Part::Png(vec![1, 2, 3]),
            ])],
        }
    }

    #[tokio::test]
    async fn sends_image_block_system_and_fallbacks() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .and(header("anthropic-beta", "server-side-fallback-2026-07-01"))
            .and(body_partial_json(json!({
                "model": "claude-opus-5-5",
                "max_tokens": 16000,
                "system": "sys",
                "thinking": {"type": "adaptive"},
                "output_config": {"effort": "medium"},
                "fallbacks": "default",
                "messages": [{"role": "user", "content": [
                    {"type": "text", "text": "hi"},
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AQID"}}
                ]}]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply(json!([{"type": "text", "text": "ok"}]))))
            .expect(1)
            .mount(&server)
            .await;
        assert_eq!(
            claude_at(&server).await.complete(&req()).await.unwrap(),
            "ok"
        );
    }

    #[tokio::test]
    async fn keeps_only_text_after_a_fallback_block() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply(json!([
                {"type": "text", "text": "partial-from-refusing-model"},
                {"type": "fallback", "from": {"model": "claude-opus-5-5"}, "to": {"model": "claude-opus-4-8"}, "trigger": {"type": "refusal", "category": null}},
                {"type": "text", "text": "final"}
            ]))))
            .mount(&server)
            .await;
        assert_eq!(
            claude_at(&server).await.complete(&req()).await.unwrap(),
            "final"
        );
    }

    #[tokio::test]
    async fn refusal_stop_reason_is_refused_error() {
        let server = MockServer::start().await;
        let mut body = reply(json!([]));
        body["stop_reason"] = json!("refusal");
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
        assert!(matches!(
            claude_at(&server).await.complete(&req()).await,
            Err(ModelError::Refused(_))
        ));
    }
}
