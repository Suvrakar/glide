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
            thought: format!("[mcp] {intent}"),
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
                let json = strip_invisible(&serde_json::to_string(&action).unwrap_or_default());
                let said = sanitize(intent, 200);
                let q = format!("{r}\n   action: {json}\n   requested by MCP client: {said}");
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
    use glide_capture::FakeCapturer;
    use glide_core::{Key, Point, Target};
    use glide_input::InputError;
    use glide_safety::ScriptedConfirmer;
    use std::sync::{Arc, Mutex};

    struct SharedDriver(Arc<Mutex<Vec<Action>>>);
    impl InputDriver for SharedDriver {
        fn perform(&mut self, a: &Action) -> Result<(), InputError> {
            self.0.lock().unwrap().push(a.clone());
            Ok(())
        }
    }

    struct SharedConfirmer(Arc<Mutex<ScriptedConfirmer>>);
    impl Confirmer for SharedConfirmer {
        fn confirm(&mut self, q: &str) -> bool {
            self.0.lock().unwrap().confirm(q)
        }
    }

    type Rig = (
        WorkerHandle,
        Arc<Mutex<Vec<Action>>>,
        Arc<Mutex<ScriptedConfirmer>>,
    );

    fn setup(answers: Vec<bool>, max_actions: u32) -> Rig {
        let rec = Arc::new(Mutex::new(Vec::new()));
        let conf = Arc::new(Mutex::new(ScriptedConfirmer::new(answers)));
        let (r, c) = (rec.clone(), conf.clone());
        let h = WorkerHandle::spawn(WorkerConfig { max_actions }, move || {
            Ok(Desktop {
                capturer: Box::new(FakeCapturer::solid(2560, 1440)),
                input: Box::new(SharedDriver(r)),
                policy: Policy::default(),
                confirmer: Box::new(SharedConfirmer(c)),
                audit: None,
            })
        })
        .unwrap();
        (h, rec, conf)
    }

    fn click(x: i32, y: i32) -> Action {
        Action::Click {
            target: Target::Point(Point { x, y }),
            button: Default::default(),
            count: 1,
        }
    }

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
}
