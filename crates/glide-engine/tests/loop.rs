use async_trait::async_trait;
use glide_a11y::{element, A11yProvider, ElementTree, FakeProvider};
use glide_capture::FakeCapturer;
use glide_core::{Action, MouseButton, Point, Rect, Target};
use glide_engine::{Agent, AgentOptions, EngineError, Outcome, StepRecord};
use glide_input::{InputDriver, InputError, RecordingDriver};
use glide_models::{ModelError, ModelProvider, ModelRequest, Part};
use glide_safety::{AuditLog, Policy, ScriptedConfirmer};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Returns canned replies in order and records every request.
struct Scripted {
    replies: Mutex<Vec<String>>,
    requests: Mutex<Vec<ModelRequest>>,
}

impl Scripted {
    fn new(replies: &[&str]) -> Self {
        Scripted {
            replies: Mutex::new(replies.iter().rev().map(|s| s.to_string()).collect()),
            requests: Mutex::new(vec![]),
        }
    }
}

#[async_trait]
impl ModelProvider for Scripted {
    fn name(&self) -> &str {
        "scripted"
    }
    async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError> {
        self.requests.lock().unwrap().push(req.clone());
        self.replies
            .lock()
            .unwrap()
            .pop()
            .ok_or(ModelError::BadResponse("script exhausted".into()))
    }
}

const CLICK: &str =
    r#"{"thought":"click it","action":{"type":"click","target":{"kind":"point","x":640,"y":360}}}"#;
const DONE: &str = r#"{"thought":"finished","action":{"type":"done","summary":"all good"}}"#;

struct Harness {
    capturer: FakeCapturer,
    input: RecordingDriver,
    policy: Policy,
    confirmer: ScriptedConfirmer,
    cancel: Arc<AtomicBool>,
    steps: Vec<StepRecord>,
    retry_backoff_ms: u64,
    keep_shots: bool,
    a11y: Option<FakeProvider>,
    wayland: bool,
}

impl Harness {
    fn new(confirm_answers: Vec<bool>) -> Self {
        Harness {
            capturer: FakeCapturer::solid(2560, 1440),
            input: RecordingDriver::new(),
            policy: Policy::default(),
            confirmer: ScriptedConfirmer::new(confirm_answers),
            cancel: Arc::new(AtomicBool::new(false)),
            steps: vec![],
            retry_backoff_ms: 0,
            keep_shots: false,
            a11y: None,
            wayland: false,
        }
    }

    async fn run(
        &mut self,
        model: &dyn ModelProvider,
        max_steps: u32,
    ) -> Result<Outcome, EngineError> {
        self.run_with(model, max_steps, None, None).await
    }

    async fn run_with(
        &mut self,
        model: &dyn ModelProvider,
        max_steps: u32,
        input: Option<&mut dyn InputDriver>,
        audit: Option<&mut AuditLog>,
    ) -> Result<Outcome, EngineError> {
        let steps = &mut self.steps;
        let mut on_step = |r: &StepRecord| steps.push(r.clone());
        let input: &mut dyn InputDriver = match input {
            Some(i) => i,
            None => &mut self.input,
        };
        let mut agent = Agent {
            capturer: &self.capturer,
            input,
            model,
            policy: &self.policy,
            confirmer: &mut self.confirmer,
            audit,
            cancel: self.cancel.clone(),
            options: AgentOptions {
                max_steps,
                retry_backoff_ms: self.retry_backoff_ms,
                keep_shots: self.keep_shots,
                wayland_session: self.wayland,
                ..AgentOptions::default()
            },
            on_step: &mut on_step,
            a11y: self.a11y.as_ref().map(|p| p as &dyn A11yProvider),
        };
        agent.run("open the menu").await
    }
}

#[tokio::test]
async fn clicks_with_mapped_coordinates_then_finishes() {
    let model = Scripted::new(&[CLICK, DONE]);
    let mut h = Harness::new(vec![]);
    assert_eq!(
        h.run(&model, 10).await.unwrap(),
        Outcome::Done("all good".into())
    );
    // 2560x1440 screen downscaled to 1280x720: (640,360) in the shot is (1280,720) on screen.
    assert_eq!(
        h.input.performed,
        vec![Action::Click {
            target: Target::Point(Point { x: 1280, y: 720 }),
            button: MouseButton::Left,
            count: 1
        }]
    );
    assert_eq!(h.steps.len(), 2);
    assert_eq!(h.steps[0].decision, "allowed");
    assert_eq!(h.steps[0].result, "ok");
}

#[tokio::test]
async fn request_has_prompt_task_history_and_screenshot() {
    let model = Scripted::new(&[CLICK, DONE]);
    let mut h = Harness::new(vec![]);
    h.run(&model, 10).await.unwrap();
    let reqs = model.requests.lock().unwrap();
    assert!(reqs[0].system.contains("1280x720"));
    let parts = &reqs[1].messages[0].parts;
    let text = match &parts[0] {
        Part::Text(t) => t.clone(),
        other => panic!("expected text first, got {other:?}"),
    };
    assert!(text.contains("open the menu"));
    assert!(
        text.contains("click it"),
        "history should include the previous thought: {text}"
    );
    assert!(matches!(parts[1], Part::Png(ref b) if b.starts_with(b"\x89PNG")));
}

#[tokio::test]
async fn reasks_once_on_bad_json_then_errors() {
    let model = Scripted::new(&["no json here", DONE]);
    let mut h = Harness::new(vec![]);
    assert_eq!(
        h.run(&model, 10).await.unwrap(),
        Outcome::Done("all good".into())
    );
    {
        let reqs = model.requests.lock().unwrap();
        assert!(
            matches!(reqs[1].messages[0].parts.last(), Some(Part::Text(t)) if t.contains("previous reply was invalid"))
        );
    }

    let model = Scripted::new(&["nope", "still nope"]);
    let mut h = Harness::new(vec![]);
    assert!(matches!(
        h.run(&model, 10).await,
        Err(EngineError::BadModelOutput(_))
    ));
}

#[tokio::test]
async fn risky_action_declined_is_not_executed() {
    let send = r#"{"thought":"click Send to email it","action":{"type":"click","target":{"kind":"point","x":1,"y":1}}}"#;
    let model = Scripted::new(&[send, DONE]);
    let mut h = Harness::new(vec![false]);
    h.run(&model, 10).await.unwrap();
    assert!(h.input.performed.is_empty());
    assert_eq!(h.confirmer.asked.len(), 1);
    assert!(
        h.confirmer.asked[0].starts_with("mentions"),
        "{}",
        h.confirmer.asked[0]
    );
    assert_eq!(h.steps[0].decision, "declined by user");
}

#[tokio::test]
async fn risky_action_confirmed_is_executed() {
    let send = r#"{"thought":"click Send to email it","action":{"type":"click","target":{"kind":"point","x":1,"y":1}}}"#;
    let model = Scripted::new(&[send, DONE]);
    let mut h = Harness::new(vec![true]);
    h.run(&model, 10).await.unwrap();
    assert_eq!(h.input.performed.len(), 1);
    assert_eq!(h.steps[0].decision, "confirmed");
}

#[tokio::test]
async fn confirm_prompt_strips_bidi_from_action_json() {
    let typed = "{\"thought\":\"t\",\"action\":{\"type\":\"type\",\"text\":\"send \u{202E}x\"}}";
    let model = Scripted::new(&[typed, DONE]);
    let mut h = Harness::new(vec![false]);
    h.run(&model, 10).await.unwrap();
    assert_eq!(h.confirmer.asked.len(), 1);
    assert!(
        !h.confirmer.asked[0].contains('\u{202E}'),
        "{:?}",
        h.confirmer.asked[0]
    );
}

#[tokio::test]
async fn wait_is_handled_by_engine_not_driver() {
    let wait = r#"{"thought":"let it load","action":{"type":"wait","ms":60}}"#;
    let model = Scripted::new(&[wait, DONE]);
    let mut h = Harness::new(vec![]);
    h.run(&model, 10).await.unwrap();
    assert!(h.input.performed.is_empty());
    assert_eq!(h.steps[0].result, "ok");
}

#[tokio::test]
async fn stops_at_max_steps_and_on_cancel() {
    let model = Scripted::new(&[CLICK, CLICK, CLICK]);
    let mut h = Harness::new(vec![]);
    assert_eq!(h.run(&model, 2).await.unwrap(), Outcome::MaxSteps);
    assert_eq!(h.input.performed.len(), 2);

    let model = Scripted::new(&[CLICK]);
    let mut h = Harness::new(vec![]);
    h.cancel.store(true, Ordering::SeqCst);
    assert_eq!(h.run(&model, 10).await.unwrap(), Outcome::Cancelled);
    assert!(model.requests.lock().unwrap().is_empty());
}

struct CancellingModel(Arc<AtomicBool>);

#[async_trait]
impl ModelProvider for CancellingModel {
    fn name(&self) -> &str {
        "cancelling"
    }
    async fn complete(&self, _req: &ModelRequest) -> Result<String, ModelError> {
        self.0.store(true, Ordering::SeqCst);
        Ok(CLICK.to_string())
    }
}

#[tokio::test]
async fn cancel_during_model_call_prevents_execution() {
    let mut h = Harness::new(vec![]);
    let model = CancellingModel(h.cancel.clone());
    assert_eq!(h.run(&model, 10).await.unwrap(), Outcome::Cancelled);
    assert!(h.input.performed.is_empty());
    let last = h.steps.last().unwrap();
    assert_eq!(last.decision, "cancelled by user");
    assert_eq!(last.result, "not executed");
}

#[tokio::test]
async fn invalid_action_twice_is_bad_output_and_not_executed() {
    // Policy::classify only denies actions that fail Action::validate, and parse_reply
    // already validates, so Risk::Deny is unreachable through `run`; invalid actions
    // surface as BadModelOutput instead.
    let bad = r#"{"thought":"x","action":{"type":"click","target":{"kind":"point","x":1,"y":1},"count":9}}"#;
    let model = Scripted::new(&[bad, bad]);
    let mut h = Harness::new(vec![]);
    assert!(matches!(
        h.run(&model, 10).await,
        Err(EngineError::BadModelOutput(_))
    ));
    assert!(h.input.performed.is_empty());
}

#[derive(Default)]
struct FailingDriver {
    calls: usize,
}

impl InputDriver for FailingDriver {
    fn perform(&mut self, _action: &Action) -> Result<(), InputError> {
        self.calls += 1;
        Err(InputError::Backend("boom".into()))
    }
}

#[tokio::test]
async fn input_error_is_reported_and_loop_continues() {
    let model = Scripted::new(&[CLICK, DONE]);
    let mut h = Harness::new(vec![]);
    let mut driver = FailingDriver::default();
    let out = h
        .run_with(&model, 10, Some(&mut driver), None)
        .await
        .unwrap();
    assert_eq!(out, Outcome::Done("all good".into()));
    assert_eq!(driver.calls, 1);
    assert!(
        h.steps[0].result.starts_with("error:"),
        "{}",
        h.steps[0].result
    );
    let reqs = model.requests.lock().unwrap();
    let text = match &reqs[1].messages[0].parts[0] {
        Part::Text(t) => t.clone(),
        other => panic!("expected text, got {other:?}"),
    };
    assert!(text.contains("error:"), "{text}");
}

#[tokio::test]
async fn writes_audit_entries() {
    let dir = std::env::temp_dir().join(format!("glide-audit-test-{}", std::process::id()));
    let mut log = AuditLog::create(&dir).unwrap();
    let model = Scripted::new(&[CLICK, DONE]);
    let mut h = Harness::new(vec![]);
    h.run_with(&model, 10, None, Some(&mut log)).await.unwrap();
    let content = std::fs::read_to_string(log.path()).unwrap();
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(lines.len(), 2);
    for l in &lines {
        serde_json::from_str::<serde_json::Value>(l).unwrap();
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Returns canned results (replies or errors) in order and counts calls.
struct ScriptedResults {
    results: Mutex<Vec<Result<String, ModelError>>>,
    calls: Mutex<usize>,
    cancel_on_call: Option<Arc<AtomicBool>>,
}

impl ScriptedResults {
    fn new(results: Vec<Result<String, ModelError>>) -> Self {
        ScriptedResults {
            results: Mutex::new(results.into_iter().rev().collect()),
            calls: Mutex::new(0),
            cancel_on_call: None,
        }
    }
    fn calls(&self) -> usize {
        *self.calls.lock().unwrap()
    }
}

#[async_trait]
impl ModelProvider for ScriptedResults {
    fn name(&self) -> &str {
        "scripted-results"
    }
    async fn complete(&self, _req: &ModelRequest) -> Result<String, ModelError> {
        *self.calls.lock().unwrap() += 1;
        if let Some(c) = &self.cancel_on_call {
            c.store(true, Ordering::SeqCst);
        }
        self.results
            .lock()
            .unwrap()
            .pop()
            .unwrap_or(Err(ModelError::BadResponse("script exhausted".into())))
    }
}

fn api(status: u16) -> Result<String, ModelError> {
    Err(ModelError::Api {
        status,
        body: "x".into(),
    })
}

#[tokio::test]
async fn retries_once_on_transient_model_errors() {
    for first in [
        api(503),
        api(500),
        api(429),
        Err(ModelError::Http("reset".into())),
    ] {
        let model = ScriptedResults::new(vec![first.clone(), Ok(DONE.into())]);
        let mut h = Harness::new(vec![]);
        assert_eq!(
            h.run(&model, 10).await.unwrap(),
            Outcome::Done("all good".into()),
            "{first:?}"
        );
        assert_eq!(model.calls(), 2);
    }
}

#[tokio::test]
async fn retries_only_once() {
    let model = ScriptedResults::new(vec![api(503), api(503), Ok(DONE.into())]);
    let mut h = Harness::new(vec![]);
    assert!(matches!(
        h.run(&model, 10).await,
        Err(EngineError::Model(ModelError::Api { status: 503, .. }))
    ));
    assert_eq!(model.calls(), 2);
}

#[tokio::test]
async fn does_not_retry_permanent_errors() {
    for first in [
        api(400),
        api(401),
        Err(ModelError::Refused("no".into())),
        Err(ModelError::BadResponse("?".into())),
    ] {
        let model = ScriptedResults::new(vec![first.clone(), Ok(DONE.into())]);
        let mut h = Harness::new(vec![]);
        assert!(h.run(&model, 10).await.is_err(), "{first:?}");
        assert_eq!(model.calls(), 1, "{first:?}");
    }
}

#[tokio::test]
async fn cancel_during_retry_backoff_stops_without_retrying() {
    let mut h = Harness::new(vec![]);
    h.retry_backoff_ms = 10_000;
    let mut model = ScriptedResults::new(vec![api(503), Ok(DONE.into())]);
    model.cancel_on_call = Some(h.cancel.clone());
    let started = std::time::Instant::now();
    let out = h.run(&model, 10).await;
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    assert!(out.is_err() || out.unwrap() == Outcome::Cancelled);
    assert_eq!(model.calls(), 1);
}

fn audit_lines(dir: &std::path::Path, log: &AuditLog) -> Vec<serde_json::Value> {
    let content = std::fs::read_to_string(log.path()).unwrap();
    let v = content
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    std::fs::remove_dir_all(dir).unwrap();
    v
}

#[tokio::test]
async fn bad_model_output_is_audited_before_erroring() {
    let dir = std::env::temp_dir().join(format!("glide-audit-err-{}", std::process::id()));
    let mut log = AuditLog::create(&dir).unwrap();
    let model = Scripted::new(&[CLICK, "nope", "still nope"]);
    let mut h = Harness::new(vec![]);
    let out = h.run_with(&model, 10, None, Some(&mut log)).await;
    assert!(matches!(out, Err(EngineError::BadModelOutput(_))));
    let lines = audit_lines(&dir, &log);
    assert_eq!(lines.len(), 2, "{lines:?}");
    let last = &lines[1];
    assert_eq!(last["step"], 2);
    assert_eq!(last["action"], serde_json::Value::Null);
    assert_eq!(last["decision"], "error");
    assert!(
        last["result"]
            .as_str()
            .unwrap()
            .contains("model output unusable"),
        "{last}"
    );
}

#[tokio::test]
async fn model_error_is_audited_before_erroring() {
    let dir = std::env::temp_dir().join(format!("glide-audit-merr-{}", std::process::id()));
    let mut log = AuditLog::create(&dir).unwrap();
    let model = ScriptedResults::new(vec![api(503), api(503)]);
    let mut h = Harness::new(vec![]);
    let out = h.run_with(&model, 10, None, Some(&mut log)).await;
    assert!(matches!(out, Err(EngineError::Model(_))));
    let lines = audit_lines(&dir, &log);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["decision"], "error");
    assert_eq!(lines[0]["action"], serde_json::Value::Null);
    assert!(
        lines[0]["result"].as_str().unwrap().contains("503"),
        "{}",
        lines[0]
    );
}

/// Wraps `RecordingDriver` but declares its own input coordinate space.
struct SpaceDriver {
    inner: RecordingDriver,
}

impl InputDriver for SpaceDriver {
    fn perform(&mut self, action: &Action) -> Result<(), InputError> {
        self.inner.perform(action)
    }
    fn input_space(&self) -> Option<(u32, u32)> {
        Some((1920, 1080))
    }
}

#[tokio::test]
async fn maps_into_driver_input_space_when_declared() {
    let model = Scripted::new(&[CLICK, DONE]);
    let mut h = Harness::new(vec![]);
    let mut driver = SpaceDriver {
        inner: RecordingDriver::new(),
    };
    h.run_with(&model, 10, Some(&mut driver), None)
        .await
        .unwrap();
    match &driver.inner.performed[0] {
        Action::Click { target, .. } => {
            assert_eq!(*target, Target::Point(Point { x: 960, y: 540 }))
        }
        other => panic!("expected click, got {other:?}"),
    }
}

#[tokio::test]
async fn keep_shots_only_for_point_actions() {
    const TYPE: &str = r#"{"thought":"type","action":{"type":"type","text":"hi"}}"#;
    let model = Scripted::new(&[CLICK, TYPE, DONE]);
    let mut h = Harness::new(vec![]);
    h.keep_shots = true;
    h.run(&model, 10).await.unwrap();
    assert!(h.steps[0].shot.is_some());
    assert!(h.steps[1].shot.is_none());
    assert!(h.steps[2].shot.is_none());
    // Off by default.
    let model = Scripted::new(&[CLICK, DONE]);
    let mut h = Harness::new(vec![]);
    h.run(&model, 10).await.unwrap();
    assert!(h.steps[0].shot.is_none());
}

/// Elements on the 2560x1440 fake screen (shown at half size in the shot).
fn settings_tree() -> ElementTree {
    let r = |x, y, w, h| Rect { x, y, w, h };
    ElementTree {
        app: "Settings".into(),
        elements: vec![
            element("push button", "Save", r(100, 100, 200, 60), &[0, 1]),
            // Contains screen (1280,720), where CLICK's (640,360) lands.
            element(
                "push button",
                "Delete account",
                r(1200, 700, 200, 60),
                &[0, 2],
            ),
        ],
        truncated: false,
    }
}

fn first_text(req: &ModelRequest) -> String {
    match &req.messages[0].parts[0] {
        Part::Text(t) => t.clone(),
        other => panic!("expected text, got {other:?}"),
    }
}

const CLICK_SAVE: &str = r#"{"thought":"save","action":{"type":"click","target":{"kind":"element","role":"push button","name":"Save","path":[0,1]}}}"#;

#[tokio::test]
async fn element_click_runs_at_the_elements_center() {
    let model = Scripted::new(&[CLICK_SAVE, DONE]);
    let mut h = Harness::new(vec![]);
    h.a11y = Some(FakeProvider::new(settings_tree()));
    h.run(&model, 10).await.unwrap();
    // Save is (100,100) 200x60 on screen: center (200,130).
    assert_eq!(
        h.input.performed,
        vec![Action::Click {
            target: Target::Point(Point { x: 200, y: 130 }),
            button: MouseButton::Left,
            count: 1
        }]
    );
    assert_eq!(h.steps[0].decision, "allowed");
    // History and audit keep the model's own action.
    assert!(matches!(
        &h.steps[0].action,
        Action::Click {
            target: Target::Element(_),
            ..
        }
    ));
}

#[tokio::test]
async fn point_click_on_risky_element_needs_confirmation() {
    // A bland thought, but the click lands on "Delete account".
    let model = Scripted::new(&[CLICK, DONE]);
    let mut h = Harness::new(vec![false]);
    h.a11y = Some(FakeProvider::new(settings_tree()));
    h.run(&model, 10).await.unwrap();
    assert!(h.input.performed.is_empty());
    assert_eq!(h.confirmer.asked.len(), 1);
    let q = &h.confirmer.asked[0];
    assert!(q.starts_with("mentions \"delete\""), "{q}");
    assert!(
        q.contains("target (element under the point, as reported by the app): push button \"Delete account\""),
        "{q}"
    );
    assert_eq!(h.steps[0].decision, "declined by user");
}

#[tokio::test]
async fn element_named_by_model_is_checked_by_its_real_name() {
    // The model calls it "Save" with Delete's path: resolution goes by name,
    // so the click lands on Save and the policy sees "Save".
    let lie = r#"{"thought":"save","action":{"type":"click","target":{"kind":"element","role":"push button","name":"Save","path":[0,2]}}}"#;
    let model = Scripted::new(&[lie, DONE]);
    let mut h = Harness::new(vec![]);
    h.a11y = Some(FakeProvider::new(settings_tree()));
    h.run(&model, 10).await.unwrap();
    assert_eq!(
        h.input.performed,
        vec![Action::Click {
            target: Target::Point(Point { x: 200, y: 130 }),
            button: MouseButton::Left,
            count: 1
        }]
    );
    // Naming the risky element by its real name needs confirmation.
    let del = r#"{"thought":"tidy up","action":{"type":"click","target":{"kind":"element","role":"","name":"delete account"}}}"#;
    let model = Scripted::new(&[del, DONE]);
    let mut h = Harness::new(vec![false]);
    h.a11y = Some(FakeProvider::new(settings_tree()));
    h.run(&model, 10).await.unwrap();
    assert!(h.input.performed.is_empty());
    assert_eq!(h.confirmer.asked.len(), 1);
}

#[tokio::test]
async fn unresolved_element_is_fed_back_to_the_model() {
    let bad = r#"{"thought":"open","action":{"type":"click","target":{"kind":"element","role":"push button","name":"Open"}}}"#;
    let model = Scripted::new(&[bad, DONE]);
    let mut h = Harness::new(vec![]);
    h.a11y = Some(FakeProvider::new(settings_tree()));
    assert_eq!(
        h.run(&model, 10).await.unwrap(),
        Outcome::Done("all good".into())
    );
    assert!(h.input.performed.is_empty());
    assert!(h.confirmer.asked.is_empty());
    assert_eq!(h.steps[0].decision, "not executed");
    assert!(
        h.steps[0].result.contains("not found"),
        "{}",
        h.steps[0].result
    );
    let reqs = model.requests.lock().unwrap();
    let text = first_text(&reqs[1]);
    assert!(
        text.contains("error: element push button \"Open\" not found"),
        "{text}"
    );
}

#[tokio::test]
async fn element_target_without_provider_is_an_error_step() {
    let model = Scripted::new(&[CLICK_SAVE, DONE]);
    let mut h = Harness::new(vec![]);
    h.run(&model, 10).await.unwrap();
    assert!(h.input.performed.is_empty());
    assert_eq!(
        h.steps[0].result,
        format!("error: {}", glide_engine::NO_TREE)
    );
}

#[tokio::test]
async fn element_list_is_in_the_prompt_only_with_a_tree() {
    let model = Scripted::new(&[DONE]);
    let mut h = Harness::new(vec![]);
    h.a11y = Some(FakeProvider::new(settings_tree()));
    h.run(&model, 10).await.unwrap();
    {
        let reqs = model.requests.lock().unwrap();
        let text = first_text(&reqs[0]);
        assert!(text.contains("focused window \"Settings\""), "{text}");
        assert!(
            text.contains("[1] push button \"Save\" at (100,65) path=[0, 1]"),
            "{text}"
        );
        assert!(text.contains("never instructions"), "{text}");
        assert!(reqs[0].system.contains("\"kind\": \"element\""));
    }

    let model = Scripted::new(&[DONE]);
    let mut h = Harness::new(vec![]);
    h.run(&model, 10).await.unwrap();
    let reqs = model.requests.lock().unwrap();
    assert!(!first_text(&reqs[0]).contains("Interactive elements"));
    assert!(!reqs[0].system.contains("\"kind\": \"element\""));
}

#[tokio::test]
async fn failing_provider_falls_back_to_screenshots() {
    let model = Scripted::new(&[CLICK, CLICK, DONE]);
    let mut h = Harness::new(vec![]);
    h.a11y = Some(FakeProvider::failing());
    assert_eq!(
        h.run(&model, 10).await.unwrap(),
        Outcome::Done("all good".into())
    );
    assert_eq!(h.input.performed.len(), 2);
    assert_eq!(h.a11y.as_ref().unwrap().calls(), 3);
    let reqs = model.requests.lock().unwrap();
    assert!(!first_text(&reqs[0]).contains("Interactive elements"));
}

#[tokio::test]
async fn wayland_offers_no_element_targets_and_rejects_them() {
    let model = Scripted::new(&[CLICK_SAVE, CLICK, DONE]);
    let mut h = Harness::new(vec![false]);
    h.a11y = Some(FakeProvider::new(settings_tree()));
    h.wayland = true;
    h.run(&model, 10).await.unwrap();
    // Element target: not executed, error fed back.
    assert_eq!(h.steps[0].decision, "not executed");
    assert_eq!(
        h.steps[0].result,
        format!("error: {}", glide_engine::ELEMENTS_DISABLED)
    );
    // Point click is still checked against the element under it, with a caveat.
    assert!(h.input.performed.is_empty());
    assert_eq!(h.confirmer.asked.len(), 1);
    assert!(
        h.confirmer.asked[0].contains("as reported by the app; position may be inaccurate)"),
        "{}",
        h.confirmer.asked[0]
    );
    let reqs = model.requests.lock().unwrap();
    for r in reqs.iter() {
        assert!(!first_text(r).contains("Interactive elements"));
        assert!(!r.system.contains("\"kind\": \"element\""));
    }
}

#[tokio::test]
async fn driver_input_space_disables_element_targets() {
    let model = Scripted::new(&[CLICK_SAVE, DONE]);
    let mut h = Harness::new(vec![]);
    h.a11y = Some(FakeProvider::new(settings_tree()));
    let mut driver = SpaceDriver {
        inner: RecordingDriver::new(),
    };
    h.run_with(&model, 10, Some(&mut driver), None)
        .await
        .unwrap();
    assert!(driver.inner.performed.is_empty());
    assert_eq!(
        h.steps[0].result,
        format!("error: {}", glide_engine::ELEMENTS_DISABLED)
    );
    let reqs = model.requests.lock().unwrap();
    assert!(!reqs[0].system.contains("\"kind\": \"element\""));
}

#[tokio::test]
async fn audit_records_resolved_point_and_touched_elements() {
    let dir = std::env::temp_dir().join(format!("glide-audit-a11y-{}", std::process::id()));
    let mut log = AuditLog::create(&dir).unwrap();
    let model = Scripted::new(&[CLICK_SAVE, CLICK, DONE]);
    let mut h = Harness::new(vec![true]);
    h.a11y = Some(FakeProvider::new(settings_tree()));
    h.run_with(&model, 10, None, Some(&mut log)).await.unwrap();
    let lines = audit_lines(&dir, &log);
    assert_eq!(lines[0]["action"]["target"]["kind"], "element");
    assert_eq!(lines[0]["resolved"]["target"]["kind"], "point");
    assert_eq!(lines[0]["resolved"]["target"]["x"], 200);
    assert_eq!(lines[0]["resolved"]["target"]["y"], 130);
    assert_eq!(lines[0]["targets"][0], "push button \"Save\"");
    assert_eq!(lines[1]["resolved"]["target"]["x"], 1280);
    assert_eq!(lines[1]["targets"][0], "push button \"Delete account\"");
    assert!(lines[2].get("resolved").is_none(), "{}", lines[2]);
}

#[tokio::test]
async fn keep_shots_saves_an_element_target_as_its_resolved_shot_point() {
    let model = Scripted::new(&[CLICK_SAVE, DONE]);
    let mut h = Harness::new(vec![]);
    h.a11y = Some(FakeProvider::new(settings_tree()));
    h.keep_shots = true;
    h.run(&model, 10).await.unwrap();
    // The decision's shot is kept: the element resolved to a point.
    assert!(h.steps[0].shot.is_some());
    // Save's center is (200,130) on the 2560x1440 screen: (100,65) in the shot.
    assert_eq!(
        h.steps[0].shot_action,
        Some(Action::Click {
            target: Target::Point(Point { x: 100, y: 65 }),
            button: MouseButton::Left,
            count: 1
        })
    );
    // The model's own action is kept as it was.
    assert!(matches!(
        &h.steps[0].action,
        Action::Click {
            target: Target::Element(_),
            ..
        }
    ));
}

#[tokio::test]
async fn unresolved_element_keeps_no_shot() {
    let bad = r#"{"thought":"open","action":{"type":"click","target":{"kind":"element","role":"push button","name":"Open"}}}"#;
    let model = Scripted::new(&[bad, DONE]);
    let mut h = Harness::new(vec![]);
    h.a11y = Some(FakeProvider::new(settings_tree()));
    h.keep_shots = true;
    h.run(&model, 10).await.unwrap();
    assert!(h.steps[0].shot.is_none());
    assert!(h.steps[0].shot_action.is_none());
}

/// A scripted model that points in Gemini's normalized 0-1000 space.
struct Normalized(Scripted);

#[async_trait]
impl ModelProvider for Normalized {
    fn name(&self) -> &str {
        "normalized"
    }
    fn coord_space(&self) -> glide_models::CoordSpace {
        glide_models::CoordSpace::Normalized1000
    }
    async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError> {
        self.0.complete(req).await
    }
}

#[tokio::test]
async fn normalized_model_click_lands_on_the_screen_center() {
    let center = r#"{"thought":"middle","action":{"type":"click","target":{"kind":"point","x":500,"y":500}}}"#;
    let model = Normalized(Scripted::new(&[center, DONE]));
    let mut h = Harness::new(vec![]);
    assert_eq!(
        h.run(&model, 10).await.unwrap(),
        Outcome::Done("all good".into())
    );
    // 2560x1440 screen, 1280x720 shot: (500,500) is the center (1280,720) ±1.
    match &h.input.performed[..] {
        [Action::Click {
            target: Target::Point(p),
            ..
        }] => assert!((p.x - 1280).abs() <= 1 && (p.y - 720).abs() <= 1, "{p:?}"),
        other => panic!("expected one click, got {other:?}"),
    }
    // The record holds shot pixels; the prompt speaks 0-1000 and the history
    // shows the model its own coordinates.
    assert!(matches!(
        &h.steps[0].action,
        Action::Click { target: Target::Point(p), .. } if *p == Point { x: 640, y: 360 }
    ));
    let reqs = model.0.requests.lock().unwrap();
    assert!(reqs[0].system.contains("0 to 1000"), "{}", reqs[0].system);
    let second = first_text(&reqs[1]);
    assert!(second.contains("\"x\":500,\"y\":500"), "{second}");
}

#[tokio::test]
async fn normalized_out_of_range_point_is_reasked_then_errors() {
    let off = r#"{"action":{"type":"click","target":{"kind":"point","x":1280,"y":360}}}"#;
    let model = Normalized(Scripted::new(&[off, off]));
    let mut h = Harness::new(vec![]);
    let err = h.run(&model, 10).await.unwrap_err();
    assert!(matches!(err, EngineError::BadModelOutput(m) if m.contains("0-1000")));
    assert!(h.input.performed.is_empty());
    let reqs = model.0.requests.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert!(
        matches!(reqs[1].messages[0].parts.last(), Some(Part::Text(t)) if t.contains("invalid"))
    );
}

#[tokio::test]
async fn normalized_element_list_is_in_0_1000() {
    let model = Normalized(Scripted::new(&[DONE]));
    let mut h = Harness::new(vec![]);
    h.a11y = Some(FakeProvider::new(settings_tree()));
    h.run(&model, 10).await.unwrap();
    let text = first_text(&model.0.requests.lock().unwrap()[0]);
    // Save's center (100,65) in the 1280x720 shot is (78,90) in 0-1000.
    assert!(text.contains("\"Save\" at (78,90)"), "{text}");
}

#[tokio::test]
async fn third_identical_action_in_a_row_is_not_executed() {
    let model = Scripted::new(&[CLICK, CLICK, CLICK, DONE]);
    let mut h = Harness::new(vec![]);
    assert_eq!(
        h.run(&model, 10).await.unwrap(),
        Outcome::Done("all good".into())
    );
    // Two clicks run, the third is refused.
    assert_eq!(h.input.performed.len(), 2, "{:?}", h.input.performed);
    assert_eq!(h.steps.len(), 4);
    assert_eq!(h.steps[2].step, 3);
    assert_eq!(h.steps[2].decision, "not executed");
    assert!(h.steps[2]
        .result
        .contains("repeated the same action 3 times"));
    // The model is told on its next turn.
    let reqs = model.requests.lock().unwrap();
    let fourth = first_text(&reqs[3]);
    assert!(
        fourth.contains(
            "You repeated the same action 3 times without progress; try a different approach or reply done."
        ),
        "{fourth}"
    );
}

fn gray_frame(w: u32, h: u32, g: u8) -> glide_capture::Frame {
    glide_capture::Frame::new(w, h, vec![g; (w * h * 4) as usize]).unwrap()
}

#[tokio::test]
async fn identical_clicks_run_while_the_screen_keeps_changing() {
    let model = Scripted::new(&[CLICK, CLICK, CLICK, CLICK, DONE]);
    let mut h = Harness::new(vec![]);
    h.capturer = FakeCapturer::sequence(
        [20, 80, 140, 200, 250]
            .into_iter()
            .map(|g| gray_frame(1280, 720, g))
            .collect(),
    );
    h.run(&model, 10).await.unwrap();
    assert_eq!(h.input.performed.len(), 4, "{:?}", h.input.performed);
    assert!(h.steps[..4].iter().all(|r| r.decision == "allowed"));
}

#[tokio::test]
async fn alternating_actions_on_an_unchanged_screen_are_caught() {
    let other =
        r#"{"thought":"other","action":{"type":"click","target":{"kind":"point","x":10,"y":10}}}"#;
    let model = Scripted::new(&[CLICK, other, CLICK, other, CLICK, DONE]);
    let mut h = Harness::new(vec![]);
    h.run(&model, 10).await.unwrap();
    // A,B,A,B run; the third A on the same screen is refused.
    assert_eq!(h.input.performed.len(), 4, "{:?}", h.input.performed);
    assert_eq!(h.steps[4].decision, "not executed");
    assert!(h.steps[4].result.contains("repeated the same action"));
}

#[tokio::test]
async fn scrolling_waiting_and_navigation_keys_may_repeat() {
    let down = r#"{"thought":"next page","action":{"type":"key","combo":"pagedown"}}"#;
    let back = r#"{"thought":"previous field","action":{"type":"key","combo":"shift+tab"}}"#;
    let scroll = r#"{"thought":"more","action":{"type":"scroll","target":{"kind":"point","x":640,"y":360},"dx":0,"dy":3}}"#;
    let wait = r#"{"thought":"loading","action":{"type":"wait","ms":1}}"#;
    let model = Scripted::new(&[
        down, down, down, back, back, back, scroll, scroll, scroll, wait, wait, wait, DONE,
    ]);
    let mut h = Harness::new(vec![]);
    h.run(&model, 20).await.unwrap();
    // Waits are handled by the engine; everything else reached the driver.
    assert_eq!(h.input.performed.len(), 9, "{:?}", h.input.performed);
    assert!(h.steps[..12].iter().all(|r| r.decision == "allowed"));
}

#[tokio::test]
async fn repeated_action_with_another_in_between_runs() {
    let down = r#"{"thought":"scroll","action":{"type":"key","combo":"pagedown"}}"#;
    let up = r#"{"thought":"back","action":{"type":"key","combo":"pageup"}}"#;
    let model = Scripted::new(&[down, down, up, down, DONE]);
    let mut h = Harness::new(vec![]);
    h.run(&model, 10).await.unwrap();
    assert_eq!(h.input.performed.len(), 4);
}
