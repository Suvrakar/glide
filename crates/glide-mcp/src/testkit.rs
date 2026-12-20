//! Test doubles shared by the worker and server tests. Never touches real
//! capture, input or dialogs.
use crate::worker::{Desktop, WorkerConfig, WorkerHandle};
use glide_a11y::{A11yProvider, ElementTree, FakeProvider};
use glide_capture::{CaptureError, Capturer, FakeCapturer, Screen};
use glide_core::{Action, Point, Target};
use glide_input::{InputDriver, InputError};
use glide_safety::{Confirmer, Policy, ScriptedConfirmer};
use std::cell::Cell;
use std::sync::{Arc, Mutex};

pub struct SharedDriver(pub Arc<Mutex<Vec<Action>>>);
impl InputDriver for SharedDriver {
    fn perform(&mut self, a: &Action) -> Result<(), InputError> {
        self.0.lock().unwrap().push(a.clone());
        Ok(())
    }
}

pub struct SharedConfirmer(pub Arc<Mutex<ScriptedConfirmer>>);
impl Confirmer for SharedConfirmer {
    fn confirm(&mut self, q: &str) -> bool {
        self.0.lock().unwrap().confirm(q)
    }
}

/// A capturer whose `fail_on`-th call (1-based) fails; all others succeed.
pub struct FlakyCapturer {
    pub inner: FakeCapturer,
    pub calls: Cell<u32>,
    pub fail_on: u32,
}
impl Capturer for FlakyCapturer {
    fn capture_primary(&self) -> Result<Screen, CaptureError> {
        let n = self.calls.get() + 1;
        self.calls.set(n);
        if n == self.fail_on {
            return Err(CaptureError::Backend("boom".into()));
        }
        self.inner.capture_primary()
    }
}

/// A capturer that blocks each capture until a unit is received on `gate`.
pub struct GateCapturer {
    pub inner: FakeCapturer,
    pub gate: std::sync::mpsc::Receiver<()>,
}
impl Capturer for GateCapturer {
    fn capture_primary(&self) -> Result<Screen, CaptureError> {
        let _ = self.gate.recv();
        self.inner.capture_primary()
    }
}

pub type Rig = (
    WorkerHandle,
    Arc<Mutex<Vec<Action>>>,
    Arc<Mutex<ScriptedConfirmer>>,
);

/// Worker over a 2560x1440 fake screen.
pub fn setup(answers: Vec<bool>, max_actions: u32) -> Rig {
    setup_with(answers, max_actions, || {
        Box::new(FakeCapturer::solid(2560, 1440))
    })
}

pub fn setup_with<C>(answers: Vec<bool>, max_actions: u32, capturer: C) -> Rig
where
    C: FnOnce() -> Box<dyn Capturer> + Send + 'static,
{
    setup_full(answers, max_actions, capturer, None)
}

/// Worker over a 2560x1440 fake screen whose accessibility tree is `tree`.
pub fn setup_a11y(answers: Vec<bool>, tree: ElementTree) -> Rig {
    setup_full(
        answers,
        10,
        || Box::new(FakeCapturer::solid(2560, 1440)),
        Some(tree),
    )
}

pub fn setup_full<C>(
    answers: Vec<bool>,
    max_actions: u32,
    capturer: C,
    tree: Option<ElementTree>,
) -> Rig
where
    C: FnOnce() -> Box<dyn Capturer> + Send + 'static,
{
    let rec = Arc::new(Mutex::new(Vec::new()));
    let conf = Arc::new(Mutex::new(ScriptedConfirmer::new(answers)));
    let (r, c) = (rec.clone(), conf.clone());
    let h = WorkerHandle::spawn(
        WorkerConfig {
            max_actions,
            wayland_session: false,
        },
        move || {
            Ok(Desktop {
                capturer: capturer(),
                input: Box::new(SharedDriver(r)),
                policy: Policy::default(),
                confirmer: Box::new(SharedConfirmer(c)),
                audit: None,
                a11y: tree.map(|t| Box::new(FakeProvider::new(t)) as Box<dyn A11yProvider>),
            })
        },
    )
    .unwrap();
    (h, rec, conf)
}

pub fn click(x: i32, y: i32) -> Action {
    Action::Click {
        target: Target::Point(Point { x, y }),
        button: Default::default(),
        count: 1,
    }
}

/// Worker whose screenshots block until a unit is sent on the returned
/// sender, so jobs queued meanwhile are processed in a known order.
pub fn gated() -> (Rig, std::sync::mpsc::Sender<()>) {
    let (release, gate) = std::sync::mpsc::channel::<()>();
    let rig = setup_with(vec![true, true], 10, move || {
        Box::new(GateCapturer {
            inner: FakeCapturer::solid(2560, 1440),
            gate,
        })
    });
    (rig, release)
}

/// "Delete account" covers screen (1280,720), where shot (640,360) lands.
pub fn risky_tree() -> ElementTree {
    let r = |x, y, w, h| glide_core::Rect { x, y, w, h };
    ElementTree {
        app: "Settings".into(),
        elements: vec![
            glide_a11y::element("push button", "Save", r(100, 100, 200, 60), &[0, 1]),
            glide_a11y::element(
                "push button",
                "Delete account",
                r(1200, 700, 200, 60),
                &[0, 2],
            ),
        ],
        truncated: false,
    }
}
