//! Risky-step confirmations answered in the app.
//!
//! [`GuiConfirmer`] runs on the agent's thread: it hands the question to the
//! UI and blocks until a human answers. Anything other than an explicit Allow
//! (the request dropped, Stop pressed, the window closed) is a Deny.
use crate::guard::FocusFlag;
use crate::run::{request_hide, Notify, RunEvent};
use glide_safety::{sanitize, Confirmer};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::Arc;
use std::time::Duration;

/// One pending question. Dropping it unanswered denies the step.
pub struct ConfirmRequest {
    pub question: String,
    reply: SyncSender<bool>,
}

impl std::fmt::Debug for ConfirmRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfirmRequest")
            .field("question", &self.question)
            .finish()
    }
}

impl ConfirmRequest {
    /// A request and the receiver its answer arrives on.
    pub fn new(question: String) -> (ConfirmRequest, Receiver<bool>) {
        let (reply, rx) = sync_channel(1);
        (ConfirmRequest { question, reply }, rx)
    }

    /// Answers once; the request is consumed so it can't be answered twice.
    pub fn answer(self, allow: bool) {
        let _ = self.reply.try_send(allow);
    }
}

/// The UI's answer to "hide the window": true = out of the way (or nothing
/// to do), false = it couldn't (the run stops). Dropping it means false.
pub struct HideAck(SyncSender<bool>);

impl std::fmt::Debug for HideAck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HideAck")
    }
}

impl HideAck {
    pub fn new() -> (HideAck, Receiver<bool>) {
        let (tx, rx) = sync_channel(1);
        (HideAck(tx), rx)
    }

    pub fn answer(self, hidden: bool) {
        let _ = self.0.try_send(hidden);
    }
}

/// Asks the human in the app. Never driven by model output.
pub struct GuiConfirmer {
    events: Sender<RunEvent>,
    notify: Notify,
    cancel: Arc<AtomicBool>,
    /// A real run: after an answer, the window must be out of the way again
    /// (the UI confirms) before the step runs or the next screenshot.
    hide: bool,
    hide_wait: Duration,
    /// Set once a human has interacted with the app (keyboard focus may
    /// have moved): see [`crate::guard::FocusGuard`].
    focus: Option<FocusFlag>,
    /// How often the cancel flag is checked while waiting.
    poll: Duration,
}

impl GuiConfirmer {
    pub fn new(
        events: Sender<RunEvent>,
        notify: Notify,
        cancel: Arc<AtomicBool>,
        hide: bool,
        hide_wait: Duration,
    ) -> GuiConfirmer {
        GuiConfirmer {
            events,
            notify,
            cancel,
            hide,
            hide_wait,
            focus: None,
            poll: Duration::from_millis(50),
        }
    }

    pub fn with_focus_flag(mut self, focus: FocusFlag) -> GuiConfirmer {
        self.focus = Some(focus);
        self
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    fn wait(&self, rx: &Receiver<bool>) -> bool {
        loop {
            if self.cancelled() {
                return false;
            }
            match rx.recv_timeout(self.poll) {
                Ok(answer) => return answer,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return false,
            }
        }
    }
}

impl Confirmer for GuiConfirmer {
    fn confirm(&mut self, question: &str) -> bool {
        if self.cancelled() {
            return false;
        }
        let (req, rx) = ConfirmRequest::new(question.to_string());
        if self.events.send(RunEvent::Confirm(req)).is_err() {
            return false;
        }
        (self.notify)();
        let answer = self.wait(&rx);
        let hidden = !self.hide
            || (!self.cancelled()
                && request_hide(&self.events, &self.notify, &self.cancel, self.hide_wait));
        let allowed = answer && hidden && !self.cancelled();
        if let Some(f) = &self.focus {
            f.answered(allowed);
        }
        allowed
    }
}

/// A confirmation question split for display: the trusted part (policy
/// reason, action, element under the point) first, then text that came from
/// the model or a skill file, which is shown last and labelled untrusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmPrompt {
    pub reason: String,
    pub details: Vec<String>,
    pub untrusted: Vec<String>,
}

/// Line prefixes the engine and replayer use for model- or skill-authored text.
/// Element names under the point are app-reported text, also untrusted.
const UNTRUSTED_PREFIXES: [&str; 4] = [
    "model says:",
    "skill step:",
    "re-targeted by the model:",
    "target (element under the point",
];

impl ConfirmPrompt {
    pub fn parse(question: &str) -> ConfirmPrompt {
        let mut lines = question.lines();
        let reason = sanitize(lines.next().unwrap_or("").trim(), 300);
        let mut details = Vec::new();
        let mut untrusted = Vec::new();
        for line in lines {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let clean = sanitize(line, 600);
            if UNTRUSTED_PREFIXES.iter().any(|p| line.starts_with(p)) {
                untrusted.push(clean);
            } else {
                details.push(clean);
            }
        }
        ConfirmPrompt {
            reason,
            details,
            untrusted,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Instant;

    fn confirmer(hide: bool) -> (GuiConfirmer, Receiver<RunEvent>, Arc<AtomicBool>) {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let c = GuiConfirmer::new(
            tx,
            Arc::new(|| {}),
            cancel.clone(),
            hide,
            Duration::from_millis(30),
        );
        (c, rx, cancel)
    }

    /// Runs `confirm` on a thread and answers with `f` on this one.
    fn ask(mut c: GuiConfirmer, rx: Receiver<RunEvent>, f: impl FnOnce(ConfirmRequest)) -> bool {
        let t = std::thread::spawn(move || c.confirm("Enter submits\n   action: {}"));
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            RunEvent::Confirm(req) => {
                assert!(req.question.starts_with("Enter submits"));
                f(req)
            }
            other => panic!("unexpected {other:?}"),
        }
        t.join().unwrap()
    }

    #[test]
    fn allow_and_deny_pass_through() {
        let (c, rx, _) = confirmer(false);
        assert!(ask(c, rx, |r| r.answer(true)));
        let (c, rx, _) = confirmer(false);
        assert!(!ask(c, rx, |r| r.answer(false)));
    }

    #[test]
    fn dropped_request_denies() {
        let (c, rx, _) = confirmer(false);
        assert!(!ask(c, rx, drop));
    }

    #[test]
    fn stop_while_confirming_denies() {
        let (c, rx, cancel) = confirmer(false);
        let mut held = None;
        let answer = ask(c, rx, |r| {
            cancel.store(true, Ordering::SeqCst);
            held = Some(r); // still pending, never answered
        });
        assert!(!answer);
        // An Allow arriving after Stop doesn't count either.
        let (c, rx, cancel) = confirmer(false);
        let answer = ask(c, rx, |r| {
            cancel.store(true, Ordering::SeqCst);
            r.answer(true);
        });
        assert!(!answer);
    }

    #[test]
    fn closed_ui_or_cancelled_run_denies_without_asking() {
        let (mut c, rx, _) = confirmer(false);
        drop(rx);
        assert!(!c.confirm("q"));
        let (mut c, rx, cancel) = confirmer(false);
        cancel.store(true, Ordering::SeqCst);
        assert!(!c.confirm("q"));
        assert!(rx.try_recv().is_err(), "nothing asked once cancelled");
    }

    /// Answers the question with `allow`, then the hide request with `hidden`.
    fn ask_hiding(allow: bool, hidden: bool) -> (bool, crate::guard::Focus) {
        let (c, rx, _) = confirmer(true);
        let focus = FocusFlag::default();
        let mut c = c.with_focus_flag(focus.clone());
        let t = std::thread::spawn(move || c.confirm("q"));
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            RunEvent::Confirm(req) => req.answer(allow),
            other => panic!("unexpected {other:?}"),
        }
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            RunEvent::Hide(ack) => ack.answer(hidden),
            other => panic!("unexpected {other:?}"),
        }
        (t.join().unwrap(), focus.get())
    }

    #[test]
    fn hides_again_after_an_answer_and_tracks_focus() {
        use crate::guard::Focus;
        assert_eq!(ask_hiding(true, true), (true, Focus::Allowed));
        assert_eq!(ask_hiding(false, true), (false, Focus::Unknown));
        // The window couldn't hide: the step doesn't run.
        assert_eq!(ask_hiding(true, false), (false, Focus::Unknown));
    }

    #[test]
    fn hide_request_times_out_as_a_failure() {
        let (c, rx, _) = confirmer(true);
        let mut c = c;
        let t = std::thread::spawn(move || c.confirm("q"));
        let start = Instant::now();
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            RunEvent::Confirm(req) => req.answer(true),
            other => panic!("unexpected {other:?}"),
        }
        let _held = rx.recv_timeout(Duration::from_secs(5)).unwrap(); // never acked
        assert!(!t.join().unwrap());
        assert!(start.elapsed() >= Duration::from_millis(30));
    }

    #[test]
    fn answer_is_single_use() {
        let (req, rx) = ConfirmRequest::new("q".into());
        req.answer(true);
        assert!(rx.recv().unwrap());
        assert!(rx.recv().is_err());
    }

    #[test]
    fn prompt_puts_model_text_last_and_sanitizes() {
        let q = "Enter can submit forms\n   action: {\"type\":\"key\"}\n   target (element under the point, as reported by the app): button \"Send\"\n   model says: press \u{202E}enter\x1b now";
        let p = ConfirmPrompt::parse(q);
        assert_eq!(p.reason, "Enter can submit forms");
        assert_eq!(p.details, vec!["action: {\"type\":\"key\"}"]);
        assert_eq!(p.untrusted.len(), 2, "element names are app text");
        assert!(p.untrusted[0].starts_with("target (element under the point"));
        assert_eq!(p.untrusted[1], "model says: press enter  now");
        let skill = "risky\n   action: {}\n   skill step: click Pay\n   (using recorded fallback point)\n   re-targeted by the model: moved";
        let p = ConfirmPrompt::parse(skill);
        assert_eq!(
            p.details,
            vec!["action: {}", "(using recorded fallback point)"]
        );
        assert_eq!(p.untrusted.len(), 2);
    }
}
