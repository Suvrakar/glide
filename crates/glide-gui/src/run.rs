//! Runs (a task or a skill) on a background thread, and the UI-side state
//! machine that follows them through [`RunEvent`]s.
use crate::confirm::{ConfirmRequest, GuiConfirmer};
use crate::host::{Host, ModelNeed, RunNeeds};
use glide_capture::Frame;
use glide_core::{Action, Target};
use glide_engine::{Agent, AgentOptions, Outcome, StepRecord};
use glide_safety::sanitize;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Wakes the UI (in the app: `egui::Context::request_repaint`).
pub type Notify = Arc<dyn Fn() + Send + Sync>;

/// Added to every task, so the model ignores the app's own window if it sees it.
pub const WINDOW_NOTE: &str = "The Glide window is not part of the task.";

/// The task text sent to the model.
pub fn task_with_note(task: &str) -> String {
    format!("{}\n({WINDOW_NOTE})", task.trim())
}

/// Step limit: an explicit value wins; a dry run defaults to 1 (like `glide do`).
pub fn effective_max_steps(dry_run: bool, custom: Option<u32>, configured: u32) -> u32 {
    match custom {
        Some(n) => n.max(1),
        None if dry_run => 1,
        None => configured.max(1),
    }
}

/// One step as the app shows it. All text is sanitized.
#[derive(Debug, Clone)]
pub struct StepView {
    pub step: u32,
    pub thought: String,
    pub action: String,
    pub decision: String,
    pub result: String,
    /// The screenshot the decision was made on (point actions only).
    pub shot: Option<Arc<Frame>>,
    /// The target point, in the shot's pixels.
    pub point: Option<(i32, i32)>,
}

/// The point an action aims at, if it has one.
pub fn action_point(a: &Action) -> Option<(i32, i32)> {
    let p = match a {
        Action::Click {
            target: Target::Point(p),
            ..
        }
        | Action::Scroll {
            target: Some(Target::Point(p)),
            ..
        }
        | Action::Drag {
            from: Target::Point(p),
            ..
        } => p,
        _ => return None,
    };
    Some((p.x, p.y))
}

impl StepView {
    pub fn from_record(r: &StepRecord) -> StepView {
        let json = serde_json::to_string(&r.action).unwrap_or_default();
        StepView {
            step: r.step,
            thought: sanitize(&r.thought, 300),
            action: sanitize(&json, 500),
            decision: sanitize(&r.decision, 200),
            result: sanitize(&r.result, 300),
            point: r
                .shot
                .as_ref()
                .and(r.shot_action.as_ref())
                .and_then(action_point),
            shot: r.shot.clone(),
        }
    }

    pub fn from_replay(
        n: usize,
        step: &glide_skills::Step,
        outcome: &glide_skills::StepOutcome,
    ) -> StepView {
        use glide_skills::StepOutcome;
        let json = serde_json::to_string(&step.action).unwrap_or_default();
        let (decision, result) = match outcome {
            StepOutcome::Executed => ("ran", "ok".to_string()),
            StepOutcome::Healed { from, to } => (
                "ran",
                format!(
                    "ok, healed: target moved from ({}, {}) to ({}, {})",
                    from[0], from[1], to[0], to[1]
                ),
            ),
            StepOutcome::Skipped(why) => ("skipped", sanitize(why, 300)),
            StepOutcome::Failed(why) => ("failed", sanitize(why, 300)),
        };
        StepView {
            step: u32::try_from(n).unwrap_or(u32::MAX),
            thought: sanitize(&step.intent, 300),
            action: sanitize(&json, 500),
            decision: decision.into(),
            result,
            shot: None,
            point: None,
        }
    }
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunEnd {
    /// The task is done; the model's (sanitized) summary.
    Done(String),
    MaxSteps,
    Cancelled,
    /// A skill replay ended: did every step run?
    SkillFinished {
        ok: bool,
        steps: usize,
    },
    Failed(String),
}

impl RunEnd {
    pub fn message(&self) -> String {
        match self {
            RunEnd::Done(s) => format!("Done: {s}"),
            RunEnd::MaxSteps => "Stopped after the step limit without finishing.".into(),
            RunEnd::Cancelled => "Stopped.".into(),
            RunEnd::SkillFinished { ok: true, steps } => {
                format!("Skill finished ({steps} steps).")
            }
            RunEnd::SkillFinished { ok: false, .. } => "Skill failed.".into(),
            RunEnd::Failed(e) => format!("Error: {e}"),
        }
    }
}

/// Worker → UI messages.
#[derive(Debug)]
pub enum RunEvent {
    /// The backends and model are open.
    Started {
        label: String,
        notes: Vec<String>,
    },
    /// Minimize the window: the run is about to act on the desktop.
    Hide,
    Step(StepView),
    /// A risky step waits for a human answer.
    Confirm(ConfirmRequest),
    Finished(RunEnd),
}

/// What the UI should do with its window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCmd {
    Minimize,
    /// Restore and focus.
    Restore,
}

/// A started run, owned by the UI.
pub struct RunHandle {
    pub cancel: Arc<AtomicBool>,
    pub events: Receiver<RunEvent>,
    /// The window is minimized while it acts (not for dry runs).
    pub hide: bool,
}

/// Where the UI is with a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Running,
    Confirming,
    Stopping,
    Finished,
}

/// A screenshot the AI saw and the point it aimed at (shot pixels).
pub type Shot = (Arc<Frame>, Option<(i32, i32)>);

/// The UI's view of the current (or last) run.
pub struct RunState {
    pub phase: Phase,
    pub label: String,
    pub notes: Vec<String>,
    pub steps: Vec<StepView>,
    /// The latest screenshot with a target, and that target.
    pub latest_shot: Option<Shot>,
    pub end: Option<RunEnd>,
    pending: Option<(ConfirmRequest, Instant)>,
    handle: Option<RunHandle>,
    hidden: bool,
}

impl Default for RunState {
    fn default() -> Self {
        RunState {
            phase: Phase::Idle,
            label: String::new(),
            notes: Vec::new(),
            steps: Vec::new(),
            latest_shot: None,
            end: None,
            pending: None,
            handle: None,
            hidden: false,
        }
    }
}

impl RunState {
    pub fn is_active(&self) -> bool {
        matches!(
            self.phase,
            Phase::Running | Phase::Confirming | Phase::Stopping
        )
    }

    /// Takes over a started run; refused while another one is active.
    pub fn begin(&mut self, handle: RunHandle) -> Result<(), RunHandle> {
        if self.is_active() {
            return Err(handle);
        }
        *self = RunState {
            phase: Phase::Running,
            handle: Some(handle),
            ..RunState::default()
        };
        Ok(())
    }

    /// The pending question and when it arrived.
    pub fn pending(&self) -> Option<(&str, Instant)> {
        self.pending
            .as_ref()
            .map(|(r, at)| (r.question.as_str(), *at))
    }

    /// Stop: sets the cancel flag and denies a pending question.
    pub fn stop(&mut self) {
        if !self.is_active() {
            return;
        }
        if let Some(h) = &self.handle {
            h.cancel.store(true, Ordering::SeqCst);
        }
        if let Some((req, _)) = self.pending.take() {
            req.answer(false);
        }
        self.phase = Phase::Stopping;
    }

    /// The human's answer to the pending question.
    pub fn answer(&mut self, allow: bool) -> Option<WindowCmd> {
        let (req, _) = self.pending.take()?;
        req.answer(allow);
        if self.phase == Phase::Confirming {
            self.phase = Phase::Running;
        }
        self.hide_cmd()
    }

    fn hide_cmd(&mut self) -> Option<WindowCmd> {
        let hide = self.handle.as_ref().is_some_and(|h| h.hide);
        (hide && self.phase == Phase::Running).then(|| {
            self.hidden = true;
            WindowCmd::Minimize
        })
    }

    /// Applies one event.
    pub fn apply(&mut self, ev: RunEvent) -> Option<WindowCmd> {
        if !self.is_active() {
            // Late events (e.g. after the window gave up on a run) are ignored;
            // a late question is denied.
            if let RunEvent::Confirm(req) = ev {
                req.answer(false);
            }
            return None;
        }
        match ev {
            RunEvent::Started { label, notes } => {
                self.label = label;
                self.notes = notes;
                None
            }
            RunEvent::Hide => self.hide_cmd(),
            RunEvent::Step(s) => {
                if let Some(shot) = &s.shot {
                    self.latest_shot = Some((shot.clone(), s.point));
                }
                self.steps.push(s);
                None
            }
            RunEvent::Confirm(req) => {
                if self.phase == Phase::Stopping {
                    req.answer(false);
                    return None;
                }
                if let Some((old, _)) = self.pending.replace((req, Instant::now())) {
                    old.answer(false);
                }
                self.phase = Phase::Confirming;
                self.hidden = false;
                Some(WindowCmd::Restore)
            }
            RunEvent::Finished(end) => self.finish(end),
        }
    }

    fn finish(&mut self, end: RunEnd) -> Option<WindowCmd> {
        if let Some((req, _)) = self.pending.take() {
            req.answer(false);
        }
        self.end = Some(end);
        self.phase = Phase::Finished;
        self.handle = None;
        std::mem::take(&mut self.hidden).then_some(WindowCmd::Restore)
    }

    /// Drains the worker's events; returns window commands in order.
    pub fn poll(&mut self) -> Vec<WindowCmd> {
        let mut cmds = Vec::new();
        while let Some(h) = &self.handle {
            match h.events.try_recv() {
                Ok(ev) => cmds.extend(self.apply(ev)),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let end = if self.phase == Phase::Stopping {
                        RunEnd::Cancelled
                    } else {
                        RunEnd::Failed("the run stopped unexpectedly".into())
                    };
                    cmds.extend(self.finish(end));
                    break;
                }
            }
        }
        cmds
    }
}

/// Timing of the self-hiding window.
#[derive(Debug, Clone, Copy)]
pub struct WorkerOptions {
    /// Wait after asking the window to minimize, before the screen is used.
    pub settle: Duration,
}

impl Default for WorkerOptions {
    fn default() -> Self {
        WorkerOptions {
            settle: Duration::from_millis(600),
        }
    }
}

/// A task for the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRequest {
    pub task: String,
    pub dry_run: bool,
    pub max_steps: u32,
    pub a11y: bool,
}

/// A skill replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillRequest {
    pub path: PathBuf,
    pub args: BTreeMap<String, String>,
    pub dry_run: bool,
    pub a11y: bool,
}

struct Worker {
    tx: Sender<RunEvent>,
    notify: Notify,
    cancel: Arc<AtomicBool>,
    opts: WorkerOptions,
}

impl Worker {
    fn send(&self, ev: RunEvent) {
        let _ = self.tx.send(ev);
        (self.notify)();
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// Minimizes the window and waits for it to go away.
    fn hide(&self) {
        self.send(RunEvent::Hide);
        let end = Instant::now() + self.opts.settle;
        while Instant::now() < end && !self.cancelled() {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn confirmer(&self, hide: bool) -> GuiConfirmer {
        GuiConfirmer::new(
            self.tx.clone(),
            self.notify.clone(),
            self.cancel.clone(),
            hide,
            self.opts.settle,
        )
    }
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("starting the run: {e}"))
}

fn spawn(
    notify: Notify,
    opts: WorkerOptions,
    hide: bool,
    body: impl FnOnce(&Worker) -> RunEnd + Send + 'static,
) -> RunHandle {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let w = Worker {
        tx,
        notify,
        cancel: cancel.clone(),
        opts,
    };
    std::thread::Builder::new()
        .name("glide-run".into())
        .spawn(move || {
            let end = body(&w);
            w.send(RunEvent::Finished(end));
        })
        .expect("spawning the run thread");
    RunHandle {
        cancel,
        events: rx,
        hide,
    }
}

/// Starts the agent on a task. Like `glide do`, but answered in the app.
pub fn start_task(
    host: Arc<dyn Host>,
    req: TaskRequest,
    notify: Notify,
    opts: WorkerOptions,
) -> RunHandle {
    let hide = !req.dry_run;
    spawn(notify, opts, hide, move |w| {
        run_task(host.as_ref(), &req, w)
    })
}

fn run_task(host: &dyn Host, req: &TaskRequest, w: &Worker) -> RunEnd {
    let needs = RunNeeds {
        dry_run: req.dry_run,
        screen: true,
        model: ModelNeed::Required,
        a11y: req.a11y,
    };
    let mut kit = match host.open_run(&needs) {
        Ok(k) => k,
        Err(e) => return RunEnd::Failed(sanitize(&e, 1000)),
    };
    let Some(model) = kit.model.take() else {
        return RunEnd::Failed("no model is configured".into());
    };
    w.send(RunEvent::Started {
        label: kit.label.clone(),
        notes: kit.notes.clone(),
    });
    let hide = !req.dry_run;
    if hide {
        w.hide();
    }
    if w.cancelled() {
        return RunEnd::Cancelled;
    }
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return RunEnd::Failed(e),
    };
    let mut confirmer = w.confirmer(hide);
    let mut on_step = |r: &StepRecord| w.send(RunEvent::Step(StepView::from_record(r)));
    let task = task_with_note(&req.task);
    let mut agent = Agent {
        capturer: kit.capturer.as_ref(),
        input: kit.input.as_mut(),
        model: model.as_ref(),
        policy: &kit.policy,
        confirmer: &mut confirmer,
        audit: kit.audit.as_mut(),
        cancel: w.cancel.clone(),
        options: AgentOptions {
            max_steps: req.max_steps.max(1),
            keep_shots: true,
            wayland_session: kit.wayland_session,
            ..AgentOptions::default()
        },
        on_step: &mut on_step,
        a11y: kit.a11y.as_deref(),
    };
    match rt.block_on(agent.run(&task)) {
        Ok(Outcome::Done(summary)) => RunEnd::Done(sanitize(&summary, 2000)),
        Ok(Outcome::MaxSteps) => RunEnd::MaxSteps,
        Ok(Outcome::Cancelled) => RunEnd::Cancelled,
        Err(e) => RunEnd::Failed(sanitize(&e.to_string(), 1000)),
    }
}

/// Replays a skill file with the existing `Replayer` (same policy,
/// confirmations and audit log as `glide run`).
pub fn start_skill(
    host: Arc<dyn Host>,
    req: SkillRequest,
    notify: Notify,
    opts: WorkerOptions,
) -> RunHandle {
    let hide = !req.dry_run;
    spawn(notify, opts, hide, move |w| {
        run_skill(host.as_ref(), &req, w)
    })
}

fn run_skill(host: &dyn Host, req: &SkillRequest, w: &Worker) -> RunEnd {
    use glide_skills::{needs_screen, ReplayOptions, Replayer, Step, StepOutcome};
    let skill = match glide_skills::load(&req.path).and_then(|t| t.bind(&req.args)) {
        Ok(s) => s,
        Err(e) => return RunEnd::Failed(sanitize(&e.to_string(), 1000)),
    };
    let screen = skill.steps.iter().any(|s| needs_screen(&s.action));
    let needs = RunNeeds {
        dry_run: req.dry_run,
        screen,
        model: if screen {
            ModelNeed::Optional
        } else {
            ModelNeed::None
        },
        a11y: req.a11y && screen,
    };
    let mut kit = match host.open_run(&needs) {
        Ok(k) => k,
        Err(e) => return RunEnd::Failed(sanitize(&e, 1000)),
    };
    let model = kit.model.take();
    w.send(RunEvent::Started {
        label: format!(
            "skill {} ({} steps)",
            sanitize(&skill.name, 100),
            skill.steps.len()
        ),
        notes: kit.notes.clone(),
    });
    let hide = !req.dry_run;
    if hide {
        w.hide();
    }
    if w.cancelled() {
        return RunEnd::Cancelled;
    }
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return RunEnd::Failed(e),
    };
    let mut confirmer = w.confirmer(hide);
    let mut on_step = |n: usize, step: &Step, outcome: &StepOutcome| {
        w.send(RunEvent::Step(StepView::from_replay(n, step, outcome)))
    };
    let result = rt.block_on(
        Replayer {
            capturer: kit.capturer.as_ref(),
            input: kit.input.as_mut(),
            model: model.as_deref(),
            policy: &kit.policy,
            confirmer: &mut confirmer,
            audit: kit.audit.as_mut(),
            cancel: w.cancel.clone(),
            options: ReplayOptions {
                heal: model.is_some(),
                wayland_session: kit.wayland_session,
                ..ReplayOptions::default()
            },
            on_step: &mut on_step,
            a11y: kit.a11y.as_deref(),
        }
        .run(&skill),
    );
    match result {
        Ok(_) if w.cancelled() => RunEnd::Cancelled,
        Ok(report) => RunEnd::SkillFinished {
            ok: report.succeeded(),
            steps: report.steps.len(),
        },
        Err(e) => RunEnd::Failed(sanitize(&e.to_string(), 1000)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_core::{MouseButton, Point};

    fn handle(hide: bool) -> (RunHandle, Sender<RunEvent>) {
        let (tx, rx) = channel();
        (
            RunHandle {
                cancel: Arc::new(AtomicBool::new(false)),
                events: rx,
                hide,
            },
            tx,
        )
    }

    fn step(n: u32) -> StepView {
        StepView {
            step: n,
            thought: "t".into(),
            action: "{}".into(),
            decision: "allowed".into(),
            result: "ok".into(),
            shot: None,
            point: None,
        }
    }

    #[test]
    fn max_steps_and_note() {
        assert_eq!(effective_max_steps(true, None, 30), 1);
        assert_eq!(effective_max_steps(false, None, 30), 30);
        assert_eq!(effective_max_steps(true, Some(5), 30), 5);
        assert_eq!(effective_max_steps(false, Some(0), 30), 1);
        assert_eq!(
            task_with_note("  open the calculator \n"),
            "open the calculator\n(The Glide window is not part of the task.)"
        );
    }

    #[test]
    fn state_machine_happy_path_with_hiding() {
        let mut s = RunState::default();
        assert_eq!(s.phase, Phase::Idle);
        let (h, tx) = handle(true);
        assert!(s.begin(h).is_ok());
        assert_eq!(s.phase, Phase::Running);
        tx.send(RunEvent::Started {
            label: "Gemini / m".into(),
            notes: vec![],
        })
        .unwrap();
        tx.send(RunEvent::Hide).unwrap();
        tx.send(RunEvent::Step(step(1))).unwrap();
        assert_eq!(s.poll(), vec![WindowCmd::Minimize]);
        assert_eq!(s.label, "Gemini / m");
        assert_eq!(s.steps.len(), 1);

        let (req, answer) = ConfirmRequest::new("risky".into());
        tx.send(RunEvent::Confirm(req)).unwrap();
        assert_eq!(s.poll(), vec![WindowCmd::Restore]);
        assert_eq!(s.phase, Phase::Confirming);
        assert_eq!(s.pending().unwrap().0, "risky");
        assert_eq!(s.answer(true), Some(WindowCmd::Minimize));
        assert!(answer.recv().unwrap());
        assert_eq!(s.phase, Phase::Running);
        assert_eq!(s.answer(true), None, "nothing pending");

        tx.send(RunEvent::Finished(RunEnd::Done("ok".into())))
            .unwrap();
        assert_eq!(s.poll(), vec![WindowCmd::Restore]);
        assert_eq!(s.phase, Phase::Finished);
        assert_eq!(s.end, Some(RunEnd::Done("ok".into())));
    }

    #[test]
    fn dry_runs_never_hide() {
        let mut s = RunState::default();
        let (h, tx) = handle(false);
        s.begin(h).ok().unwrap();
        tx.send(RunEvent::Hide).unwrap();
        let (req, _a) = ConfirmRequest::new("q".into());
        tx.send(RunEvent::Confirm(req)).unwrap();
        assert_eq!(s.poll(), vec![WindowCmd::Restore]);
        assert_eq!(s.answer(false), None);
        tx.send(RunEvent::Finished(RunEnd::MaxSteps)).unwrap();
        assert_eq!(s.poll(), vec![], "never minimized, so nothing to restore");
    }

    #[test]
    fn cannot_start_twice() {
        let mut s = RunState::default();
        s.begin(handle(false).0).ok().unwrap();
        assert!(s.begin(handle(false).0).is_err());
    }

    #[test]
    fn stop_while_confirming_denies_and_sets_cancel() {
        let mut s = RunState::default();
        let (h, tx) = handle(true);
        let cancel = h.cancel.clone();
        s.begin(h).ok().unwrap();
        let (req, answer) = ConfirmRequest::new("q".into());
        tx.send(RunEvent::Confirm(req)).unwrap();
        s.poll();
        s.stop();
        assert!(cancel.load(Ordering::SeqCst));
        assert_eq!(s.phase, Phase::Stopping);
        assert!(!answer.recv().unwrap());
        // A question arriving while stopping is denied right away.
        let (req, answer) = ConfirmRequest::new("q2".into());
        tx.send(RunEvent::Confirm(req)).unwrap();
        assert_eq!(s.poll(), vec![]);
        assert!(!answer.recv().unwrap());
        drop(tx);
        s.poll();
        assert_eq!(s.end, Some(RunEnd::Cancelled));
    }

    #[test]
    fn worker_vanishing_is_an_error_and_late_events_are_ignored() {
        let mut s = RunState::default();
        let (h, tx) = handle(false);
        s.begin(h).ok().unwrap();
        drop(tx);
        s.poll();
        assert!(matches!(s.end, Some(RunEnd::Failed(_))));
        let (req, answer) = ConfirmRequest::new("late".into());
        assert_eq!(s.apply(RunEvent::Confirm(req)), None);
        assert!(!answer.recv().unwrap());
    }

    #[test]
    fn finishing_denies_a_pending_question() {
        let mut s = RunState::default();
        let (h, tx) = handle(false);
        s.begin(h).ok().unwrap();
        let (req, answer) = ConfirmRequest::new("q".into());
        tx.send(RunEvent::Confirm(req)).unwrap();
        tx.send(RunEvent::Finished(RunEnd::Cancelled)).unwrap();
        s.poll();
        assert!(!answer.recv().unwrap());
        assert!(s.pending().is_none());
    }

    #[test]
    fn step_view_sanitizes_and_finds_the_point() {
        let frame = Arc::new(Frame::new(2, 2, vec![0; 16]).unwrap());
        let action = Action::Click {
            target: Target::Point(Point { x: 5, y: 6 }),
            button: MouseButton::Left,
            count: 1,
        };
        let mut r = StepRecord::new(
            3,
            "click \u{202E}it\n".into(),
            action.clone(),
            "allowed",
            "ok",
        );
        r.shot = Some(frame);
        r.shot_action = Some(action);
        let v = StepView::from_record(&r);
        assert_eq!(v.thought, "click it ");
        assert_eq!(v.point, Some((5, 6)));
        assert!(v.shot.is_some());
        let mut no_shot = r.clone();
        no_shot.shot = None;
        assert_eq!(StepView::from_record(&no_shot).point, None);
    }
}
