//! The only test in this binary: it sets proxy environment variables.
use glide_models::{Message, ModelProvider, ModelRequest, OpenAiCompat, Part};
use serde_json::json;
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn local_client_ignores_proxy_env() {
    let target = MockServer::start().await;
    Mock::given(any())
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"choices":[{"message":{"content":"ok"}}]})),
        )
        .mount(&target)
        .await;
    let proxy = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(200))
        .mount(&proxy)
        .await;

    // Edition 2021: set_var is safe; no other test shares this process.
    for v in ["NO_PROXY", "no_proxy"] {
        std::env::remove_var(v);
    }
    for v in ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"] {
        std::env::set_var(v, proxy.uri());
    }

    let req = ModelRequest {
        system: "s".into(),
        messages: vec![Message::user(vec![Part::Text("hi".into())])],
    };
    let base = format!("{}/v1", target.uri());

    let local = OpenAiCompat::local(&base, None, "m").unwrap();
    assert_eq!(local.complete(&req).await.unwrap(), "ok");
    assert_eq!(proxy.received_requests().await.unwrap().len(), 0);

    // The threat the local client closes: the ordinary client honours the proxy.
    let normal = OpenAiCompat::new(&base, None, "m");
    let _ = normal.complete(&req).await;
    assert!(!proxy.received_requests().await.unwrap().is_empty());
}
