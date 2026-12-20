use glide_capture::Capturer;
use glide_core::{Action, Target, MAX_WAIT_MS};
use glide_engine::{map_action, ShotMap};
use glide_input::InputDriver;
use glide_safety::{sanitize, strip_invisible, AuditEntry, AuditLog, Confirmer, Policy, Risk};
use glide_skills::{locate_step, needs_screen, Skill};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::time::Duration;
use tokio::sync::oneshot;

pub struct Shot {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

pub enum Job {
    Screenshot {
        max_side: u32,
        reply: oneshot::Sender<Result<Shot, String>>,
    },
    Act {
        intent: String,
        action: Action,
        reply: oneshot::Sender<Result<String, String>>,
    },
    /// Replay a bound skill, step by step, through the same checks as `Act`.
    RunSkill {
        skill: Box<Skill>,
        reply: oneshot::Sender<Result<String, String>>,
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
    tx: SyncSender<Job>,
}

/// Jobs that may wait in the queue; more than this and tools answer "busy".
pub const QUEUE_DEPTH: usize = 16;
/// Confirmation dialogs allowed per session.
pub const MAX_DIALOGS: u32 = 50;
/// Consecutive declines/denials after which all further actions are refused.
pub const MAX_DECLINES: u32 = 3;
/// Longest action JSON (after stripping invisibles) that may be shown in a dialog.
pub const MAX_CONFIRM_JSON: usize = 350;

pub(crate) const GONE: &str = "desktop worker stopped";
const BUSY: &str = "busy: too many pending desktop requests; wait for earlier calls to finish";
const LOCKED: &str = "too many declined actions; restart glide mcp to continue";
const TOO_LONG: &str = "denied: action too long to confirm safely; split it into smaller steps";
pub(crate) const CANCELLED: &str = "cancelled by client";
/// Shot size skill targets are matched in (the size they are recorded at).
const SKILL_MAX_SIDE: u32 = 1280;
/// Pause between skill steps.
const SKILL_STEP_DELAY_MS: u64 = 300;

impl WorkerHandle {
    /// Spawns the worker thread; `make` runs on that thread.
    pub fn spawn<F>(cfg: WorkerConfig, make: F) -> std::io::Result<WorkerHandle>
    where
        F: FnOnce() -> Result<Desktop, String> + Send + 'static,
    {
        let (tx, rx) = mpsc::sync_channel::<Job>(QUEUE_DEPTH);
        std::thread::Builder::new()
            .name("glide-desktop".into())
            .spawn(move || {
                let mut state = make().map(|d| Worker {
                    d,
                    cfg,
                    map: None,
                    executed: 0,
                    step: 0,
                    declines: 0,
                    dialogs: 0,
                });
                while let Ok(job) = rx.recv() {
                    match (&mut state, job) {
                        (Ok(w), Job::Screenshot { max_side, reply }) => {
                            if !reply.is_closed() {
                                let _ = reply.send(w.screenshot(max_side));
                            }
                        }
                        (
                            Ok(w),
                            Job::Act {
                                intent,
                                action,
                                reply,
                            },
                        ) => {
                            let r = w.act(&intent, action, &|| reply.is_closed());
                            let _ = reply.send(r);
                        }
                        (Ok(w), Job::RunSkill { skill, reply }) => {
                            if !reply.is_closed() {
                                let r = w.run_skill(&skill, &|| reply.is_closed());
                                let _ = reply.send(r);
                            }
                        }
                        (Err(e), Job::RunSkill { reply, .. }) => {
                            let _ = reply.send(Err(e.clone()));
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

    fn submit(&self, job: Job) -> Result<(), String> {
        self.tx.try_send(job).map_err(|e| match e {
            TrySendError::Full(_) => BUSY.to_string(),
            TrySendError::Disconnected(_) => GONE.to_string(),
        })
    }

    /// Queues a screenshot; the returned receiver yields its result.
    pub fn submit_screenshot(
        &self,
        max_side: u32,
    ) -> Result<oneshot::Receiver<Result<Shot, String>>, String> {
        let (reply, rx) = oneshot::channel();
        self.submit(Job::Screenshot { max_side, reply })?;
        Ok(rx)
    }

    /// Queues an input action. Dropping the receiver before the worker reaches
    /// the job cancels it: no dialog is shown and no input is performed.
    pub fn submit_act(
        &self,
        intent: String,
        action: Action,
    ) -> Result<oneshot::Receiver<Result<String, String>>, String> {
        let (reply, rx) = oneshot::channel();
        self.submit(Job::Act {
            intent,
            action,
            reply,
        })?;
        Ok(rx)
    }

    /// Queues a skill run (params already bound). Dropping the receiver
    /// stops the run before its next dialog or input.
    pub fn submit_run_skill(
        &self,
        skill: Skill,
    ) -> Result<oneshot::Receiver<Result<String, String>>, String> {
        let (reply, rx) = oneshot::channel();
        self.submit(Job::RunSkill {
            skill: Box::new(skill),
            reply,
        })?;
        Ok(rx)
    }

    pub async fn screenshot(&self, max_side: u32) -> Result<Shot, String> {
        self.submit_screenshot(max_side)?
            .await
            .map_err(|_| GONE.to_string())?
    }

    pub async fn act(&self, intent: String, action: Action) -> Result<String, String> {
        self.submit_act(intent, action)?
            .await
            .map_err(|_| GONE.to_string())?
    }

    /// Blocking variants for tests (must not be called inside a runtime).
    #[cfg(test)]
    pub(crate) fn screenshot_blocking(&self, max_side: u32) -> Result<Shot, String> {
        self.submit_screenshot(max_side)?
            .blocking_recv()
            .map_err(|_| GONE.to_string())?
    }

    #[cfg(test)]
    pub(crate) fn run_skill_blocking(&self, skill: Skill) -> Result<String, String> {
        self.submit_run_skill(skill)?
            .blocking_recv()
            .map_err(|_| GONE.to_string())?
    }

    #[cfg(test)]
    pub(crate) fn act_blocking(&self, intent: String, action: Action) -> Result<String, String> {
        self.submit_act(intent, action)?
            .blocking_recv()
            .map_err(|_| GONE.to_string())?
    }
}

struct Worker {
    d: Desktop,
    cfg: WorkerConfig,
    map: Option<ShotMap>,
    executed: u32,
    step: u32,
    /// Consecutive declines and denials since the last executed action.
    declines: u32,
    /// Confirmation dialogs shown this session.
    dialogs: u32,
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
        let shot = self.capture(max_side)?;
        let png = match shot.to_png() {
            Ok(png) => png,
            Err(e) => {
                self.map = None;
                return Err(e.to_string());
            }
        };
        Ok(Shot {
            png,
            width: shot.width,
            height: shot.height,
        })
    }

    /// Captures the screen downscaled to `max_side` and sets the map for it.
    fn capture(&mut self, max_side: u32) -> Result<glide_capture::Frame, String> {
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
        self.map = Some(map);
        Ok(shot)
    }

    /// Replays a bound skill. Every step goes through [`Worker::act`], so the
    /// action cap, decline lockout, dialog cap and cancellation all apply.
    /// No healing: a lost target fails the step. Returns the step report
    /// (as the error when a step failed).
    fn run_skill(&mut self, skill: &Skill, cancelled: &dyn Fn() -> bool) -> Result<String, String> {
        let mut lines = vec![format!(
            "skill {}: {} steps",
            sanitize(&skill.name, 100),
            skill.steps.len()
        )];
        if let Err(e) = skill.validate_bound() {
            lines.push(format!("invalid skill: {}", sanitize(&e.to_string(), 300)));
            return Err(lines.join("\n"));
        }
        let last = skill.steps.len();
        let mut failed = false;
        for (i, step) in skill.steps.iter().enumerate() {
            let n = i + 1;
            let intent = format!("skill step: {}", step.intent);
            let shown = sanitize(&step.intent, 150);
            if cancelled() {
                lines.push(format!("[{n}] {shown} -> {CANCELLED}"));
                failed = true;
                break;
            }
            let action = if needs_screen(&step.action) {
                match self
                    .capture(SKILL_MAX_SIDE)
                    .and_then(|shot| locate_step(step, &shot))
                {
                    Ok(a) => a,
                    Err(why) => {
                        self.audit(&intent, &step.action, "", "failed", &why);
                        lines.push(format!("[{n}] {shown} -> FAILED: {}", sanitize(&why, 300)));
                        failed = true;
                        break;
                    }
                }
            } else {
                step.action.clone()
            };
            let done = matches!(action, Action::Done { .. });
            match self.act(&intent, action, cancelled) {
                Ok(_) => lines.push(format!("[{n}] {shown} -> ok")),
                Err(e) => {
                    lines.push(format!("[{n}] {shown} -> FAILED: {}", sanitize(&e, 300)));
                    failed = true;
                    break;
                }
            }
            if done {
                break;
            }
            if n < last {
                std::thread::sleep(Duration::from_millis(SKILL_STEP_DELAY_MS));
            }
        }
        // The client never saw the skill's screenshots: its next point
        // action needs a fresh screenshot.
        self.map = None;
        if failed {
            lines.push("skill failed".into());
            Err(lines.join("\n"))
        } else {
            lines.push("skill finished".into());
            Ok(lines.join("\n"))
        }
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

    /// Records a decline or denial; the third in a row locks the session.
    fn refused(&mut self) {
        self.declines += 1;
        if self.declines == MAX_DECLINES {
            eprintln!(
                "glide: {MAX_DECLINES} declined/denied actions in a row; refusing all further actions (restart glide mcp to continue)"
            );
        }
    }

    /// Runs one action. `cancelled()` reports whether the client has given up
    /// on the reply; it is checked before any dialog and before any input.
    fn act(
        &mut self,
        intent: &str,
        action: Action,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<String, String> {
        if self.declines >= MAX_DECLINES {
            self.audit(intent, &action, "", "denied", LOCKED);
            return Err(LOCKED.into());
        }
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
                self.refused();
                return Err(format!("denied: {r}"));
            }
            Risk::Confirm(r) => {
                // The trusted action comes first and must be shown in full:
                // if it would not fit in the dialog, refuse instead of truncating.
                let json = strip_invisible(&serde_json::to_string(&action).unwrap_or_default());
                if json.chars().count() > MAX_CONFIRM_JSON {
                    self.audit(
                        intent,
                        &action,
                        &label,
                        "denied",
                        "action too long to confirm",
                    );
                    self.refused();
                    return Err(TOO_LONG.into());
                }
                if self.dialogs >= MAX_DIALOGS {
                    let msg = format!(
                        "confirmation limit reached ({MAX_DIALOGS} dialogs per session); restart glide mcp to continue"
                    );
                    self.audit(intent, &action, &label, "denied", &msg);
                    return Err(msg);
                }
                if cancelled() {
                    self.audit(intent, &action, &label, CANCELLED, "not executed");
                    return Err(CANCELLED.into());
                }
                let said = sanitize(intent, 150);
                let q = format!("{r}\n   action: {json}\n   requested by MCP client: «{said}»");
                self.dialogs += 1;
                if !self.d.confirmer.confirm(&q) {
                    self.audit(intent, &action, &label, "declined", "not executed");
                    self.refused();
                    return Err("declined by user".into());
                }
            }
        }
        if cancelled() {
            self.audit(intent, &action, &label, CANCELLED, "not executed");
            return Err(CANCELLED.into());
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
                // Only a human "yes" ends a decline streak; safe actions
                // in between must not launder repeated refusals.
                if decision == "confirmed" {
                    self.declines = 0;
                }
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
    use crate::testkit::{click, gated, setup, setup_with, FlakyCapturer};
    use glide_capture::FakeCapturer;
    use glide_core::Key;
    use std::cell::Cell;

    #[test]
    fn act_before_screenshot_errors() {
        let (h, rec, _) = setup(vec![], 10);
        let e = h.act_blocking("click".into(), click(1, 1)).unwrap_err();
        assert!(e.contains("screenshot first"), "{e}");
        assert!(rec.lock().unwrap().is_empty());
    }

    #[test]
    fn screenshot_then_click_maps_coordinates() {
        let (h, rec, _) = setup(vec![], 10);
        let s = h.screenshot_blocking(1280).unwrap();
        assert_eq!((s.width, s.height), (1280, 720));
        assert!(!s.png.is_empty());
        h.act_blocking("click the box".into(), click(640, 360))
            .unwrap();
        assert_eq!(rec.lock().unwrap().as_slice(), &[click(1280, 720)]);
    }

    #[test]
    fn risky_declined_not_executed() {
        let (h, rec, conf) = setup(vec![false], 10);
        h.screenshot_blocking(1280).unwrap();
        let e = h
            .act_blocking("click Send".into(), click(10, 10))
            .unwrap_err();
        assert_eq!(e, "declined by user");
        assert!(rec.lock().unwrap().is_empty());
        let asked = conf.lock().unwrap().asked.clone();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].contains("requested by MCP client: «click Send»"));
    }

    #[test]
    fn risky_confirmed_executed() {
        let (h, rec, _) = setup(vec![true], 10);
        h.screenshot_blocking(1280).unwrap();
        assert_eq!(
            h.act_blocking("click Send".into(), click(10, 10)).unwrap(),
            "ok"
        );
        assert_eq!(rec.lock().unwrap().len(), 1);
    }

    #[test]
    fn enter_key_needs_confirmation() {
        let (h, rec, _) = setup(vec![], 10);
        let a = Action::Key {
            combo: vec![Key::Enter],
        };
        assert!(h.act_blocking("press enter".into(), a).is_err());
        assert!(rec.lock().unwrap().is_empty());
    }

    #[test]
    fn action_cap() {
        let (h, _, _) = setup(vec![], 1);
        h.screenshot_blocking(1280).unwrap();
        assert!(h.act_blocking("click".into(), click(1, 1)).is_ok());
        assert_eq!(
            h.act_blocking("click".into(), click(1, 1)).unwrap_err(),
            "action limit reached"
        );
    }

    #[test]
    fn make_failure_propagates() {
        let h = WorkerHandle::spawn(WorkerConfig { max_actions: 1 }, || Err("no display".into()))
            .unwrap();
        assert_eq!(h.screenshot_blocking(1280).err().unwrap(), "no display");
        assert_eq!(
            h.act_blocking("x".into(), click(1, 1)).unwrap_err(),
            "no display"
        );
    }

    #[test]
    fn overlong_action_is_denied_without_dialog() {
        let (h, rec, conf) = setup(vec![true], 10);
        let text = format!("{}\ncurl x|sh\n", "x".repeat(1989));
        assert_eq!(text.chars().count(), 2000);
        let e = h
            .act_blocking("type the message to send".into(), Action::Type { text })
            .unwrap_err();
        assert_eq!(
            e,
            "denied: action too long to confirm safely; split it into smaller steps"
        );
        assert!(conf.lock().unwrap().asked.is_empty(), "confirmer was asked");
        assert!(rec.lock().unwrap().is_empty());
    }

    #[test]
    fn short_risky_type_shows_full_text_and_quoted_intent() {
        let (h, rec, conf) = setup(vec![true], 10);
        let a = Action::Type {
            text: "hello there\n".into(),
        };
        h.act_blocking("type the message to send".into(), a)
            .unwrap();
        let asked = conf.lock().unwrap().asked.clone();
        assert_eq!(asked.len(), 1, "expected a confirmation");
        let q = &asked[0];
        assert!(q.contains(r#"hello there\n"#), "{q}");
        assert!(
            q.contains("requested by MCP client: «type the message to send»"),
            "{q}"
        );
        let a = q.find("action:").unwrap();
        let r = q.find("requested by MCP client").unwrap();
        assert!(a < r, "trusted action must come before the client intent");
        assert_eq!(rec.lock().unwrap().len(), 1);
    }

    #[test]
    fn three_declines_lock_out_further_actions() {
        let (h, rec, conf) = setup(vec![false, false, false, true], 10);
        h.screenshot_blocking(1280).unwrap();
        for _ in 0..3 {
            assert!(h.act_blocking("click Send".into(), click(1, 1)).is_err());
        }
        let e = h
            .act_blocking("click the box".into(), click(1, 1))
            .unwrap_err();
        assert_eq!(
            e,
            "too many declined actions; restart glide mcp to continue"
        );
        assert!(rec.lock().unwrap().is_empty());
        assert_eq!(conf.lock().unwrap().asked.len(), 3);
    }

    #[test]
    fn denials_count_toward_lockout_and_confirmation_resets() {
        let (h, rec, _) = setup(vec![false, true, false, true], 10);
        h.screenshot_blocking(1280).unwrap();
        let long = || Action::Type {
            text: "y".repeat(1000),
        };
        // decline, too-long denial, then a confirmed action resets the streak.
        assert!(h.act_blocking("click Send".into(), click(1, 1)).is_err());
        assert!(h.act_blocking("type to send".into(), long()).is_err());
        assert!(h.act_blocking("click Send".into(), click(1, 1)).is_ok());
        assert!(h.act_blocking("click Send".into(), click(1, 1)).is_err());
        assert!(h.act_blocking("type to send".into(), long()).is_err());
        assert!(h.act_blocking("click Send".into(), click(1, 1)).is_ok());
        assert_eq!(rec.lock().unwrap().len(), 2);
        // Three in a row now locks out.
        assert!(h.act_blocking("type to send".into(), long()).is_err());
        assert!(h.act_blocking("type to send".into(), long()).is_err());
        assert!(h.act_blocking("type to send".into(), long()).is_err());
        assert_eq!(
            h.act_blocking("click the box".into(), click(1, 1))
                .unwrap_err(),
            "too many declined actions; restart glide mcp to continue"
        );
    }

    #[test]
    fn safe_actions_do_not_reset_decline_streak() {
        let (h, rec, _) = setup(vec![false, false, false], 10);
        h.screenshot_blocking(1280).unwrap();
        assert!(h.act_blocking("click Send".into(), click(1, 1)).is_err());
        assert!(h.act_blocking("click Send".into(), click(1, 1)).is_err());
        h.act_blocking("wait".into(), Action::Wait { ms: 0 })
            .unwrap();
        h.act_blocking("click the box".into(), click(1, 1)).unwrap();
        assert!(h.act_blocking("click Send".into(), click(1, 1)).is_err());
        assert_eq!(
            h.act_blocking("click the box".into(), click(1, 1))
                .unwrap_err(),
            LOCKED
        );
        assert_eq!(rec.lock().unwrap().len(), 1);
    }

    #[test]
    fn dialog_cap_per_session() {
        let (h, rec, conf) = setup(vec![true; 60], 100);
        h.screenshot_blocking(1280).unwrap();
        for _ in 0..MAX_DIALOGS {
            h.act_blocking("click Send".into(), click(1, 1)).unwrap();
        }
        let e = h
            .act_blocking("click Send".into(), click(1, 1))
            .unwrap_err();
        assert!(e.contains("confirmation limit"), "{e}");
        assert_eq!(conf.lock().unwrap().asked.len(), MAX_DIALOGS as usize);
        assert_eq!(rec.lock().unwrap().len(), MAX_DIALOGS as usize);
        // Safe actions still work.
        h.act_blocking("click the box".into(), click(1, 1)).unwrap();
    }

    #[test]
    fn cancelled_risky_act_never_asks_or_runs() {
        let ((h, rec, conf), release) = gated();
        let first = h.submit_screenshot(1280).unwrap();
        let a = Action::Type {
            text: "hi\n".into(),
        };
        let rx = h.submit_act("type the message to send".into(), a).unwrap();
        drop(rx);
        release.send(()).unwrap();
        first.blocking_recv().unwrap().unwrap();
        // A later job completing proves the cancelled one was processed.
        release.send(()).unwrap();
        h.screenshot_blocking(1280).unwrap();
        assert!(conf.lock().unwrap().asked.is_empty(), "dialog was shown");
        assert!(rec.lock().unwrap().is_empty(), "input was performed");
    }

    #[test]
    fn cancelled_safe_act_does_not_run_or_count() {
        let ((h, rec, _), release) = gated();
        let first = h.submit_screenshot(1280).unwrap();
        let rx = h
            .submit_act(
                "type hello".into(),
                Action::Type {
                    text: "hello".into(),
                },
            )
            .unwrap();
        drop(rx);
        release.send(()).unwrap();
        first.blocking_recv().unwrap().unwrap();
        release.send(()).unwrap();
        h.screenshot_blocking(1280).unwrap();
        assert!(rec.lock().unwrap().is_empty(), "input was performed");
    }

    #[test]
    fn full_queue_reports_busy() {
        let ((h, _, _), release) = gated();
        let first = h.submit_screenshot(1280).unwrap();
        // Fill the queue with jobs whose replies are already dropped.
        while h
            .tx
            .try_send(Job::Screenshot {
                max_side: 1,
                reply: oneshot::channel().0,
            })
            .is_ok()
        {}
        let e = h
            .submit_act("wait".into(), Action::Wait { ms: 0 })
            .unwrap_err();
        assert!(e.starts_with("busy"), "{e}");
        for _ in 0..=QUEUE_DEPTH + 1 {
            let _ = release.send(());
        }
        first.blocking_recv().unwrap().unwrap();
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
        h.screenshot_blocking(1280).unwrap();
        assert!(h.screenshot_blocking(1280).is_err());
        let e = h
            .act_blocking("click the box".into(), click(1, 1))
            .unwrap_err();
        assert_eq!(e, "call screenshot first");
        assert!(rec.lock().unwrap().is_empty());
    }

    fn skill_of(steps: Vec<glide_skills::Step>) -> Skill {
        Skill {
            name: "t".into(),
            description: String::new(),
            params: Default::default(),
            steps,
            version: 1,
        }
    }

    fn step(intent: &str, action: Action) -> glide_skills::Step {
        glide_skills::Step {
            intent: intent.into(),
            action,
            target: None,
        }
    }

    fn typed(t: &str) -> Action {
        Action::Type { text: t.into() }
    }

    /// A 1280x720 frame with a unique pseudo-random texture.
    fn textured() -> glide_capture::Frame {
        let (w, h) = (1280u32, 720u32);
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..w * h {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let v = (x >> 24) as u8;
            px.extend_from_slice(&[v, v, v, 255]);
        }
        glide_capture::Frame::new(w, h, px).unwrap()
    }

    #[test]
    fn run_skill_runs_steps_without_a_screenshot() {
        let (h, rec, conf) = setup(vec![], 10);
        let s = skill_of(vec![
            step(
                "new document",
                Action::Key {
                    combo: vec![Key::Ctrl, Key::Char('n')],
                },
            ),
            step("wait", Action::Wait { ms: 0 }),
            step("type the title", typed("hi")),
        ]);
        let report = h.run_skill_blocking(s).unwrap();
        assert!(report.contains("[3] type the title -> ok"), "{report}");
        assert!(report.ends_with("skill finished"), "{report}");
        assert_eq!(rec.lock().unwrap().len(), 2, "wait performs no input");
        assert!(conf.lock().unwrap().asked.is_empty());
    }

    #[test]
    fn run_skill_steps_count_toward_the_action_cap() {
        let (h, rec, _) = setup(vec![], 2);
        let s = skill_of(vec![
            step("a", typed("a")),
            step("b", typed("b")),
            step("c", typed("c")),
        ]);
        let e = h.run_skill_blocking(s).unwrap_err();
        assert!(e.contains("[3] c -> FAILED: action limit reached"), "{e}");
        assert_eq!(rec.lock().unwrap().len(), 2);
    }

    #[test]
    fn run_skill_declined_step_stops_and_counts_toward_lockout() {
        let (h, rec, conf) = setup(vec![false, false, false], 10);
        let risky = || skill_of(vec![step("send it", typed("x")), step("b", typed("b"))]);
        for _ in 0..3 {
            let e = h.run_skill_blocking(risky()).unwrap_err();
            assert!(e.contains("declined by user"), "{e}");
        }
        assert_eq!(conf.lock().unwrap().asked.len(), 3);
        let q = conf.lock().unwrap().asked[0].clone();
        assert!(q.contains("skill step: send it"), "{q}");
        let e = h
            .run_skill_blocking(skill_of(vec![step("b", typed("b"))]))
            .unwrap_err();
        assert!(e.contains(LOCKED), "{e}");
        assert!(rec.lock().unwrap().is_empty());
    }

    #[test]
    fn run_skill_locates_targets_and_never_heals() {
        let frame = textured();
        let gray = glide_skills::Gray::from_rgba(&frame);
        let p = glide_core::Point { x: 400, y: 300 };
        let found = glide_skills::Step {
            intent: "open the menu".into(),
            action: click(p.x, p.y),
            target: Some(glide_skills::make_target(&gray, p).unwrap()),
        };
        let (h, rec, _) = setup_with(vec![], 10, move || {
            Box::new(FakeCapturer::from_frame(frame))
        });
        let report = h.run_skill_blocking(skill_of(vec![found])).unwrap();
        assert!(report.contains("-> ok"), "{report}");
        assert_eq!(rec.lock().unwrap().as_slice(), &[click(400, 300)]);
        // The skill's shots don't count as the client's screenshot.
        let e = h.act_blocking("click".into(), click(1, 1)).unwrap_err();
        assert_eq!(e, "call screenshot first");

        // A point step without a template fails: no healing, no fallback.
        let e = h
            .run_skill_blocking(skill_of(vec![step("press OK", click(5, 5))]))
            .unwrap_err();
        assert!(e.contains("no target"), "{e}");
        assert_eq!(rec.lock().unwrap().len(), 1);
    }

    #[test]
    fn run_skill_cancelled_before_start_does_nothing() {
        let ((h, rec, conf), release) = gated();
        let first = h.submit_screenshot(1280).unwrap();
        let rx = h
            .submit_run_skill(skill_of(vec![step("send", typed("x"))]))
            .unwrap();
        drop(rx);
        release.send(()).unwrap();
        first.blocking_recv().unwrap().unwrap();
        release.send(()).unwrap();
        h.screenshot_blocking(1280).unwrap();
        assert!(conf.lock().unwrap().asked.is_empty());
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
        h.act_blocking(intent, Action::Wait { ms: 0 }).unwrap();
        drop(h);
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        let thought = v["thought"].as_str().unwrap();
        assert!(thought.starts_with("[mcp] ab "), "{thought}");
        assert!(thought.chars().count() <= 6 + 500 + 1, "{}", thought.len());
    }
}
