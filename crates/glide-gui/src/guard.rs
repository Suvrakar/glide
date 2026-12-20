//! Wrappers the app puts around a run's backends.
//!
//! - [`FocusGuard`]: answering a question in the app moves keyboard focus
//!   (to Glide's window, or wherever the desktop puts it afterwards). The
//!   step the human just allowed runs as approved; after that, a key press
//!   or typed text with no point target is refused, with feedback for the
//!   model, until an action aimed at a point (a click) has run. A denied
//!   step leaves focus unknown straight away.
//! - [`ShotTap`]: remembers the last screenshot so the app can show what the
//!   AI saw without keeping every shot in memory.
use glide_capture::{CaptureError, Capturer, Frame, Screen};
use glide_core::Action;
use glide_input::{InputDriver, InputError};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

/// Feedback to the model when a blind key/type action is refused.
pub const FOCUS_FEEDBACK: &str =
    "Focus may have changed; click the field or window you want first.";

/// Where keyboard focus stands, shared by the confirmer and the guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// Nothing happened in the app since the last click.
    Known = 0,
    /// A human just allowed a step: it runs, then focus is unknown unless it
    /// was a click.
    Allowed = 1,
    /// Focus may be anywhere: blind keys and typing are refused.
    Unknown = 2,
}

/// The shared focus state.
#[derive(Debug, Clone, Default)]
pub struct FocusFlag(Arc<AtomicU8>);

impl FocusFlag {
    pub fn get(&self) -> Focus {
        match self.0.load(Ordering::SeqCst) {
            0 => Focus::Known,
            1 => Focus::Allowed,
            _ => Focus::Unknown,
        }
    }
    pub fn set(&self, f: Focus) {
        self.0.store(f as u8, Ordering::SeqCst);
    }
    /// A human answered a question in the app.
    pub fn answered(&self, allowed: bool) {
        self.set(if allowed {
            Focus::Allowed
        } else {
            Focus::Unknown
        });
    }
}

/// For one action: run it?, and the focus state after it ran successfully.
pub fn focus_step(state: Focus, a: &Action) -> (bool, Focus) {
    let point = crate::run::action_point(a).is_some();
    let keys = matches!(a, Action::Key { .. } | Action::Type { .. });
    match state {
        _ if point => (true, Focus::Known),
        Focus::Unknown if keys => (false, Focus::Unknown),
        Focus::Allowed => (true, Focus::Unknown),
        s => (true, s),
    }
}

pub struct FocusGuard {
    inner: Box<dyn InputDriver>,
    focus: FocusFlag,
}

impl FocusGuard {
    pub fn new(inner: Box<dyn InputDriver>, focus: FocusFlag) -> FocusGuard {
        FocusGuard { inner, focus }
    }
}

impl InputDriver for FocusGuard {
    fn perform(&mut self, a: &Action) -> Result<(), InputError> {
        let state = self.focus.get();
        let (run, next) = focus_step(state, a);
        if !run {
            return Err(InputError::Refused(FOCUS_FEEDBACK.into()));
        }
        let r = self.inner.perform(a);
        // A failed allowed step still used up the approval.
        self.focus.set(match (&r, state) {
            (Ok(()), _) => next,
            (Err(_), Focus::Allowed) => Focus::Unknown,
            (Err(_), s) => s,
        });
        r
    }
    fn input_space(&self) -> Option<(u32, u32)> {
        self.inner.input_space()
    }
}

/// The last captured screen, shared with the run's step callback.
pub type LastShot = Arc<Mutex<Option<Arc<Frame>>>>;

pub struct ShotTap {
    inner: Box<dyn Capturer>,
    last: LastShot,
}

impl ShotTap {
    pub fn new(inner: Box<dyn Capturer>, last: LastShot) -> ShotTap {
        ShotTap { inner, last }
    }
}

impl Capturer for ShotTap {
    fn capture_primary(&self) -> Result<Screen, CaptureError> {
        let s = self.inner.capture_primary()?;
        if let Ok(mut l) = self.last.lock() {
            *l = Some(Arc::new(s.frame.clone()));
        }
        Ok(s)
    }
}

/// The size `Frame::downscale_to_max` gives (the shot the model saw).
pub fn shot_dims(w: u32, h: u32, max_side: u32) -> (u32, u32) {
    let longest = w.max(h);
    if longest <= max_side || longest == 0 {
        return (w, h);
    }
    let scale = max_side as f64 / longest as f64;
    (
        ((w as f64 * scale).round() as u32).max(1),
        ((h as f64 * scale).round() as u32).max(1),
    )
}

/// A point in the model's shot (`shot` = its size) moved onto a frame of size `to`.
pub fn map_point(p: (i32, i32), shot: (u32, u32), to: (u32, u32)) -> (i32, i32) {
    let sx = to.0 as f64 / shot.0.max(1) as f64;
    let sy = to.1 as f64 / shot.1.max(1) as f64;
    (
        (p.0 as f64 * sx).round() as i32,
        (p.1 as f64 * sy).round() as i32,
    )
}

/// Waits up to `timeout` for a thread to finish; true if it did (and was joined).
pub fn join_with_timeout(h: std::thread::JoinHandle<()>, timeout: std::time::Duration) -> bool {
    let end = std::time::Instant::now() + timeout;
    while !h.is_finished() {
        if std::time::Instant::now() >= end {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let _ = h.join();
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_core::{MouseButton, Point, Target};
    use glide_input::RecordingDriver;

    fn click() -> Action {
        Action::Click {
            target: Target::Point(Point { x: 1, y: 2 }),
            button: MouseButton::Left,
            count: 1,
        }
    }

    fn key() -> Action {
        Action::Key {
            combo: glide_core::parse_combo("enter").unwrap(),
        }
    }

    #[test]
    fn focus_steps() {
        let typ = Action::Type { text: "hi".into() };
        let wait = Action::Wait { ms: 5 };
        assert_eq!(focus_step(Focus::Known, &key()), (true, Focus::Known));
        assert_eq!(focus_step(Focus::Unknown, &key()), (false, Focus::Unknown));
        assert_eq!(focus_step(Focus::Unknown, &typ), (false, Focus::Unknown));
        assert_eq!(focus_step(Focus::Unknown, &wait), (true, Focus::Unknown));
        assert_eq!(focus_step(Focus::Unknown, &click()), (true, Focus::Known));
        // The allowed step itself runs; afterwards focus is unknown...
        assert_eq!(focus_step(Focus::Allowed, &key()), (true, Focus::Unknown));
        // ...unless it was a click.
        assert_eq!(focus_step(Focus::Allowed, &click()), (true, Focus::Known));
    }

    #[test]
    fn guard_refuses_blind_keys_after_an_answer_until_a_click() {
        let focus = FocusFlag::default();
        let mut g = FocusGuard::new(Box::new(RecordingDriver::new()), focus.clone());
        assert!(g.perform(&key()).is_ok(), "nothing asked yet");
        focus.answered(true);
        assert!(g.perform(&key()).is_ok(), "the allowed step runs");
        let e = g.perform(&key()).unwrap_err();
        assert_eq!(e.to_string(), FOCUS_FEEDBACK);
        assert!(g.perform(&Action::Wait { ms: 1 }).is_ok());
        assert_eq!(focus.get(), Focus::Unknown, "a wait doesn't restore focus");
        g.perform(&click()).unwrap();
        assert_eq!(focus.get(), Focus::Known);
        assert!(g.perform(&key()).is_ok());
        focus.answered(false);
        assert!(g.perform(&key()).is_err(), "after a Deny, too");
    }

    #[test]
    fn tap_keeps_the_last_frame() {
        let last: LastShot = Arc::default();
        let tap = ShotTap::new(
            Box::new(glide_capture::FakeCapturer::solid(4, 2)),
            last.clone(),
        );
        assert!(last.lock().unwrap().is_none());
        tap.capture_primary().unwrap();
        assert_eq!(last.lock().unwrap().as_ref().unwrap().width, 4);
    }

    #[test]
    fn dims_and_mapping_match_the_agent_downscale() {
        let f = Frame::new(2560, 1440, vec![0; 2560 * 1440 * 4]).unwrap();
        let shot = f.downscale_to_max(1280);
        assert_eq!(shot_dims(2560, 1440, 1280), (shot.width, shot.height));
        assert_eq!(shot_dims(800, 600, 1280), (800, 600));
        assert_eq!(map_point((640, 360), (1280, 720), (960, 540)), (480, 270));
    }

    #[test]
    fn join_times_out_then_succeeds() {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let h = std::thread::spawn(move || {
            let _ = rx.recv();
        });
        let h2 = std::thread::spawn(|| {});
        assert!(join_with_timeout(h2, std::time::Duration::from_secs(2)));
        assert!(!join_with_timeout(h, std::time::Duration::from_millis(60)));
        drop(tx);
    }
}
