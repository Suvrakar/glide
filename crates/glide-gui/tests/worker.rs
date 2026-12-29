//! Runs started from the app, end to end with fakes: a fake screen, a
//! recording input driver and a scripted model. No real desktop, no network.
use async_trait::async_trait;
use glide_capture::FakeCapturer;
use glide_gui::run::{start_skill, start_task, Notify, SkillRequest, TaskRequest, WorkerOptions};
use glide_gui::{
    Host, ModelNeed, RunEnd, RunEvent, RunKit, RunNeeds, Settings, SettingsUpdate, WINDOW_NOTE,
};
use glide_input::{InputDriver, InputError, RecordingDriver};
use glide_models::{ModelError, ModelProvider, ModelRequest, Part};
use glide_safety::Policy;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Scripted {
    replies: Mutex<Vec<String>>,
    seen: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl ModelProvider for Scripted {
    fn name(&self) -> &str {
        "scripted"
    }
    async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError> {
        for m in &req.messages {
            for p in &m.parts {
                if let Part::Text(t) = p {
                    self.seen.lock().unwrap().push(t.clone());
                }
            }
        }
        self.replies
            .lock()
            .unwrap()
            .pop()
            .ok_or(ModelError::BadResponse("script exhausted".into()))
    }
}

/// Shares what was performed with the test.
struct SharedInput(Arc<Mutex<Vec<glide_core::Action>>>);

impl InputDriver for SharedInput {
    fn perform(&mut self, a: &glide_core::Action) -> Result<(), InputError> {
        self.0.lock().unwrap().push(a.clone());
        Ok(())
    }
}

#[derive(Default)]
struct FakeHost {
    replies: Vec<&'static str>,
    seen: Arc<Mutex<Vec<String>>>,
    performed: Arc<Mutex<Vec<glide_core::Action>>>,
    needs: Mutex<Vec<RunNeeds>>,
    fail_open: bool,
}

impl Host for FakeHost {
    fn settings(&self) -> Result<Settings, String> {
        Ok(Settings::default())
    }
    fn save_settings(&self, _u: &SettingsUpdate) -> Result<String, String> {
        Ok("saved".into())
    }
    fn test_model(&self, _u: &SettingsUpdate) -> Result<String, String> {
        Ok("OK".into())
    }
    fn open_run(&self, needs: &RunNeeds) -> Result<RunKit, String> {
        self.needs.lock().unwrap().push(*needs);
        if self.fail_open {
            return Err("no backend".into());
        }
        let model: Option<Box<dyn ModelProvider>> = match needs.model {
            ModelNeed::None => None,
            _ => Some(Box::new(Scripted {
                replies: Mutex::new(self.replies.iter().rev().map(|s| s.to_string()).collect()),
                seen: self.seen.clone(),
            })),
        };
        let input: Box<dyn InputDriver> = if needs.dry_run {
            Box::new(RecordingDriver::new())
        } else {
            Box::new(SharedInput(self.performed.clone()))
        };
        Ok(RunKit {
            capturer: Box::new(FakeCapturer::solid(1280, 720)),
            input,
            model,
            policy: Policy::default(),
            audit: None,
            a11y: None,
            wayland_session: false,
            label: "fake / scripted".into(),
            notes: vec!["audit log: none".into()],
        })
    }
    fn skill_dirs(&self) -> Vec<PathBuf> {
        Vec::new()
    }
}

const CLICK: &str =
    r#"{"thought":"click it","action":{"type":"click","target":{"kind":"point","x":640,"y":360}}}"#;
const ENTER: &str = r#"{"thought":"submit","action":{"type":"key","combo":"enter"}}"#;
const DONE: &str = r#"{"thought":"finished","action":{"type":"done","summary":"all good"}}"#;

fn opts() -> WorkerOptions {
    WorkerOptions {
        hide_wait: Duration::from_secs(5),
        can_hide: true,
    }
}

fn notify() -> Notify {
    Arc::new(|| {})
}

/// Collects events until the run finishes, answering questions with `answer`.
fn collect(
    events: &std::sync::mpsc::Receiver<RunEvent>,
    mut answer: impl FnMut(&str) -> Option<bool>,
) -> (Vec<String>, RunEnd) {
    let mut kinds = Vec::new();
    loop {
        match events
            .recv_timeout(Duration::from_secs(10))
            .expect("run hung")
        {
            RunEvent::Started { .. } => kinds.push("started".to_string()),
            RunEvent::Hide(ack) => {
                kinds.push("hide".into());
                ack.answer(true);
            }
            RunEvent::Step(s) => {
                kinds.push(format!("step {} {}: {}", s.step, s.decision, s.result))
            }
            RunEvent::Confirm(req) => {
                kinds.push("confirm".into());
                match answer(&req.question) {
                    Some(a) => req.answer(a),
                    None => drop(req),
                }
            }
            RunEvent::Finished(end) => return (kinds, end),
        }
    }
}

fn task(dry_run: bool) -> TaskRequest {
    TaskRequest {
        task: "open the calculator".into(),
        dry_run,
        max_steps: 5,
        a11y: false,
    }
}

#[test]
fn task_runs_hides_and_shows_steps_with_the_shot() {
    let host = Arc::new(FakeHost {
        replies: vec![CLICK, DONE],
        ..FakeHost::default()
    });
    let h = start_task(host.clone(), task(false), notify(), opts());
    assert!(h.hide);
    let mut shot_seen = false;
    let mut kinds = Vec::new();
    let end = loop {
        match h.events.recv_timeout(Duration::from_secs(10)).unwrap() {
            RunEvent::Step(s) => {
                if s.step == 1 {
                    // 1280x720 screen, thumbnail 960x540.
                    assert_eq!(s.point, Some((480, 270)));
                    let shot = s.shot.as_ref().expect("the screenshot the AI saw");
                    shot_seen = (shot.width, shot.height) == (960, 540);
                }
                kinds.push(format!("step {}", s.step));
            }
            RunEvent::Finished(e) => break e,
            RunEvent::Hide(ack) => {
                kinds.push("hide".into());
                ack.answer(true);
            }
            RunEvent::Started { label, .. } => kinds.push(label),
            RunEvent::Confirm(_) => panic!("nothing risky here"),
        }
    };
    assert_eq!(end, RunEnd::Done("all good".into()));
    assert_eq!(kinds, vec!["fake / scripted", "hide", "step 1", "step 2"]);
    assert!(shot_seen, "the screenshot the AI saw is shown");
    assert_eq!(host.performed.lock().unwrap().len(), 1);
    assert!(host.seen.lock().unwrap()[0].contains(WINDOW_NOTE));
    let needs = host.needs.lock().unwrap()[0];
    assert_eq!(needs.model, ModelNeed::Required);
    assert!(!needs.dry_run);
}

#[test]
fn dry_run_never_hides_or_performs() {
    let host = Arc::new(FakeHost {
        replies: vec![CLICK, DONE],
        ..FakeHost::default()
    });
    let h = start_task(host.clone(), task(true), notify(), opts());
    assert!(!h.hide);
    let (kinds, end) = collect(&h.events, |_| None);
    assert!(!kinds.contains(&"hide".to_string()), "{kinds:?}");
    assert_eq!(end, RunEnd::Done("all good".into()));
    assert!(host.performed.lock().unwrap().is_empty());
}

#[test]
fn risky_step_is_asked_in_the_app() {
    // Allowed: the key is pressed.
    let host = Arc::new(FakeHost {
        replies: vec![ENTER, DONE],
        ..FakeHost::default()
    });
    let h = start_task(host.clone(), task(false), notify(), opts());
    let (kinds, end) = collect(&h.events, |q| {
        assert!(
            q.contains("action:") && q.contains("model says: submit"),
            "{q}"
        );
        Some(true)
    });
    assert!(
        kinds.contains(&"step 1 confirmed: ok".to_string()),
        "{kinds:?}"
    );
    assert_eq!(
        kinds.iter().filter(|k| *k == "hide").count(),
        2,
        "hidden before the first shot and again after the answer: {kinds:?}"
    );
    assert_eq!(end, RunEnd::Done("all good".into()));
    assert_eq!(host.performed.lock().unwrap().len(), 1);

    // Dropped unanswered (e.g. the window closed): denied, nothing pressed.
    let host = Arc::new(FakeHost {
        replies: vec![ENTER, DONE],
        ..FakeHost::default()
    });
    let h = start_task(host.clone(), task(false), notify(), opts());
    let (kinds, _) = collect(&h.events, |_| None);
    assert!(
        kinds.contains(&"step 1 declined by user: not executed".to_string()),
        "{kinds:?}"
    );
    assert!(host.performed.lock().unwrap().is_empty());
}

const TYPE: &str = r#"{"thought":"write","action":{"type":"type","text":"hello"}}"#;

#[test]
fn blind_typing_after_an_answer_is_refused_until_a_click() {
    let host = Arc::new(FakeHost {
        replies: vec![ENTER, TYPE, CLICK, TYPE, DONE],
        ..FakeHost::default()
    });
    let h = start_task(host.clone(), task(false), notify(), opts());
    let (kinds, end) = collect(&h.events, |_| Some(true));
    assert_eq!(end, RunEnd::Done("all good".into()));
    let refused = format!(
        "step 2 allowed: error: {}",
        glide_gui::guard::FOCUS_FEEDBACK
    );
    assert!(kinds.contains(&refused), "{kinds:?}");
    assert!(
        kinds.contains(&"step 4 allowed: ok".to_string()),
        "{kinds:?}"
    );
    // Enter (allowed), click, typing after the click: the refused typing never ran.
    let performed = host.performed.lock().unwrap();
    assert_eq!(performed.len(), 3, "{performed:?}");
    // The model was told why.
    assert!(host.seen.lock().unwrap()[2].contains("Focus may have changed"));
}

#[test]
fn wayland_real_runs_never_ask_to_hide() {
    let host = Arc::new(FakeHost {
        replies: vec![CLICK, DONE],
        ..FakeHost::default()
    });
    let wayland = WorkerOptions {
        can_hide: false,
        ..opts()
    };
    let h = start_task(host.clone(), task(false), notify(), wayland);
    assert!(!h.hide);
    let (kinds, end) = collect(&h.events, |_| None);
    assert_eq!(end, RunEnd::Done("all good".into()));
    assert!(!kinds.contains(&"hide".to_string()), "{kinds:?}");
    assert_eq!(
        host.performed.lock().unwrap().len(),
        1,
        "the real click ran"
    );
}

#[test]
fn a_window_that_cannot_hide_stops_the_run() {
    let host = Arc::new(FakeHost {
        replies: vec![CLICK, DONE],
        ..FakeHost::default()
    });
    let h = start_task(host.clone(), task(false), notify(), opts());
    let end = loop {
        match h.events.recv_timeout(Duration::from_secs(10)).unwrap() {
            RunEvent::Hide(ack) => ack.answer(false),
            RunEvent::Finished(e) => break e,
            _ => {}
        }
    };
    assert_eq!(end, RunEnd::Failed(glide_gui::run::HIDE_FAILED.into()));
    assert!(host.performed.lock().unwrap().is_empty());
    assert!(host.seen.lock().unwrap().is_empty(), "no screenshot sent");
}

#[test]
fn stop_while_confirming_denies_and_cancels() {
    let host = Arc::new(FakeHost {
        replies: vec![ENTER, DONE],
        ..FakeHost::default()
    });
    let h = start_task(host.clone(), task(false), notify(), opts());
    let cancel = h.cancel.clone();
    let mut held = Vec::new();
    let end = loop {
        match h.events.recv_timeout(Duration::from_secs(10)).unwrap() {
            RunEvent::Confirm(req) => {
                cancel.store(true, Ordering::SeqCst);
                held.push(req); // never answered
            }
            RunEvent::Hide(ack) => ack.answer(true),
            RunEvent::Finished(e) => break e,
            _ => {}
        }
    };
    assert_eq!(end, RunEnd::Cancelled);
    assert!(host.performed.lock().unwrap().is_empty());
}

#[test]
fn backend_errors_end_the_run() {
    let host = Arc::new(FakeHost {
        fail_open: true,
        ..FakeHost::default()
    });
    let h = start_task(host, task(false), notify(), opts());
    let (kinds, end) = collect(&h.events, |_| None);
    assert!(kinds.is_empty());
    assert_eq!(end, RunEnd::Failed("no backend".into()));
}

#[test]
fn skill_replays_with_the_same_confirmer() {
    let dir = std::env::temp_dir().join(format!("glide-gui-worker-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("note.yaml");
    std::fs::write(
        &path,
        "version: 1\nname: note\nparams:\n  text:\n    description: what to type\nsteps:\n  - intent: type it\n    action: { type: type, text: \"{{text}}\" }\n  - intent: submit\n    action: { type: key, combo: enter }\n",
    )
    .unwrap();
    let host = Arc::new(FakeHost::default());
    let mut args = std::collections::BTreeMap::new();
    args.insert("text".to_string(), "hello".to_string());
    let req = SkillRequest {
        path: path.clone(),
        args,
        dry_run: false,
        a11y: true,
    };
    let h = start_skill(host.clone(), req, notify(), opts());
    let (kinds, end) = collect(&h.events, |q| {
        assert!(q.contains("skill step: submit"), "{q}");
        Some(false)
    });
    assert!(kinds.contains(&"confirm".to_string()), "{kinds:?}");
    assert!(kinds.contains(&"hide".to_string()), "{kinds:?}");
    assert!(
        matches!(end, RunEnd::SkillFinished { ok: false, .. }),
        "{end:?}"
    );
    assert_eq!(
        host.performed.lock().unwrap().len(),
        1,
        "only the typing ran"
    );
    let needs = host.needs.lock().unwrap()[0];
    assert_eq!(needs.model, ModelNeed::None, "no screen steps: no model");
    assert!(!needs.screen && !needs.a11y);
    std::fs::remove_dir_all(&dir).unwrap();
}
