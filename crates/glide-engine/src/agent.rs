use crate::{map_action, parse_reply, system_prompt, AgentStep, ShotMap};
use glide_capture::{Capturer, Frame};
use glide_core::Action;
use glide_input::InputDriver;
use glide_models::{Message, ModelError, ModelProvider, ModelRequest, Part};
use glide_safety::{sanitize, strip_invisible, AuditEntry, AuditLog, Confirmer, Policy, Risk};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Clone, Copy)]
pub struct AgentOptions {
    pub max_steps: u32,
    pub max_side: u32,
    pub history: usize,
    /// Pause before the single retry of a transient model error.
    pub retry_backoff_ms: u64,
    /// Keep the downscaled shot each step was decided on in its `StepRecord`
    /// (needed to save a skill; costs memory, so off by default).
    pub keep_shots: bool,
}

impl Default for AgentOptions {
    fn default() -> Self {
        AgentOptions {
            max_steps: 30,
            max_side: 1280,
            history: 8,
            retry_backoff_ms: 2000,
            keep_shots: false,
        }
    }
}

/// `StepRecord::decision` of a step the policy allowed and ran.
pub const DECISION_ALLOWED: &str = "allowed";
/// `StepRecord::decision` of a risky step the user confirmed and ran.
pub const DECISION_CONFIRMED: &str = "confirmed";

fn has_point(a: &Action) -> bool {
    use glide_core::Target;
    matches!(
        a,
        Action::Click {
            target: Target::Point(_),
            ..
        } | Action::Scroll {
            target: Some(Target::Point(_)),
            ..
        } | Action::Drag {
            from: Target::Point(_),
            ..
        }
    )
}

#[derive(Debug, Clone)]
pub struct StepRecord {
    pub step: u32,
    pub thought: String,
    pub action: Action,
    pub decision: String,
    pub result: String,
    /// The shot (shot space) the decision was made on; only with `keep_shots`
    /// and only for actions with a point target.
    pub shot: Option<Arc<Frame>>,
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Done(String),
    MaxSteps,
    Cancelled,
}

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("screen capture failed: {0}")]
    Capture(String),
    #[error(transparent)]
    Model(#[from] ModelError),
    #[error("model output unusable after retry: {0}")]
    BadModelOutput(String),
}

pub struct Agent<'a> {
    pub capturer: &'a dyn Capturer,
    pub input: &'a mut dyn InputDriver,
    pub model: &'a dyn ModelProvider,
    pub policy: &'a Policy,
    pub confirmer: &'a mut dyn Confirmer,
    pub audit: Option<&'a mut AuditLog>,
    pub cancel: Arc<AtomicBool>,
    pub options: AgentOptions,
    pub on_step: &'a mut dyn FnMut(&StepRecord),
}

fn is_transient(e: &ModelError) -> bool {
    matches!(e, ModelError::Http(_))
        || matches!(e, ModelError::Api { status, .. } if *status == 429 || *status >= 500)
}

impl Agent<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    fn task_text(task: &str, history: &[StepRecord]) -> String {
        let mut s = format!("Task: {task}\n");
        if history.is_empty() {
            s.push_str("No steps taken yet.\n");
        } else {
            s.push_str("Recent steps (oldest first):\n");
            for r in history {
                let action = serde_json::to_string(&r.action).unwrap_or_default();
                s.push_str(&format!(
                    "{}. {} -> {} [{}; {}]\n",
                    r.step, r.thought, action, r.decision, r.result
                ));
            }
        }
        s.push_str("The current screenshot is attached. What is the next action?");
        s
    }

    async fn ask(
        &self,
        system: &str,
        text: String,
        png: Vec<u8>,
    ) -> Result<AgentStep, EngineError> {
        let mut parts = vec![Part::Text(text), Part::Png(png)];
        let req = ModelRequest {
            system: system.to_string(),
            messages: vec![Message::user(parts.clone())],
        };
        let reply = self.complete(&req).await?;
        match parse_reply(&reply) {
            Ok(step) => Ok(step),
            Err(first) => {
                parts.push(Part::Text(format!(
                    "Your previous reply was invalid ({first}). Reply with only the JSON object."
                )));
                let req = ModelRequest {
                    system: system.to_string(),
                    messages: vec![Message::user(parts)],
                };
                let reply = self.complete(&req).await?;
                parse_reply(&reply).map_err(|e| EngineError::BadModelOutput(e.to_string()))
            }
        }
    }

    /// One model call, retried once after a backoff on transient errors
    /// (network, 429, 5xx). Cancelling during the backoff skips the retry.
    async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError> {
        match self.model.complete(req).await {
            Err(e) if is_transient(&e) => {
                eprintln!(
                    "glide: model call failed ({}); retrying in {} ms",
                    sanitize(&e.to_string(), 500),
                    self.options.retry_backoff_ms
                );
                self.sleep_cancellable(self.options.retry_backoff_ms).await;
                if self.cancelled() {
                    return Err(e);
                }
                self.model.complete(req).await
            }
            other => other,
        }
    }

    async fn sleep_cancellable(&self, ms: u64) {
        let mut left = ms;
        while left > 0 && !self.cancelled() {
            let slice = left.min(50);
            tokio::time::sleep(Duration::from_millis(slice)).await;
            left -= slice;
        }
    }

    /// Audit a step that failed before producing an action, then hand back the error.
    fn fail(&mut self, step: u32, err: EngineError) -> EngineError {
        if let Some(log) = self.audit.as_deref_mut() {
            let entry = AuditEntry {
                step,
                thought: String::new(),
                action: None,
                risk: String::new(),
                decision: "error".into(),
                result: err.to_string(),
            };
            if let Err(e) = log.record(&entry) {
                eprintln!("glide: audit log write failed: {e}");
            }
        }
        err
    }

    fn report(&mut self, rec: StepRecord, risk: &str) {
        if let Some(log) = self.audit.as_deref_mut() {
            let entry = AuditEntry {
                step: rec.step,
                thought: rec.thought.clone(),
                action: Some(rec.action.clone()),
                risk: risk.to_string(),
                decision: rec.decision.clone(),
                result: rec.result.clone(),
            };
            if let Err(e) = log.record(&entry) {
                eprintln!("glide: audit log write failed: {e}");
            }
        }
        (self.on_step)(&rec);
    }

    pub async fn run(&mut self, task: &str) -> Result<Outcome, EngineError> {
        let mut history: Vec<StepRecord> = Vec::new();
        for step in 1..=self.options.max_steps {
            if self.cancelled() {
                return Ok(Outcome::Cancelled);
            }
            let screen = match self.capturer.capture_primary() {
                Ok(s) => s,
                Err(e) => return Err(self.fail(step, EngineError::Capture(e.to_string()))),
            };
            let shot = screen.frame.downscale_to_max(self.options.max_side);
            let map = match self.input.input_space() {
                Some((w, h)) => ShotMap::for_input_space(shot.width, shot.height, w, h),
                None => ShotMap::new(&screen, shot.width, shot.height),
            };
            let png = match shot.to_png() {
                Ok(p) => p,
                Err(e) => return Err(self.fail(step, EngineError::Capture(e.to_string()))),
            };
            let system = system_prompt(shot.width, shot.height);
            let start = history.len().saturating_sub(self.options.history);
            let text = Self::task_text(task, &history[start..]);
            let AgentStep { thought, action } = match self.ask(&system, text, png).await {
                Ok(s) => s,
                Err(e) => return Err(self.fail(step, e)),
            };

            // Only point actions need their shot (to cut a skill template).
            let kept: Option<Arc<Frame>> =
                (self.options.keep_shots && has_point(&action)).then(|| Arc::new(shot));

            if let Action::Done { summary } = &action {
                let summary = summary.clone();
                self.report(
                    StepRecord {
                        step,
                        thought,
                        action,
                        decision: "done".into(),
                        result: "ok".into(),
                        shot: kept,
                    },
                    "safe",
                );
                return Ok(Outcome::Done(summary));
            }

            let risk = self.policy.classify(&thought, &action);
            let (decision, execute) = match &risk {
                Risk::Safe => (DECISION_ALLOWED.to_string(), true),
                Risk::Deny(r) => (format!("denied: {r}"), false),
                Risk::Confirm(r) => {
                    let json = strip_invisible(&serde_json::to_string(&action).unwrap_or_default());
                    let said = sanitize(&thought, 200);
                    if self
                        .confirmer
                        .confirm(&format!("{r}\n   action: {json}\n   model says: {said}"))
                    {
                        (DECISION_CONFIRMED.to_string(), true)
                    } else {
                        ("declined by user".to_string(), false)
                    }
                }
            };

            if execute && self.cancelled() {
                let risk_label = match &risk {
                    Risk::Safe => "safe".to_string(),
                    Risk::Confirm(r) => format!("confirm: {r}"),
                    Risk::Deny(r) => format!("deny: {r}"),
                };
                self.report(
                    StepRecord {
                        step,
                        thought,
                        action,
                        decision: "cancelled by user".into(),
                        result: "not executed".into(),
                        shot: kept,
                    },
                    &risk_label,
                );
                return Ok(Outcome::Cancelled);
            }

            let result = if !execute {
                "not executed".to_string()
            } else if let Action::Wait { ms } = action {
                self.sleep_cancellable(ms).await;
                "ok".to_string()
            } else {
                match self.input.perform(&map_action(&action, &map)) {
                    Ok(()) => "ok".to_string(),
                    Err(e) => format!("error: {e}"),
                }
            };

            let risk_label = match &risk {
                Risk::Safe => "safe".to_string(),
                Risk::Confirm(r) => format!("confirm: {r}"),
                Risk::Deny(r) => format!("deny: {r}"),
            };
            let rec = StepRecord {
                step,
                thought,
                action,
                decision,
                result,
                shot: kept,
            };
            history.push(rec.clone());
            self.report(rec, &risk_label);
        }
        Ok(Outcome::MaxSteps)
    }
}
