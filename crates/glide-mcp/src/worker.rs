use glide_capture::Capturer;
use glide_core::{Action, Target, MAX_WAIT_MS};
use glide_engine::{map_action, ShotMap};
use glide_input::InputDriver;
use glide_safety::{sanitize, strip_invisible, AuditEntry, AuditLog, Confirmer, Policy, Risk};
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

pub struct Shot {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

pub enum Job {
    Screenshot {
        max_side: u32,
        reply: Sender<Result<Shot, String>>,
    },
    Act {
        intent: String,
        action: Action,
        reply: Sender<Result<String, String>>,
    },
}

pub struct WorkerConfig {
    pub max_actions: u32,
}

pub struct Desktop {
    pub capturer: Box<dyn Capturer>,
    pub input: Box<dyn InputDriver>,
    pub policy: Policy,
    pub confirmer: Box<dyn Confirmer>,
    pub audit: Option<AuditLog>,
}

pub struct WorkerHandle {
    tx: Sender<Job>,
}

impl WorkerHandle {
    /// Spawns the worker thread; `make` runs on that thread.
    pub fn spawn<F>(cfg: WorkerConfig, make: F) -> std::io::Result<WorkerHandle>
    where
        F: FnOnce() -> Result<Desktop, String> + Send + 'static,
    {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("glide-desktop".into())
            .spawn(move || {
                let mut state = make().map(|d| Worker {
                    d,
                    cfg,
                    map: None,
                    executed: 0,
                    step: 0,
                });
                while let Ok(job) = rx.recv() {
                    match (&mut state, job) {
                        (Ok(w), Job::Screenshot { max_side, reply }) => {
                            let _ = reply.send(w.screenshot(max_side));
                        }
                        (
                            Ok(w),
                            Job::Act {
                                intent,
                                action,
                                reply,
                            },
                        ) => {
                            let _ = reply.send(w.act(&intent, action));
                        }
                        (Err(e), Job::Screenshot { reply, .. }) => {
                            let _ = reply.send(Err(e.clone()));
                        }
                        (Err(e), Job::Act { reply, .. }) => {
                            let _ = reply.send(Err(e.clone()));
                        }
                    }
                }
            })?;
        Ok(WorkerHandle { tx })
    }

    pub fn screenshot(&self, max_side: u32) -> Result<Shot, String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(Job::Screenshot { max_side, reply })
            .map_err(|_| GONE.to_string())?;
        rx.recv().map_err(|_| GONE.to_string())?
    }

    pub fn act(&self, intent: String, action: Action) -> Result<String, String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(Job::Act {
                intent,
                action,
                reply,
            })
            .map_err(|_| GONE.to_string())?;
        rx.recv().map_err(|_| GONE.to_string())?
    }
}

const GONE: &str = "desktop worker stopped";

struct Worker {
    d: Desktop,
    cfg: WorkerConfig,
    map: Option<ShotMap>,
    executed: u32,
    step: u32,
}

fn has_point(action: &Action) -> bool {
    let pt = |t: &Target| matches!(t, Target::Point(_));
    match action {
        Action::Click { target, .. } => pt(target),
        Action::Scroll { target, .. } => target.as_ref().is_some_and(pt),
        Action::Drag { from, to } => pt(from) || pt(to),
        _ => false,
    }
}

impl Worker {
    fn screenshot(&mut self, max_side: u32) -> Result<Shot, String> {
        // A failed capture must not leave a stale map behind.
        self.map = None;
        let screen = self
            .d
            .capturer
            .capture_primary()
            .map_err(|e| e.to_string())?;
        let shot = screen.frame.downscale_to_max(max_side);
        let map = match self.d.input.input_space() {
            Some((w, h)) => ShotMap::for_input_space(shot.width, shot.height, w, h),
            None => ShotMap::new(&screen, shot.width, shot.height),
        };
        let png = shot.to_png().map_err(|e| e.to_string())?;
        self.map = Some(map);
        Ok(Shot {
            png,
            width: shot.width,
            height: shot.height,
        })
    }

    fn audit(&mut self, intent: &str, action: &Action, risk: &str, decision: &str, result: &str) {
        self.step += 1;
        let entry = AuditEntry {
            step: self.step,
            thought: format!("[mcp] {}", sanitize(intent, 500)),
            action: Some(action.clone()),
            risk: risk.to_string(),
            decision: decision.to_string(),
            result: result.to_string(),
        };
        if let Some(log) = self.d.audit.as_mut() {
            if let Err(e) = log.record(&entry) {
                eprintln!("glide: audit log write failed: {e}");
            }
        }
    }

    fn act(&mut self, intent: &str, action: Action) -> Result<String, String> {
        if self.executed >= self.cfg.max_actions {
            self.audit(intent, &action, "", "error", "action limit reached");
            return Err("action limit reached".into());
        }
        if self.map.is_none() && has_point(&action) {
            self.audit(intent, &action, "", "error", "call screenshot first");
            return Err("call screenshot first".into());
        }
        if let Err(e) = action.validate() {
            let msg = format!("invalid action: {e}");
            self.audit(intent, &action, "", "error", &msg);
            return Err(msg);
        }
        let risk = self.d.policy.classify(intent, &action);
        let (label, decision) = match &risk {
            Risk::Safe => ("safe".to_string(), "allowed"),
            Risk::Confirm(r) => (format!("confirm: {r}"), "confirmed"),
            Risk::Deny(r) => (format!("deny: {r}"), "denied"),
        };
        match &risk {
            Risk::Safe => {}
            Risk::Deny(r) => {
                self.audit(intent, &action, &label, decision, "not executed");
                return Err(format!("denied: {r}"));
            }
            Risk::Confirm(r) => {
                // Intent first: the dialog truncates at 600 chars, so a long
                // action must never push the intent out of view.
                let said = sanitize(intent, 200);
                let json = strip_invisible(&serde_json::to_string(&action).unwrap_or_default());
                let json = sanitize(&json, 300);
                let q = format!("{r}\n   requested by MCP client: {said}\n   action: {json}");
                if !self.d.confirmer.confirm(&q) {
                    self.audit(intent, &action, &label, "declined", "not executed");
                    return Err("declined by user".into());
                }
            }
        }
        let outcome = match &action {
            Action::Wait { ms } => {
                std::thread::sleep(Duration::from_millis((*ms).min(MAX_WAIT_MS)));
                Ok(())
            }
            Action::Done { .. } => Ok(()),
            other => {
                // A point action implies a map (checked above); fall back to identity otherwise.
                let mapped = match &self.map {
                    Some(m) => map_action(other, m),
                    None => other.clone(),
                };
                self.d
                    .input
                    .perform(&mapped)
                    .map_err(|e| format!("input error: {e}"))
            }
        };
        if !matches!(action, Action::Done { .. }) {
            self.executed += 1;
        }
        match outcome {
            Ok(()) => {
                self.audit(intent, &action, &label, decision, "ok");
                Ok("ok".into())
            }
            Err(e) => {
                self.audit(intent, &action, &label, "error", &e);
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{click, setup, setup_with, FlakyCapturer};
    use glide_capture::FakeCapturer;
    use glide_core::Key;
    use std::cell::Cell;

    #[test]
    fn act_before_screenshot_errors() {
        let (h, rec, _) = setup(vec![], 10);
        let e = h.act("click".into(), click(1, 1)).unwrap_err();
        assert!(e.contains("screenshot first"), "{e}");
        assert!(rec.lock().unwrap().is_empty());
    }

    #[test]
    fn screenshot_then_click_maps_coordinates() {
        let (h, rec, _) = setup(vec![], 10);
        let s = h.screenshot(1280).unwrap();
        assert_eq!((s.width, s.height), (1280, 720));
        assert!(!s.png.is_empty());
        h.act("click the box".into(), click(640, 360)).unwrap();
        assert_eq!(rec.lock().unwrap().as_slice(), &[click(1280, 720)]);
    }

    #[test]
    fn risky_declined_not_executed() {
        let (h, rec, conf) = setup(vec![false], 10);
        h.screenshot(1280).unwrap();
        let e = h.act("click Send".into(), click(10, 10)).unwrap_err();
        assert_eq!(e, "declined by user");
        assert!(rec.lock().unwrap().is_empty());
        let asked = conf.lock().unwrap().asked.clone();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].contains("requested by MCP client: click Send"));
    }

    #[test]
    fn risky_confirmed_executed() {
        let (h, rec, _) = setup(vec![true], 10);
        h.screenshot(1280).unwrap();
        assert_eq!(h.act("click Send".into(), click(10, 10)).unwrap(), "ok");
        assert_eq!(rec.lock().unwrap().len(), 1);
    }

    #[test]
    fn enter_key_needs_confirmation() {
        let (h, rec, _) = setup(vec![], 10);
        let a = Action::Key {
            combo: vec![Key::Enter],
        };
        assert!(h.act("press enter".into(), a).is_err());
        assert!(rec.lock().unwrap().is_empty());
    }

    #[test]
    fn action_cap() {
        let (h, _, _) = setup(vec![], 1);
        h.screenshot(1280).unwrap();
        assert!(h.act("click".into(), click(1, 1)).is_ok());
        assert_eq!(
            h.act("click".into(), click(1, 1)).unwrap_err(),
            "action limit reached"
        );
    }

    #[test]
    fn make_failure_propagates() {
        let h = WorkerHandle::spawn(WorkerConfig { max_actions: 1 }, || Err("no display".into()))
            .unwrap();
        assert_eq!(h.screenshot(1280).err().unwrap(), "no display");
        assert_eq!(h.act("x".into(), click(1, 1)).unwrap_err(), "no display");
    }

    #[test]
    fn long_type_keeps_intent_in_question() {
        let (h, _, conf) = setup(vec![false], 10);
        let a = Action::Type {
            text: "x".repeat(2000),
        };
        // "send" in the intent forces a confirmation.
        let _ = h.act("type the message to send".into(), a);
        let asked = conf.lock().unwrap().asked.clone();
        assert_eq!(asked.len(), 1, "expected a confirmation");
        assert!(asked[0].contains("requested by MCP client"), "{}", asked[0]);
        assert!(asked[0].chars().count() < 600, "{}", asked[0].len());
        let r = asked[0].find("requested by MCP client").unwrap();
        let a = asked[0].find("action:").unwrap();
        assert!(r < a, "intent must come before the action");
    }

    #[test]
    fn failed_screenshot_clears_map() {
        let (h, rec, _) = setup_with(vec![], 10, || {
            Box::new(FlakyCapturer {
                inner: FakeCapturer::solid(2560, 1440),
                calls: Cell::new(0),
                fail_on: 2,
            })
        });
        h.screenshot(1280).unwrap();
        assert!(h.screenshot(1280).is_err());
        let e = h.act("click the box".into(), click(1, 1)).unwrap_err();
        assert_eq!(e, "call screenshot first");
        assert!(rec.lock().unwrap().is_empty());
    }

    #[test]
    fn audit_thought_is_sanitized_and_capped() {
        let dir = std::env::temp_dir().join(format!("glide-mcp-audit-{}", std::process::id()));
        let log = AuditLog::create(&dir).unwrap();
        let path = log.path().to_path_buf();
        let h = WorkerHandle::spawn(WorkerConfig { max_actions: 10 }, move || {
            Ok(Desktop {
                capturer: Box::new(FakeCapturer::solid(64, 64)),
                input: Box::new(crate::testkit::SharedDriver(Default::default())),
                policy: Policy::default(),
                confirmer: Box::new(glide_safety::ScriptedConfirmer::new(vec![])),
                audit: Some(log),
            })
        })
        .unwrap();
        let intent = format!("a\u{202e}b\n{}", "z".repeat(1000));
        h.act(intent, Action::Wait { ms: 0 }).unwrap();
        drop(h);
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        let thought = v["thought"].as_str().unwrap();
        assert!(thought.starts_with("[mcp] ab "), "{thought}");
        assert!(thought.chars().count() <= 6 + 500 + 1, "{}", thought.len());
    }
}
