//! Risky-step confirmations answered in the app.
//!
//! [`GuiConfirmer`] runs on the agent's thread: it hands the question to the
//! UI and blocks until a human answers. Anything other than an explicit Allow
//! (the request dropped, Stop pressed, the window closed) is a Deny.
use crate::run::{Notify, RunEvent};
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

/// Asks the human in the app. Never driven by model output.
pub struct GuiConfirmer {
    events: Sender<RunEvent>,
    notify: Notify,
    cancel: Arc<AtomicBool>,
    /// The window is minimized during actions: after an answer, wait for the
    /// UI to minimize it again before the step runs (or the next screenshot).
    hide: bool,
    settle: Duration,
    /// How often the cancel flag is checked while waiting.
    poll: Duration,
}

impl GuiConfirmer {
    pub fn new(
        events: Sender<RunEvent>,
        notify: Notify,
        cancel: Arc<AtomicBool>,
        hide: bool,
        settle: Duration,
    ) -> GuiConfirmer {
        GuiConfirmer {
            events,
            notify,
            cancel,
            hide,
            settle,
            poll: Duration::from_millis(50),
        }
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
        if self.hide && !self.cancelled() {
            std::thread::sleep(self.settle);
        }
        answer && !self.cancelled()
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
const UNTRUSTED_PREFIXES: [&str; 3] = ["model says:", "skill step:", "re-targeted by the model:"];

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

    #[test]
    fn waits_for_the_window_to_hide_after_an_answer() {
        let (c, rx, _) = confirmer(true);
        let start = Instant::now();
        assert!(ask(c, rx, |r| r.answer(true)));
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
        assert_eq!(p.details.len(), 2);
        assert!(p.details[0].starts_with("action:"));
        assert_eq!(
            p.untrusted,
            vec!["model says: press enter  now".to_string()]
        );
        let skill = "risky\n   action: {}\n   skill step: click Pay\n   (using recorded fallback point)\n   re-targeted by the model: moved";
        let p = ConfirmPrompt::parse(skill);
        assert_eq!(
            p.details,
            vec!["action: {}", "(using recorded fallback point)"]
        );
        assert_eq!(p.untrusted.len(), 2);
    }
}
