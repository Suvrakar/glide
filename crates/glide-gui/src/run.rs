//! Runs (a task or a skill) on a background thread, and the UI-side state
//! machine that follows them through [`RunEvent`]s.
use crate::confirm::{ConfirmRequest, GuiConfirmer, HideAck};
use crate::guard::{map_point, shot_dims, FocusFlag, FocusGuard, LastShot, ShotTap};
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

/// The number in the Task tab's "Limit steps" box until the user changes it.
pub const DEFAULT_STEP_LIMIT: u32 = 15;

/// What the step limit will be, in words, next to "Limit steps".
pub fn steps_hint(dry_run: bool, custom: bool, configured: u32) -> String {
    match (custom, dry_run) {
        (true, _) => "steps at most".into(),
        (false, true) => "Dry runs do 1 step".into(),
        (false, false) => format!("Up to {} steps (Settings → Max steps)", configured.max(1)),
    }
}

/// Shown under Go.
pub const RISKY_HINT: &str = "Risky steps (Enter, delete, send, closing apps…) stop and ask you here with Allow / Deny. Safe steps run without asking.";

/// Shown in the summary when the run finished without asking anything.
pub const NO_APPROVAL_NOTE: &str = "No step needed your approval.";

/// One step as the app shows it. All text is sanitized.
#[derive(Debug, Clone)]
pub struct StepView {
    pub step: u32,
    pub thought: String,
    pub action: String,
    pub decision: String,
    pub result: String,
    /// A small copy of the screenshot the decision was made on (point
    /// actions only); moved out into [`RunState::latest_shot`].
    pub shot: Option<Arc<Frame>>,
    /// The target point: in the model's shot pixels from
    /// [`StepView::from_record`], in `shot`'s pixels once a shot is attached.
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
            point: r.shot_action.as_ref().and_then(action_point),
            shot: None,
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

/// Why a run is stopped when its window can't be hidden.
pub const HIDE_FAILED: &str =
    "Glide couldn't hide its window; stopping so the AI doesn't act on it";

/// How long the window gets to report itself minimized.
pub const HIDE_TIMEOUT: Duration = Duration::from_secs(1);

/// Largest side of the thumbnail kept for the app.
pub const THUMB_MAX: u32 = 960;

/// Whether this session lets Glide hide its window and see that it worked.
/// False on Wayland (`WAYLAND_DISPLAY` set, or `XDG_SESSION_TYPE=wayland`):
/// apps can't learn whether they are minimized there (winit even reports
/// "not minimized"), so Glide doesn't minimize and relies on its UI lock and
/// the approval notification. `env` reads an environment variable.
pub fn window_can_hide(env: &dyn Fn(&str) -> Option<String>) -> bool {
    let wayland_display = env("WAYLAND_DISPLAY").is_some_and(|v| !v.trim().is_empty());
    let wayland_session =
        env("XDG_SESSION_TYPE").is_some_and(|v| v.trim().eq_ignore_ascii_case("wayland"));
    !(wayland_display || wayland_session)
}

/// [`window_can_hide`] for this process's environment.
pub fn session_can_hide() -> bool {
    window_can_hide(&|k| std::env::var(k).ok())
}

/// Whether the window is hidden enough to act, given how long ago the
/// minimize was requested and what the platform reports (`None`: it reports
/// nothing, e.g. Wayland, where Glide doesn't minimize and relies on its UI
/// lock). Only asked when hiding was requested on a session that can hide
/// ([`window_can_hide`]), so there `Some(false)` past the timeout stops the
/// run. `None` = keep waiting.
pub fn hide_decision(elapsed: Duration, minimized: Option<bool>) -> Option<bool> {
    match minimized {
        None | Some(true) => Some(true),
        Some(false) if elapsed >= HIDE_TIMEOUT => Some(false),
        Some(false) => None,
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
    /// The run is about to use the screen: hide the window (where the
    /// platform can tell it worked) and answer through the ack.
    Hide(HideAck),
    Step(StepView),
    /// A risky step waits for a human answer.
    Confirm(ConfirmRequest),
    Finished(RunEnd),
}

/// What the UI should do with its window. It never takes focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCmd {
    Minimize,
    /// Un-minimize (no focus change).
    Restore,
    /// A question is waiting: ask for the user's attention (taskbar/dock,
    /// and a desktop notification on Linux).
    Attention,
}

/// A started run, owned by the UI.
pub struct RunHandle {
    pub cancel: Arc<AtomicBool>,
    pub events: Receiver<RunEvent>,
    /// A real run: the window should get out of the way.
    pub hide: bool,
    /// The run's thread, joined on exit.
    pub thread: Option<std::thread::JoinHandle<()>>,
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

/// While a run is active every control is disabled except Stop, so if the AI
/// ever sees or clicks Glide's own window nothing happens.
pub fn controls_enabled(phase: Phase) -> bool {
    !matches!(phase, Phase::Running | Phase::Confirming | Phase::Stopping)
}

/// Stop works while a run is active and not already stopping.
pub fn stop_enabled(phase: Phase) -> bool {
    matches!(phase, Phase::Running | Phase::Confirming)
}

/// A screenshot the AI saw (thumbnail) and the target on it.
pub type Shot = (Arc<Frame>, Option<(i32, i32)>);

/// The UI's view of the current (or last) run.
pub struct RunState {
    pub phase: Phase,
    pub label: String,
    pub notes: Vec<String>,
    pub steps: Vec<StepView>,
    /// Only the latest screenshot is kept.
    pub latest_shot: Option<Shot>,
    /// Bumped whenever `latest_shot` changes (texture cache key).
    pub shot_seq: u64,
    pub end: Option<RunEnd>,
    pending: Option<(ConfirmRequest, Instant)>,
    pending_hide: Option<(HideAck, Instant)>,
    handle: Option<RunHandle>,
    hidden: bool,
    stop_reason: Option<String>,
    /// Questions shown during this run.
    questions: u32,
}

impl Default for RunState {
    fn default() -> Self {
        RunState {
            phase: Phase::Idle,
            label: String::new(),
            notes: Vec::new(),
            steps: Vec::new(),
            latest_shot: None,
            shot_seq: 0,
            end: None,
            pending: None,
            pending_hide: None,
            handle: None,
            hidden: false,
            stop_reason: None,
            questions: 0,
        }
    }
}

impl RunState {
    pub fn is_active(&self) -> bool {
        !controls_enabled(self.phase)
    }

    /// Takes over a started run; refused while another one is active.
    pub fn begin(&mut self, handle: RunHandle) -> Result<(), RunHandle> {
        if self.is_active() {
            return Err(handle);
        }
        let seq = self.shot_seq;
        *self = RunState {
            phase: Phase::Running,
            handle: Some(handle),
            shot_seq: seq,
            ..RunState::default()
        };
        Ok(())
    }

    /// [`NO_APPROVAL_NOTE`] once a run has ended without any question.
    pub fn approval_note(&self) -> Option<&'static str> {
        (self.end.is_some() && self.questions == 0).then_some(NO_APPROVAL_NOTE)
    }

    /// The pending question and when it arrived.
    pub fn pending(&self) -> Option<(&str, Instant)> {
        self.pending
            .as_ref()
            .map(|(r, at)| (r.question.as_str(), *at))
    }

    /// Stop: sets the cancel flag, denies a pending question and refuses a
    /// pending hide.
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
        if let Some((ack, _)) = self.pending_hide.take() {
            ack.answer(false);
        }
        self.phase = Phase::Stopping;
    }

    /// Stops with a reason shown as the run's end.
    pub fn abort(&mut self, reason: &str) {
        self.stop_reason = Some(reason.to_string());
        self.stop();
    }

    /// Stops the run and hands over its thread (to join on exit).
    pub fn shutdown(&mut self) -> Option<std::thread::JoinHandle<()>> {
        self.stop();
        self.handle.as_mut().and_then(|h| h.thread.take())
    }

    /// The human's answer to the pending question. The run hides the window
    /// again itself (a `Hide` event) before it goes on.
    pub fn answer(&mut self, allow: bool) {
        if let Some((req, _)) = self.pending.take() {
            req.answer(allow);
            if self.phase == Phase::Confirming {
                self.phase = Phase::Running;
            }
        }
    }

    /// Applies one event. `minimized`: what the platform reports about the
    /// window (`None` = unknown, e.g. Wayland: never minimize).
    pub fn apply(&mut self, ev: RunEvent, minimized: Option<bool>) -> Vec<WindowCmd> {
        if !self.is_active() {
            // Late events are ignored; a late question or hide is refused.
            match ev {
                RunEvent::Confirm(req) => req.answer(false),
                RunEvent::Hide(ack) => ack.answer(false),
                _ => {}
            }
            return Vec::new();
        }
        match ev {
            RunEvent::Started { label, notes } => {
                self.label = label;
                self.notes = notes;
                Vec::new()
            }
            RunEvent::Hide(ack) => {
                let hide = self.handle.as_ref().is_some_and(|h| h.hide);
                if self.phase == Phase::Stopping {
                    ack.answer(false);
                    Vec::new()
                } else if !hide || minimized.is_none() {
                    ack.answer(true);
                    Vec::new()
                } else {
                    self.hidden = true;
                    self.pending_hide = Some((ack, Instant::now()));
                    vec![WindowCmd::Minimize]
                }
            }
            RunEvent::Step(mut s) => {
                if let Some(shot) = s.shot.take() {
                    self.latest_shot = Some((shot, s.point));
                    self.shot_seq += 1;
                }
                self.steps.push(s);
                Vec::new()
            }
            RunEvent::Confirm(req) => {
                if self.phase == Phase::Stopping {
                    req.answer(false);
                    return Vec::new();
                }
                if let Some((old, _)) = self.pending.replace((req, Instant::now())) {
                    old.answer(false);
                }
                self.phase = Phase::Confirming;
                self.questions += 1;
                let mut cmds = Vec::new();
                if std::mem::take(&mut self.hidden) {
                    cmds.push(WindowCmd::Restore);
                }
                cmds.push(WindowCmd::Attention);
                cmds
            }
            RunEvent::Finished(end) => self.finish(end),
        }
    }

    fn finish(&mut self, end: RunEnd) -> Vec<WindowCmd> {
        if let Some((req, _)) = self.pending.take() {
            req.answer(false);
        }
        if let Some((ack, _)) = self.pending_hide.take() {
            ack.answer(false);
        }
        self.end = Some(match (self.stop_reason.take(), end) {
            (Some(why), RunEnd::Cancelled) => RunEnd::Failed(why),
            (_, end) => end,
        });
        self.phase = Phase::Finished;
        self.handle = None;
        if std::mem::take(&mut self.hidden) {
            vec![WindowCmd::Restore]
        } else {
            Vec::new()
        }
    }

    /// Answers a pending hide from what the platform reports; stops the run
    /// if the window didn't minimize in time.
    fn check_hide(&mut self, minimized: Option<bool>) {
        let Some((_, at)) = &self.pending_hide else {
            return;
        };
        match hide_decision(at.elapsed(), minimized) {
            None => {}
            Some(true) => {
                if let Some((ack, _)) = self.pending_hide.take() {
                    ack.answer(true);
                }
            }
            Some(false) => self.abort(HIDE_FAILED),
        }
    }

    /// Drains the worker's events and checks a pending hide; returns window
    /// commands in order.
    pub fn poll(&mut self, minimized: Option<bool>) -> Vec<WindowCmd> {
        let mut cmds = Vec::new();
        while let Some(h) = &self.handle {
            match h.events.try_recv() {
                Ok(ev) => cmds.extend(self.apply(ev, minimized)),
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
        self.check_hide(minimized);
        cmds
    }
}

/// Timing of the self-hiding window.
#[derive(Debug, Clone, Copy)]
pub struct WorkerOptions {
    /// Longest wait for the UI to confirm the window is out of the way.
    pub hide_wait: Duration,
    /// The session can hide the window ([`session_can_hide`]); false on
    /// Wayland, where real runs don't minimize.
    pub can_hide: bool,
}

impl Default for WorkerOptions {
    fn default() -> Self {
        WorkerOptions {
            hide_wait: Duration::from_secs(5),
            can_hide: session_can_hide(),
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

/// The run thread's side: events, cancel flag, focus flag.
pub(crate) struct Worker {
    tx: Sender<RunEvent>,
    notify: Notify,
    cancel: Arc<AtomicBool>,
    focus: FocusFlag,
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

    fn confirmer(&self, hide: bool) -> GuiConfirmer {
        GuiConfirmer::new(
            self.tx.clone(),
            self.notify.clone(),
            self.cancel.clone(),
            hide,
            self.opts.hide_wait,
        )
        .with_focus_flag(self.focus.clone())
    }
}

/// Asks the UI to hide the window and waits for its answer (false: it
/// couldn't, the run was stopped, the UI is gone or didn't answer in time).
pub(crate) fn request_hide(
    tx: &Sender<RunEvent>,
    notify: &Notify,
    cancel: &AtomicBool,
    wait: Duration,
) -> bool {
    let (ack, rx) = HideAck::new();
    if tx.send(RunEvent::Hide(ack)).is_err() {
        return false;
    }
    notify();
    let end = Instant::now() + wait;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return false;
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(ok) => return ok,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if Instant::now() < end => {}
            Err(_) => return false,
        }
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
        focus: FocusFlag::default(),
        opts,
    };
    let thread = std::thread::Builder::new()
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
        thread: Some(thread),
    }
}

/// Hides the window before the run uses the screen; the run's end if not.
fn hide_first(w: &Worker, hide: bool) -> Option<RunEnd> {
    if hide && !request_hide(&w.tx, &w.notify, &w.cancel, w.opts.hide_wait) {
        return Some(if w.cancelled() {
            RunEnd::Cancelled
        } else {
            RunEnd::Failed(HIDE_FAILED.into())
        });
    }
    w.cancelled().then_some(RunEnd::Cancelled)
}

/// Starts the agent on a task. Like `glide do`, but answered in the app.
pub fn start_task(
    host: Arc<dyn Host>,
    req: TaskRequest,
    notify: Notify,
    opts: WorkerOptions,
) -> RunHandle {
    let hide = !req.dry_run && opts.can_hide;
    spawn(notify, opts, hide, move |w| {
        run_task(host.as_ref(), &req, w)
    })
}

/// A thumbnail of the last captured screen with the target moved onto it.
fn attach_shot(view: &mut StepView, last: &LastShot, max_side: u32) {
    let Some(point) = view.point else { return };
    let Some(frame) = last.lock().ok().and_then(|l| l.clone()) else {
        return;
    };
    let shot = shot_dims(frame.width, frame.height, max_side);
    let thumb = frame.downscale_to_max(THUMB_MAX);
    view.point = Some(map_point(point, shot, (thumb.width, thumb.height)));
    view.shot = Some(Arc::new(thumb));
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
    let hide = !req.dry_run && w.opts.can_hide;
    if let Some(end) = hide_first(w, hide) {
        return end;
    }
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return RunEnd::Failed(e),
    };
    let last: LastShot = Arc::default();
    let capturer = ShotTap::new(kit.capturer, last.clone());
    let mut input = FocusGuard::new(kit.input, w.focus.clone());
    let mut confirmer = w.confirmer(hide);
    let options = AgentOptions {
        max_steps: req.max_steps.max(1),
        wayland_session: kit.wayland_session,
        ..AgentOptions::default()
    };
    let mut on_step = |r: &StepRecord| {
        let mut v = StepView::from_record(r);
        attach_shot(&mut v, &last, options.max_side);
        w.send(RunEvent::Step(v))
    };
    let task = task_with_note(&req.task);
    let mut agent = Agent {
        capturer: &capturer,
        input: &mut input,
        model: model.as_ref(),
        policy: &kit.policy,
        confirmer: &mut confirmer,
        audit: kit.audit.as_mut(),
        cancel: w.cancel.clone(),
        options,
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
    let hide = !req.dry_run && opts.can_hide;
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
    let hide = !req.dry_run && w.opts.can_hide;
    if let Some(end) = hide_first(w, hide) {
        return end;
    }
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return RunEnd::Failed(e),
    };
    let mut input = FocusGuard::new(kit.input, w.focus.clone());
    let mut confirmer = w.confirmer(hide);
    let mut on_step = |n: usize, step: &Step, outcome: &StepOutcome| {
        w.send(RunEvent::Step(StepView::from_replay(n, step, outcome)))
    };
    let result = rt.block_on(
        Replayer {
            capturer: kit.capturer.as_ref(),
            input: &mut input,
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
                thread: None,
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

    const X11: Option<bool> = Some(false);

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
    fn ui_is_locked_while_a_run_is_active() {
        for p in [Phase::Running, Phase::Confirming, Phase::Stopping] {
            assert!(!controls_enabled(p), "{p:?}");
        }
        for p in [Phase::Idle, Phase::Finished] {
            assert!(controls_enabled(p), "{p:?}");
            assert!(!stop_enabled(p));
        }
        assert!(stop_enabled(Phase::Running) && stop_enabled(Phase::Confirming));
        assert!(!stop_enabled(Phase::Stopping));
    }

    #[test]
    fn step_limit_hint_is_explicit() {
        assert_eq!(steps_hint(true, false, 30), "Dry runs do 1 step");
        assert_eq!(
            steps_hint(false, false, 30),
            "Up to 30 steps (Settings → Max steps)"
        );
        assert_eq!(steps_hint(true, true, 30), "steps at most");
        assert_eq!(steps_hint(false, true, 30), "steps at most");
        assert_eq!(DEFAULT_STEP_LIMIT, 15);
        assert!(RISKY_HINT.contains("Allow / Deny"));
    }

    #[test]
    fn summary_says_when_nothing_needed_approval() {
        let mut s = RunState::default();
        assert_eq!(s.approval_note(), None, "no run yet");
        let (h, tx) = handle(false);
        s.begin(h).ok().unwrap();
        tx.send(RunEvent::Step(step(1))).unwrap();
        s.poll(None);
        assert_eq!(s.approval_note(), None, "still running");
        tx.send(RunEvent::Finished(RunEnd::Done("ok".into())))
            .unwrap();
        s.poll(None);
        assert_eq!(s.approval_note(), Some(NO_APPROVAL_NOTE));
        assert_eq!(NO_APPROVAL_NOTE, "No step needed your approval.");

        let (h, tx) = handle(false);
        s.begin(h).ok().unwrap();
        let (req, _a) = ConfirmRequest::new("q".into());
        tx.send(RunEvent::Confirm(req)).unwrap();
        s.poll(None);
        s.answer(false);
        tx.send(RunEvent::Finished(RunEnd::Done("ok".into())))
            .unwrap();
        s.poll(None);
        assert_eq!(s.approval_note(), None, "a step was asked about");
    }

    #[test]
    fn wayland_sessions_cannot_hide() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert!(window_can_hide(&env(&[])), "Windows/macOS/X11");
        assert!(window_can_hide(&env(&[("XDG_SESSION_TYPE", "x11")])));
        assert!(window_can_hide(&env(&[("WAYLAND_DISPLAY", "")])));
        assert!(!window_can_hide(&env(&[("WAYLAND_DISPLAY", "wayland-0")])));
        assert!(!window_can_hide(&env(&[("XDG_SESSION_TYPE", "Wayland")])));
        assert!(!window_can_hide(&env(&[
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("XDG_SESSION_TYPE", "wayland"),
            ("GDK_BACKEND", "wayland"),
        ])));
    }

    #[test]
    fn no_hide_never_minimizes_even_if_winit_says_not_minimized() {
        // GNOME Wayland: winit reports Some(false), but the run must not
        // minimize, wait, or abort.
        let mut s = RunState::default();
        let (h, tx) = handle(false);
        let cancel = h.cancel.clone();
        s.begin(h).ok().unwrap();
        let (ack, acked) = HideAck::new();
        tx.send(RunEvent::Hide(ack)).unwrap();
        assert_eq!(s.poll(Some(false)), vec![]);
        assert!(acked.recv().unwrap());
        assert!(s.pending_hide.is_none());
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(s.poll(Some(false)), vec![]);
        let (req, _a) = ConfirmRequest::new("q".into());
        tx.send(RunEvent::Confirm(req)).unwrap();
        assert_eq!(s.poll(Some(false)), vec![WindowCmd::Attention]);
        s.answer(true);
        let (ack, acked) = HideAck::new();
        tx.send(RunEvent::Hide(ack)).unwrap();
        assert_eq!(s.poll(Some(false)), vec![]);
        assert!(acked.recv().unwrap());
        assert!(!cancel.load(Ordering::SeqCst), "never aborted");
        tx.send(RunEvent::Finished(RunEnd::Done("ok".into())))
            .unwrap();
        assert_eq!(s.poll(Some(false)), vec![]);
        assert_eq!(s.end, Some(RunEnd::Done("ok".into())));
    }

    #[test]
    fn hide_decisions() {
        let short = Duration::from_millis(100);
        assert_eq!(hide_decision(short, None), Some(true), "Wayland: UI lock");
        assert_eq!(hide_decision(short, Some(true)), Some(true));
        assert_eq!(hide_decision(short, Some(false)), None, "keep waiting");
        assert_eq!(hide_decision(HIDE_TIMEOUT, Some(false)), Some(false));
    }

    #[test]
    fn happy_path_minimizes_without_focus_stealing() {
        let mut s = RunState::default();
        let (h, tx) = handle(true);
        assert!(s.begin(h).is_ok());
        tx.send(RunEvent::Started {
            label: "Gemini / m".into(),
            notes: vec![],
        })
        .unwrap();
        let (ack, acked) = HideAck::new();
        tx.send(RunEvent::Hide(ack)).unwrap();
        tx.send(RunEvent::Step(step(1))).unwrap();
        assert_eq!(s.poll(X11), vec![WindowCmd::Minimize]);
        assert!(acked.try_recv().is_err(), "not minimized yet");
        assert_eq!(s.poll(Some(true)), vec![]);
        assert!(acked.recv().unwrap());

        let (req, answer) = ConfirmRequest::new("risky".into());
        tx.send(RunEvent::Confirm(req)).unwrap();
        assert_eq!(
            s.poll(Some(true)),
            vec![WindowCmd::Restore, WindowCmd::Attention]
        );
        assert_eq!(s.phase, Phase::Confirming);
        s.answer(true);
        assert!(answer.recv().unwrap());
        assert_eq!(s.phase, Phase::Running);

        tx.send(RunEvent::Finished(RunEnd::Done("ok".into())))
            .unwrap();
        assert_eq!(s.poll(X11), vec![], "not minimized since the question");
        assert_eq!(s.end, Some(RunEnd::Done("ok".into())));
    }

    #[test]
    fn wayland_never_minimizes() {
        let mut s = RunState::default();
        let (h, tx) = handle(true);
        s.begin(h).ok().unwrap();
        let (ack, acked) = HideAck::new();
        tx.send(RunEvent::Hide(ack)).unwrap();
        let (req, _a) = ConfirmRequest::new("q".into());
        tx.send(RunEvent::Confirm(req)).unwrap();
        assert_eq!(s.poll(None), vec![WindowCmd::Attention]);
        assert!(acked.recv().unwrap());
    }

    #[test]
    fn failing_to_minimize_stops_the_run() {
        let mut s = RunState::default();
        let (h, tx) = handle(true);
        let cancel = h.cancel.clone();
        s.begin(h).ok().unwrap();
        let (ack, acked) = HideAck::new();
        tx.send(RunEvent::Hide(ack)).unwrap();
        s.poll(X11);
        // Pretend a second has passed.
        if let Some((_, at)) = s.pending_hide.as_mut() {
            *at -= HIDE_TIMEOUT;
        }
        s.poll(X11);
        assert!(!acked.recv().unwrap());
        assert!(cancel.load(Ordering::SeqCst));
        assert_eq!(s.phase, Phase::Stopping);
        tx.send(RunEvent::Finished(RunEnd::Cancelled)).unwrap();
        assert_eq!(s.poll(X11), vec![WindowCmd::Restore]);
        assert_eq!(s.end, Some(RunEnd::Failed(HIDE_FAILED.into())));
    }

    #[test]
    fn dry_runs_never_hide() {
        let mut s = RunState::default();
        let (h, tx) = handle(false);
        s.begin(h).ok().unwrap();
        let (ack, acked) = HideAck::new();
        tx.send(RunEvent::Hide(ack)).unwrap();
        let (req, _a) = ConfirmRequest::new("q".into());
        tx.send(RunEvent::Confirm(req)).unwrap();
        assert_eq!(s.poll(X11), vec![WindowCmd::Attention]);
        assert!(acked.recv().unwrap());
        s.answer(false);
        tx.send(RunEvent::Finished(RunEnd::MaxSteps)).unwrap();
        assert_eq!(s.poll(X11), vec![]);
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
        s.poll(X11);
        s.stop();
        assert!(cancel.load(Ordering::SeqCst));
        assert_eq!(s.phase, Phase::Stopping);
        assert!(!answer.recv().unwrap());
        let (req, answer) = ConfirmRequest::new("q2".into());
        tx.send(RunEvent::Confirm(req)).unwrap();
        let (ack, acked) = HideAck::new();
        tx.send(RunEvent::Hide(ack)).unwrap();
        assert_eq!(s.poll(X11), vec![]);
        assert!(!answer.recv().unwrap());
        assert!(!acked.recv().unwrap(), "no more hiding once stopping");
        drop(tx);
        s.poll(X11);
        assert_eq!(s.end, Some(RunEnd::Cancelled));
    }

    #[test]
    fn worker_vanishing_is_an_error_and_late_events_are_refused() {
        let mut s = RunState::default();
        let (h, tx) = handle(false);
        s.begin(h).ok().unwrap();
        drop(tx);
        s.poll(X11);
        assert!(matches!(s.end, Some(RunEnd::Failed(_))));
        let (req, answer) = ConfirmRequest::new("late".into());
        assert_eq!(s.apply(RunEvent::Confirm(req), X11), vec![]);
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
        s.poll(X11);
        assert!(!answer.recv().unwrap());
        assert!(s.pending().is_none());
    }

    #[test]
    fn only_the_latest_shot_is_kept() {
        let mut s = RunState::default();
        let (h, tx) = handle(false);
        s.begin(h).ok().unwrap();
        let frame = Arc::new(Frame::new(1, 1, vec![0; 4]).unwrap());
        for n in 1..=3 {
            let mut v = step(n);
            v.shot = Some(frame.clone());
            v.point = Some((0, 0));
            tx.send(RunEvent::Step(v)).unwrap();
        }
        s.poll(X11);
        assert_eq!(s.shot_seq, 3);
        assert!(s.steps.iter().all(|v| v.shot.is_none()));
        assert!(s.latest_shot.is_some());
    }

    #[test]
    fn shutdown_stops_and_hands_over_the_thread() {
        let mut s = RunState::default();
        let (mut h, _tx) = handle(false);
        let cancel = h.cancel.clone();
        h.thread = Some(std::thread::spawn(|| {}));
        s.begin(h).ok().unwrap();
        let t = s.shutdown().unwrap();
        assert!(cancel.load(Ordering::SeqCst));
        t.join().unwrap();
    }

    #[test]
    fn step_view_finds_the_point_and_attaches_a_thumbnail() {
        let action = Action::Click {
            target: Target::Point(Point { x: 640, y: 360 }),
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
        r.shot_action = Some(action);
        let mut v = StepView::from_record(&r);
        assert_eq!(v.thought, "click it ");
        assert_eq!(v.point, Some((640, 360)));
        let last: LastShot = Arc::default();
        *last.lock().unwrap() = Some(Arc::new(
            Frame::new(2560, 1440, vec![0; 2560 * 1440 * 4]).unwrap(),
        ));
        attach_shot(&mut v, &last, 1280);
        let shot = v.shot.as_ref().unwrap();
        assert_eq!((shot.width, shot.height), (960, 540));
        assert_eq!(v.point, Some((480, 270)));
    }
}
