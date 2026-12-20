//! Replaying a skill: per step capture → locate → (heal) → policy/confirm →
//! map → input → audit. No model calls unless a step needs healing.
use crate::{locate, make_target, Gray, Located, Skill, SkillError, Step, StepTarget};
use glide_a11y::A11yProvider;
use glide_capture::{Capturer, Frame};
use glide_core::{Action, Point, Target};
use glide_engine::{
    action_to_model, audit_targets, confirm_target_line, element_targets_allowed, map_action,
    parse_reply_in, resolve_targets, system_prompt_for, target_note, ModelStep, ShotMap, Touched,
    MAX_PROMPT_ELEMENTS,
};
use glide_input::InputDriver;
use glide_models::{Message, ModelProvider, ModelRequest, Part};
use glide_safety::{sanitize, strip_invisible, AuditEntry, AuditLog, Confirmer, Policy, Risk};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplayOptions {
    /// Long side of the screenshot (shot space) targets are matched in.
    pub max_side: u32,
    /// Ask the model to re-target a step whose template is not found.
    pub heal: bool,
    /// With `heal` off, click a lost target's recorded (scaled) point
    /// instead of failing the step.
    pub allow_fallback: bool,
    /// Pause between steps.
    pub step_delay_ms: u64,
    /// Running in a Wayland session: accessibility positions can't be
    /// trusted (the confirmation dialog says so).
    pub wayland_session: bool,
}

impl Default for ReplayOptions {
    fn default() -> Self {
        ReplayOptions {
            max_side: 1280,
            heal: true,
            allow_fallback: false,
            step_delay_ms: 300,
            wayland_session: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepOutcome {
    Executed,
    /// The model re-targeted the step: `from` is the recorded point, `to` the
    /// point used (shot space).
    Healed {
        from: [i32; 2],
        to: [i32; 2],
    },
    Skipped(String),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReplayReport {
    /// (1-based step number, intent, outcome, policy decision).
    pub steps: Vec<(usize, String, StepOutcome, String)>,
    /// The skill with healed steps re-targeted; `Some` only when at least one
    /// step was healed and the whole run succeeded.
    pub healed_skill: Option<Skill>,
}

impl ReplayReport {
    /// Every step reached ran (executed or healed); nothing failed or was skipped.
    pub fn succeeded(&self) -> bool {
        !self.steps.is_empty()
            && self
                .steps
                .iter()
                .all(|(_, _, o, _)| matches!(o, StepOutcome::Executed | StepOutcome::Healed { .. }))
    }

    /// The original (unbound) `template` with only the healed steps' action
    /// and target replaced, for `--update`. Params and `{{x}}` text are kept,
    /// and no bound value is written back. Errors unless the run succeeded
    /// with at least one healed step and `template` matches the replayed
    /// skill's shape; the result is checked with [`Skill::validate`].
    pub fn apply_heals(&self, template: &Skill) -> Result<Skill, SkillError> {
        let bad = |m: &str| Err(SkillError::Invalid(m.to_string()));
        if !self.succeeded() {
            return bad("the replay did not succeed; nothing to update");
        }
        let Some(healed) = &self.healed_skill else {
            return bad("no step was healed; nothing to update");
        };
        if template.steps.len() != healed.steps.len() {
            return bad("the skill file does not match the replayed skill");
        }
        let mut out = template.clone();
        for (n, _, outcome, _) in &self.steps {
            if let StepOutcome::Healed { .. } = outcome {
                let i = n.checked_sub(1).filter(|i| *i < out.steps.len());
                let Some(i) = i else {
                    return bad("step number out of range");
                };
                if std::mem::discriminant(&template.steps[i].action)
                    != std::mem::discriminant(&healed.steps[i].action)
                {
                    return bad("a healed step's action type differs from the skill file");
                }
                out.steps[i].action = healed.steps[i].action.clone();
                out.steps[i].target = healed.steps[i].target.clone();
            }
        }
        out.validate()?;
        Ok(out)
    }
}

#[derive(Debug, Error)]
pub enum ReplayError {
    #[error(transparent)]
    Skill(#[from] SkillError),
    #[error("screen capture failed: {0}")]
    Capture(String),
}

pub struct Replayer<'a> {
    pub capturer: &'a dyn Capturer,
    pub input: &'a mut dyn InputDriver,
    /// `None`: healing is unavailable.
    pub model: Option<&'a dyn ModelProvider>,
    pub policy: &'a Policy,
    pub confirmer: &'a mut dyn Confirmer,
    pub audit: Option<&'a mut AuditLog>,
    pub cancel: Arc<AtomicBool>,
    pub options: ReplayOptions,
    pub on_step: &'a mut dyn FnMut(usize, &Step, &StepOutcome),
    /// Accessibility tree of the focused window, if the platform has one:
    /// the policy also sees the element under each point (stricter only).
    pub a11y: Option<&'a dyn A11yProvider>,
}

/// How a step's action was resolved against the current screen.
struct Resolved {
    /// The action to run, in current shot space.
    action: Action,
    /// Set when the model re-targeted the step.
    heal: Option<Heal>,
    /// Set when the recorded fallback point was used (`--allow-fallback`).
    fallback: bool,
}

struct Heal {
    from: Point,
    to: Point,
    /// The step's new target, cut from the current shot at `to`.
    target: StepTarget,
    /// What the model said about it (untrusted).
    thought: String,
}

/// The point a step's target locates: a click's or scroll's point, or a
/// drag's start.
fn primary_point(a: &Action) -> Option<Point> {
    match a {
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
        } => Some(*p),
        _ => None,
    }
}

/// Every point target in `a`.
fn points(a: &Action) -> Vec<Point> {
    let mut out = Vec::new();
    let mut add = |t: &Target| {
        if let Target::Point(p) = t {
            out.push(*p);
        }
    };
    match a {
        Action::Click { target, .. } => add(target),
        Action::Scroll {
            target: Some(target),
            ..
        } => add(target),
        Action::Drag { from, to } => {
            add(from);
            add(to);
        }
        _ => {}
    }
    out
}

/// `a` with its primary point moved to `p`. A drag's end moves with it, so
/// the drag keeps its recorded length and direction.
fn move_to(a: &Action, p: Point) -> Action {
    let Some(old) = primary_point(a) else {
        return a.clone();
    };
    match a {
        Action::Click { button, count, .. } => Action::Click {
            target: Target::Point(p),
            button: *button,
            count: *count,
        },
        Action::Scroll { dx, dy, .. } => Action::Scroll {
            target: Some(Target::Point(p)),
            dx: *dx,
            dy: *dy,
        },
        Action::Drag { to, .. } => Action::Drag {
            from: Target::Point(p),
            to: match to {
                Target::Point(t) => Target::Point(Point {
                    x: t.x.saturating_add(p.x.saturating_sub(old.x)),
                    y: t.y.saturating_add(p.y.saturating_sub(old.y)),
                }),
                other => other.clone(),
            },
        },
        other => other.clone(),
    }
}

/// Merge a model's healing reply into the recorded action. Only the points
/// are taken from the model (a drag's both ends); everything else — button,
/// click count, scroll amounts — stays as recorded. `None` when the reply is
/// a different action type or has no point.
fn heal_into(original: &Action, reply: &Action) -> Option<Action> {
    match (original, reply) {
        (
            Action::Click { .. },
            Action::Click {
                target: Target::Point(p),
                ..
            },
        )
        | (
            Action::Scroll { .. },
            Action::Scroll {
                target: Some(Target::Point(p)),
                ..
            },
        ) => Some(move_to(original, *p)),
        (
            Action::Drag { .. },
            Action::Drag {
                from: Target::Point(f),
                to: Target::Point(t),
            },
        ) => Some(Action::Drag {
            from: Target::Point(*f),
            to: Target::Point(*t),
        }),
        _ => None,
    }
}

fn all_on_screen(a: &Action, shot: &Frame) -> bool {
    points(a).iter().all(|p| {
        p.x >= 0
            && p.y >= 0
            && (p.x as i64) < shot.width as i64
            && (p.y as i64) < shot.height as i64
    })
}

/// A located or fallback point is never clamped: off the shot fails the step.
fn check_on_screen(a: &Action, shot: &Frame) -> Result<(), String> {
    if all_on_screen(a, shot) {
        Ok(())
    } else {
        Err("point outside the screen".into())
    }
}

/// The recorded fallback point, scaled from the recording's shot size to the
/// current one.
fn scaled_fallback(t: &StepTarget, shot_w: u32, shot_h: u32) -> Point {
    let scale = |v: i32, cur: u32, rec: u32| (v as i64 * cur as i64 / rec.max(1) as i64) as i32;
    Point {
        x: scale(t.fallback_point[0], shot_w, t.shot_size[0]),
        y: scale(t.fallback_point[1], shot_h, t.shot_size[1]),
    }
}

/// Whether replaying `a` needs a screenshot: it has a point target.
pub fn needs_screen(a: &Action) -> bool {
    !points(a).is_empty()
}

/// Where a step's target is on the current shot.
enum Lookup {
    /// The step has no point to locate.
    NoPoint,
    Found(Point),
    /// Not found, ambiguous, or no template was recorded: `from` is the
    /// recorded point, `fallback` the recorded point scaled to this shot.
    Lost {
        from: Point,
        why: String,
        fallback: Point,
    },
}

fn lookup(step: &Step, gray: &Gray, shot: &Frame) -> Lookup {
    let Some(from) = primary_point(&step.action) else {
        return Lookup::NoPoint;
    };
    // A point step without a template (e.g. recorded while the screen was
    // changing) is treated like a lost target, never clicked blindly.
    let Some(target) = &step.target else {
        return Lookup::Lost {
            from,
            why: "no target template was recorded for this step".into(),
            fallback: from,
        };
    };
    let why = match locate(gray, target) {
        Located::Found { point, .. } => return Lookup::Found(point),
        Located::Ambiguous { best, second } => {
            format!("target is ambiguous (two matches, scores {best:.2} and {second:.2})")
        }
        Located::NotFound { best } => format!("target not found (best score {best:.2})"),
    };
    Lookup::Lost {
        from,
        why,
        fallback: scaled_fallback(target, shot.width, shot.height),
    }
}

/// Resolve one step against `shot` (shot space) with no model and no
/// fallback: a lost or missing target is an error. Steps without a point
/// pass through unchanged. Used where healing is off (the MCP `run_skill`).
pub fn locate_step(step: &Step, shot: &Frame) -> Result<Action, String> {
    if !needs_screen(&step.action) {
        return Ok(step.action.clone());
    }
    match lookup(step, &Gray::from_rgba(shot), shot) {
        Lookup::NoPoint => Ok(step.action.clone()),
        Lookup::Found(p) => Ok(move_to(&step.action, p)),
        Lookup::Lost { why, .. } => Err(format!("{why}; healing is off")),
    }
}

fn risk_label(risk: &Risk) -> String {
    match risk {
        Risk::Safe => "safe".to_string(),
        Risk::Confirm(r) => format!("confirm: {r}"),
        Risk::Deny(r) => format!("deny: {r}"),
    }
}

/// One finished step, for the audit log, the report and `on_step`.
struct Record<'s> {
    n: usize,
    step: &'s Step,
    action: Option<Action>,
    risk: String,
    outcome: StepOutcome,
    decision: String,
    result: String,
    /// The action in input coordinates, for point actions that ran or were judged.
    resolved: Option<Action>,
    /// Elements under the action's points, as the accessibility tree names them.
    targets: Vec<String>,
}

impl Replayer<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    async fn sleep_cancellable(&self, ms: u64) {
        let mut left = ms;
        while left > 0 && !self.cancelled() {
            let slice = left.min(50);
            tokio::time::sleep(Duration::from_millis(slice)).await;
            left -= slice;
        }
    }

    fn record(&mut self, report: &mut ReplayReport, r: Record<'_>) {
        if let Some(log) = self.audit.as_deref_mut() {
            let entry = AuditEntry {
                step: u32::try_from(r.n).unwrap_or(u32::MAX),
                thought: format!("[skill] {}", r.step.intent),
                action: r.action,
                risk: r.risk,
                decision: r.decision.clone(),
                result: r.result,
                resolved: r.resolved,
                targets: r.targets,
            };
            if let Err(e) = log.record(&entry) {
                eprintln!("glide: audit log write failed: {e}");
            }
        }
        (self.on_step)(r.n, r.step, &r.outcome);
        report
            .steps
            .push((r.n, r.step.intent.clone(), r.outcome, r.decision));
    }

    /// The elements under the action's points, from a fresh accessibility
    /// snapshot. Empty without a provider, for actions without points, or
    /// when the snapshot fails (one stderr note per run).
    fn touched(&self, action: &Action, map: &ShotMap, warned: &mut bool) -> Vec<Touched> {
        let Some(provider) = self.a11y else {
            return Vec::new();
        };
        if points(action).is_empty() {
            return Vec::new();
        }
        match provider.snapshot(MAX_PROMPT_ELEMENTS.saturating_mul(4)) {
            // Skills carry points only; element targets are never resolved here.
            Ok(tree) => resolve_targets(action, Some(&tree), map, false)
                .map(|(_, t)| t)
                .unwrap_or_default(),
            Err(e) => {
                if !*warned {
                    *warned = true;
                    eprintln!(
                        "glide: no accessibility tree ({}); skill steps are checked against their intent only",
                        sanitize(&e.to_string(), 300)
                    );
                }
                Vec::new()
            }
        }
    }

    /// Record a step that stopped the run before anything was executed.
    fn fail(&mut self, report: &mut ReplayReport, n: usize, step: &Step, why: String) {
        self.record(
            report,
            Record {
                n,
                step,
                action: Some(step.action.clone()),
                risk: String::new(),
                outcome: StepOutcome::Failed(why.clone()),
                decision: "failed".into(),
                result: why,
                resolved: None,
                targets: Vec::new(),
            },
        );
    }

    /// Point the step's action at its target on the current shot: locate the
    /// template; if it is lost (or was never recorded), heal with the model,
    /// fall back to the recorded point, or fail.
    async fn resolve(&self, n: usize, step: &Step, shot: &Frame) -> Result<Resolved, String> {
        let gray = Gray::from_rgba(shot);
        let (from, why, fallback) = match lookup(step, &gray, shot) {
            Lookup::NoPoint => {
                return Ok(Resolved {
                    action: step.action.clone(),
                    heal: None,
                    fallback: false,
                })
            }
            Lookup::Found(point) => {
                let action = move_to(&step.action, point);
                check_on_screen(&action, shot)?;
                return Ok(Resolved {
                    action,
                    heal: None,
                    fallback: false,
                });
            }
            Lookup::Lost {
                from,
                why,
                fallback,
            } => (from, why, fallback),
        };
        if self.options.heal {
            return match self.model {
                Some(model) => self.heal(model, step, shot, &gray, from).await,
                None => Err(format!("{why}; no model is available to heal it")),
            };
        }
        if self.options.allow_fallback {
            eprintln!(
                "glide: step {n}: {why}; using the recorded point ({}, {})",
                fallback.x, fallback.y
            );
            let action = move_to(&step.action, fallback);
            check_on_screen(&action, shot)?;
            return Ok(Resolved {
                action,
                heal: None,
                fallback: true,
            });
        }
        Err(format!("{why}; healing is off"))
    }

    /// Ask the model for the equivalent action on the current screen. Only a
    /// reply of the same action type is accepted.
    async fn heal(
        &self,
        model: &dyn ModelProvider,
        step: &Step,
        shot: &Frame,
        gray: &Gray,
        from: Point,
    ) -> Result<Resolved, String> {
        let png = shot
            .to_png()
            .map_err(|e| format!("healing: screenshot encode failed: {e}"))?;
        // The model reads and answers in its own coordinate space; its reply
        // is converted back to shot pixels as it is parsed.
        let space = model.coord_space();
        let shown = action_to_model(&step.action, space, shot.width, shot.height);
        let original = serde_json::to_string(&shown).unwrap_or_default();
        // JSON-quoted, so the untrusted intent can't break out of its quotes.
        let intent = serde_json::to_string(&step.intent).unwrap_or_default();
        let text = format!(
            "Replay a recorded step. Intent: {intent}. The original action was {original}. \
             Return the equivalent action for the current screen (same type), or done if the \
             target is absent."
        );
        let req = ModelRequest {
            system: system_prompt_for(shot.width, shot.height, false, space),
            messages: vec![Message::user(vec![Part::Text(text), Part::Png(png)])],
        };
        let reply = model
            .complete(&req)
            .await
            .map_err(|e| format!("healing failed: {}", sanitize(&e.to_string(), 300)))?;
        let ModelStep {
            thought, action, ..
        } = parse_reply_in(&reply, space, shot.width, shot.height)
            .map_err(|e| format!("healing reply unusable: {}", sanitize(&e.to_string(), 300)))?;
        if let Action::Done { summary } = &action {
            return Err(format!(
                "healing: the model reports the target is absent: {}",
                sanitize(summary, 200)
            ));
        }
        let healed = heal_into(&step.action, &action).ok_or_else(|| {
            format!(
                "healing returned a different action ({}); expected the recorded type",
                sanitize(&serde_json::to_string(&action).unwrap_or_default(), 200)
            )
        })?;
        if !all_on_screen(&healed, shot) {
            return Err("healing returned a point outside the screen".into());
        }
        let to = primary_point(&healed).ok_or("healing returned no point")?;
        let target = make_target(gray, to).map_err(|e| format!("healing: {e}"))?;
        Ok(Resolved {
            fallback: false,
            action: healed,
            heal: Some(Heal {
                from,
                to,
                target,
                thought,
            }),
        })
    }

    pub async fn run(&mut self, skill: &Skill) -> Result<ReplayReport, ReplayError> {
        // Only concrete skills replay: params must already be bound.
        skill.validate_bound()?;
        let mut report = ReplayReport {
            steps: Vec::new(),
            healed_skill: None,
        };
        let mut updated = skill.clone();
        let mut any_healed = false;
        let mut a11y_warned = false;
        let last = skill.steps.len();

        for (i, step) in skill.steps.iter().enumerate() {
            let n = i + 1;
            if self.cancelled() {
                self.record(
                    &mut report,
                    Record {
                        n,
                        step,
                        action: Some(step.action.clone()),
                        risk: String::new(),
                        outcome: StepOutcome::Skipped("cancelled by user".into()),
                        decision: "cancelled by user".into(),
                        result: "not executed".into(),
                        resolved: None,
                        targets: Vec::new(),
                    },
                );
                break;
            }

            // Only steps with a point need the screen; key, type and wait
            // steps never capture.
            let mut used_fallback = false;
            let (action, heal, map) = if needs_screen(&step.action) {
                let screen = match self.capturer.capture_primary() {
                    Ok(s) => s,
                    Err(e) => {
                        let err = ReplayError::Capture(e.to_string());
                        self.fail(&mut report, n, step, err.to_string());
                        return Err(err);
                    }
                };
                let shot = screen.frame.downscale_to_max(self.options.max_side);
                let map = match self.input.input_space() {
                    Some((w, h)) => ShotMap::for_input_space(shot.width, shot.height, w, h),
                    None => ShotMap::new(&screen, shot.width, shot.height),
                };
                match self.resolve(n, step, &shot).await {
                    Ok(Resolved {
                        action,
                        heal,
                        fallback,
                    }) => {
                        used_fallback = fallback;
                        (action, heal, Some(map))
                    }
                    Err(why) => {
                        self.fail(&mut report, n, step, why);
                        break;
                    }
                }
            } else {
                (step.action.clone(), None, None)
            };

            if let Action::Done { .. } = &action {
                self.record(
                    &mut report,
                    Record {
                        n,
                        step,
                        action: Some(action),
                        risk: "safe".into(),
                        outcome: StepOutcome::Executed,
                        decision: "done".into(),
                        result: "ok".into(),
                        resolved: None,
                        targets: Vec::new(),
                    },
                );
                break;
            }

            if let Err(e) = action.validate() {
                self.fail(&mut report, n, step, format!("invalid action: {e}"));
                break;
            }

            // The policy also sees the element under each point, as the
            // accessibility tree names it (stricter only).
            let touched = match &map {
                Some(m) => self.touched(&action, m, &mut a11y_warned),
                None => Vec::new(),
            };
            let resolved = map.as_ref().map(|m| map_action(&action, m));
            let targets = audit_targets(&touched);

            // The skill is untrusted, like a model: the intent is the thought.
            // A healed step is also judged on what the model said (stricter only).
            let judged = match &heal {
                Some(h) => format!("{} {}", step.intent, h.thought),
                None => step.intent.clone(),
            };
            let judged = format!("{judged}{}", target_note(&touched));
            let risk = self.policy.classify(&judged, &action);
            let (decision, execute) = match &risk {
                Risk::Safe => ("allowed".to_string(), true),
                Risk::Deny(r) => (format!("denied: {r}"), false),
                Risk::Confirm(r) => {
                    let json = strip_invisible(&serde_json::to_string(&action).unwrap_or_default());
                    let positions_trusted = element_targets_allowed(
                        self.options.wayland_session,
                        self.input.input_space().is_some(),
                    );
                    let target = confirm_target_line(&touched, positions_trusted);
                    let mut q = format!(
                        "{r}\n   action: {json}{target}\n   skill step: {}",
                        sanitize(&step.intent, 200)
                    );
                    if used_fallback {
                        q.push_str("\n   (using recorded fallback point)");
                    }
                    if let Some(h) = &heal {
                        q.push_str(&format!(
                            "\n   re-targeted by the model: {}",
                            sanitize(&h.thought, 200)
                        ));
                    }
                    if self.confirmer.confirm(&q) {
                        ("confirmed".to_string(), true)
                    } else {
                        ("declined by user".to_string(), false)
                    }
                }
            };

            if !execute {
                self.record(
                    &mut report,
                    Record {
                        n,
                        step,
                        action: Some(action),
                        risk: risk_label(&risk),
                        outcome: StepOutcome::Failed(decision.clone()),
                        decision,
                        result: "not executed".into(),
                        resolved,
                        targets,
                    },
                );
                break;
            }

            if self.cancelled() {
                self.record(
                    &mut report,
                    Record {
                        n,
                        step,
                        action: Some(action),
                        risk: risk_label(&risk),
                        outcome: StepOutcome::Skipped("cancelled by user".into()),
                        decision: "cancelled by user".into(),
                        result: "not executed".into(),
                        resolved,
                        targets,
                    },
                );
                break;
            }

            let result = if let Action::Wait { ms } = action {
                self.sleep_cancellable(ms).await;
                Ok(())
            } else {
                let mapped = match &map {
                    Some(m) => map_action(&action, m),
                    None => action.clone(),
                };
                self.input
                    .perform(&mapped)
                    .map_err(|e| format!("input error: {e}"))
            };

            let outcome = match (&result, &heal) {
                (Err(e), _) => StepOutcome::Failed(e.clone()),
                (Ok(_), Some(h)) => StepOutcome::Healed {
                    from: [h.from.x, h.from.y],
                    to: [h.to.x, h.to.y],
                },
                (Ok(_), None) => StepOutcome::Executed,
            };
            let result = match (result, &heal) {
                (Ok(()), Some(h)) => Ok(format!(
                    "ok (healed from ({}, {}) to ({}, {}); model says: {})",
                    h.from.x,
                    h.from.y,
                    h.to.x,
                    h.to.y,
                    sanitize(&h.thought, 200)
                )),
                (Ok(()), None) => Ok("ok".to_string()),
                (Err(e), _) => Err(e),
            };
            if let (Ok(_), Some(h)) = (&result, heal) {
                // Healing never runs silently.
                eprintln!(
                    "glide: step {n} healed: target moved from ({}, {}) to ({}, {})",
                    h.from.x, h.from.y, h.to.x, h.to.y
                );
                updated.steps[i].action = action.clone();
                updated.steps[i].target = Some(h.target);
                any_healed = true;
            }
            let failed = result.is_err();
            self.record(
                &mut report,
                Record {
                    n,
                    step,
                    action: Some(action),
                    risk: risk_label(&risk),
                    outcome,
                    decision,
                    result: result.unwrap_or_else(|e| e),
                    resolved,
                    targets,
                },
            );
            if failed {
                break;
            }
            if n < last {
                self.sleep_cancellable(self.options.step_delay_ms).await;
            }
        }

        if any_healed && report.succeeded() {
            report.healed_skill = Some(updated);
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locate::test_images::{button, paste, scene, shifted, to_frame};
    use crate::ParamSpec;
    use async_trait::async_trait;
    use glide_capture::FakeCapturer;
    use glide_core::{Key, MouseButton};
    use glide_input::{InputError, RecordingDriver};
    use glide_models::ModelError;
    use glide_safety::ScriptedConfirmer;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    /// Returns canned replies in order and records every request.
    struct Scripted {
        replies: Mutex<Vec<String>>,
        requests: Mutex<Vec<ModelRequest>>,
    }

    impl Scripted {
        fn new(replies: &[&str]) -> Self {
            Scripted {
                replies: Mutex::new(replies.iter().rev().map(|s| s.to_string()).collect()),
                requests: Mutex::new(vec![]),
            }
        }
        fn calls(&self) -> usize {
            self.requests.lock().unwrap().len()
        }
    }

    #[async_trait]
    impl ModelProvider for Scripted {
        fn name(&self) -> &str {
            "scripted"
        }
        async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError> {
            self.requests.lock().unwrap().push(req.clone());
            self.replies
                .lock()
                .unwrap()
                .pop()
                .ok_or(ModelError::BadResponse("script exhausted".into()))
        }
    }

    /// A recording driver with its own (portal-like) coordinate space.
    struct SpaceDriver {
        inner: RecordingDriver,
        space: (u32, u32),
    }

    impl InputDriver for SpaceDriver {
        fn perform(&mut self, action: &Action) -> Result<(), InputError> {
            self.inner.perform(action)
        }
        fn input_space(&self) -> Option<(u32, u32)> {
            Some(self.space)
        }
    }

    fn opts() -> ReplayOptions {
        ReplayOptions {
            step_delay_ms: 0,
            ..ReplayOptions::default()
        }
    }

    fn click_at(x: i32, y: i32) -> Action {
        Action::Click {
            target: Target::Point(Point { x, y }),
            button: MouseButton::Left,
            count: 1,
        }
    }

    fn step(intent: &str, action: Action) -> Step {
        Step {
            intent: intent.into(),
            action,
            target: None,
        }
    }

    /// A click step recorded on `shot` at `p`, with its template.
    fn click_step(intent: &str, shot: &Gray, p: Point) -> Step {
        Step {
            intent: intent.into(),
            action: click_at(p.x, p.y),
            target: Some(make_target(shot, p).unwrap()),
        }
    }

    fn skill(steps: Vec<Step>) -> Skill {
        Skill {
            name: "test".into(),
            description: String::new(),
            params: BTreeMap::new(),
            steps,
            version: 1,
        }
    }

    struct Run {
        result: Result<ReplayReport, ReplayError>,
        seen: Vec<(usize, StepOutcome)>,
        asked: Vec<String>,
    }

    struct Setup<'m> {
        frames: Vec<Gray>,
        model: Option<&'m dyn ModelProvider>,
        answers: Vec<bool>,
        options: ReplayOptions,
        audit: Option<AuditLog>,
        cancel_after: Option<usize>,
        cancel_after_ms: Option<u64>,
        a11y: Option<glide_a11y::FakeProvider>,
    }

    impl<'m> Setup<'m> {
        fn new(frame: Gray) -> Self {
            Setup {
                frames: vec![frame],
                model: None,
                answers: vec![],
                options: opts(),
                audit: None,
                cancel_after: None,
                cancel_after_ms: None,
                a11y: None,
            }
        }

        async fn run(
            mut self,
            input: &mut dyn InputDriver,
            skill: &Skill,
        ) -> (Run, Option<AuditLog>) {
            let capturer = FakeCapturer::sequence(self.frames.iter().map(to_frame).collect());
            let policy = Policy::default();
            let mut confirmer = ScriptedConfirmer::new(self.answers);
            let cancel = Arc::new(AtomicBool::new(false));
            let flag = cancel.clone();
            let cancel_after = self.cancel_after;
            if let Some(ms) = self.cancel_after_ms {
                let f = cancel.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                    f.store(true, Ordering::SeqCst);
                });
            }
            let mut seen = vec![];
            let mut on_step = |n: usize, _: &Step, o: &StepOutcome| {
                seen.push((n, o.clone()));
                if cancel_after == Some(n) {
                    flag.store(true, Ordering::SeqCst);
                }
            };
            let result = Replayer {
                capturer: &capturer,
                input,
                model: self.model,
                policy: &policy,
                confirmer: &mut confirmer,
                audit: self.audit.as_mut(),
                cancel,
                options: self.options,
                on_step: &mut on_step,
                a11y: self.a11y.as_ref().map(|p| p as &dyn A11yProvider),
            }
            .run(skill)
            .await;
            (
                Run {
                    result,
                    seen,
                    asked: confirmer.asked,
                },
                self.audit,
            )
        }
    }

    fn outcomes(r: &ReplayReport) -> Vec<StepOutcome> {
        r.steps.iter().map(|(_, _, o, _)| o.clone()).collect()
    }

    fn near(a: &Action, x: i32, y: i32, tol: i32) -> bool {
        match a {
            Action::Click {
                target: Target::Point(p),
                ..
            } => (p.x - x).abs() <= tol && (p.y - y).abs() <= tol,
            _ => false,
        }
    }

    fn healed_click(x: i32, y: i32) -> String {
        format!(
            r#"{{"thought":"the button moved","action":{{"type":"click","target":{{"kind":"point","x":{x},"y":{y}}}}}}}"#
        )
    }

    #[tokio::test]
    async fn clicks_the_shifted_spot_in_screen_coordinates() {
        let recorded = scene(640, 360, 7);
        let p = Point { x: 222, y: 141 };
        let s = skill(vec![click_step("open the menu", &recorded, p)]);
        let model = Scripted::new(&[]);
        let mut input = SpaceDriver {
            inner: RecordingDriver::new(),
            space: (1280, 720),
        };
        let mut setup = Setup::new(shifted(&recorded, 37, -12, 99));
        setup.model = Some(&model);
        let (run, _) = setup.run(&mut input, &s).await;
        let report = run.result.unwrap();
        assert_eq!(outcomes(&report), vec![StepOutcome::Executed]);
        assert!(report.succeeded());
        assert_eq!(report.healed_skill, None);
        assert_eq!(model.calls(), 0, "no model calls without healing");
        assert_eq!(input.inner.performed.len(), 1);
        let (x, y) = ((p.x + 37) * 2, (p.y - 12) * 2);
        assert!(
            near(&input.inner.performed[0], x, y, 2),
            "{:?}",
            input.inner.performed
        );
    }

    #[tokio::test]
    async fn types_bound_param_text() {
        let mut params = BTreeMap::new();
        params.insert(
            "name".to_string(),
            ParamSpec {
                description: String::new(),
                default: None,
            },
        );
        let template = Skill {
            params,
            ..skill(vec![step(
                "type the name {{name}}",
                Action::Type {
                    text: "Hello {{name}}".into(),
                },
            )])
        };
        let mut args = BTreeMap::new();
        args.insert("name".to_string(), "Ada {{x}}".to_string());
        let bound = template.bind(&args).unwrap();
        let mut input = RecordingDriver::new();
        let (run, _) = Setup::new(scene(64, 64, 1)).run(&mut input, &bound).await;
        assert!(run.result.unwrap().succeeded());
        assert_eq!(
            input.performed,
            vec![Action::Type {
                text: "Hello Ada {{x}}".into()
            }]
        );
    }

    #[tokio::test]
    async fn unbound_skill_is_rejected() {
        let mut params = BTreeMap::new();
        params.insert(
            "name".to_string(),
            ParamSpec {
                description: String::new(),
                default: None,
            },
        );
        let template = Skill {
            params,
            ..skill(vec![step(
                "x",
                Action::Type {
                    text: "{{name}}".into(),
                },
            )])
        };
        let mut input = RecordingDriver::new();
        let (run, _) = Setup::new(scene(64, 64, 1))
            .run(&mut input, &template)
            .await;
        assert!(matches!(run.result, Err(ReplayError::Skill(_))));
        assert!(input.performed.is_empty());
    }

    #[tokio::test]
    async fn not_found_without_model_fails_and_clicks_nothing() {
        let recorded = scene(640, 360, 98765);
        let s = skill(vec![
            click_step("press OK", &recorded, Point { x: 320, y: 180 }),
            step("then type", Action::Type { text: "x".into() }),
        ]);
        let mut input = RecordingDriver::new();
        let (run, _) = Setup::new(scene(640, 360, 1234)).run(&mut input, &s).await;
        let report = run.result.unwrap();
        assert_eq!(report.steps.len(), 1, "the run stops at the failed step");
        assert!(matches!(&report.steps[0].2, StepOutcome::Failed(m) if m.contains("not found")));
        assert!(!report.succeeded());
        assert!(input.performed.is_empty());
        assert_eq!(run.seen.len(), 1);
    }

    #[tokio::test]
    async fn no_heal_fails_unless_fallback_is_allowed() {
        let recorded = scene(640, 360, 98765);
        let s = skill(vec![click_step(
            "press OK",
            &recorded,
            Point { x: 320, y: 180 },
        )]);
        let model = Scripted::new(&[&healed_click(1, 1)]);

        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(scene(640, 360, 1234));
        setup.model = Some(&model);
        setup.options.heal = false;
        let (run, _) = setup.run(&mut input, &s).await;
        assert!(!run.result.unwrap().succeeded());
        assert!(input.performed.is_empty());
        assert_eq!(model.calls(), 0, "--no-heal never calls the model");

        // The current shot is half the recorded size: the fallback point scales.
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(scene(320, 180, 1234));
        setup.model = Some(&model);
        setup.options.heal = false;
        setup.options.allow_fallback = true;
        let (run, _) = setup.run(&mut input, &s).await;
        assert!(run.result.unwrap().succeeded());
        assert_eq!(input.performed, vec![click_at(160, 90)]);
        assert_eq!(model.calls(), 0);
    }

    #[tokio::test]
    async fn not_found_heals_with_the_model() {
        let recorded = scene(640, 360, 98765);
        let current = scene(640, 360, 1234);
        let p = Point { x: 320, y: 180 };
        let s = skill(vec![
            click_step("press OK", &recorded, p),
            step("type", Action::Type { text: "hi".into() }),
        ]);
        let model = Scripted::new(&[&healed_click(300, 200)]);
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(current.clone());
        setup.model = Some(&model);
        let (run, _) = setup.run(&mut input, &s).await;
        let report = run.result.unwrap();
        let healed = StepOutcome::Healed {
            from: [320, 180],
            to: [300, 200],
        };
        assert_eq!(
            outcomes(&report),
            vec![healed.clone(), StepOutcome::Executed]
        );
        assert_eq!(run.seen[0], (1, healed));
        assert_eq!(
            input.performed,
            vec![click_at(300, 200), Action::Type { text: "hi".into() }]
        );

        // One model call, with the intent, the original action and a screenshot.
        assert_eq!(model.calls(), 1);
        let req = model.requests.lock().unwrap()[0].clone();
        assert!(req.system.contains("640x360"));
        let parts = &req.messages[0].parts;
        let Part::Text(text) = &parts[0] else {
            panic!("expected text first")
        };
        assert!(text.contains("Intent: \"press OK\""), "{text}");
        assert!(text.contains("\"x\":320"), "{text}");
        assert!(text.contains("same type"), "{text}");
        assert!(matches!(&parts[1], Part::Png(png) if !png.is_empty()));

        let updated = report.healed_skill.expect("healed skill");
        assert_eq!(updated.steps[0].action, click_at(300, 200));
        assert_eq!(
            updated.steps[0].target,
            Some(make_target(&current, Point { x: 300, y: 200 }).unwrap())
        );
        assert_eq!(updated.steps[1], s.steps[1]);
    }

    /// A scripted model pointing in Gemini's normalized 0-1000 space.
    struct Normalized(Scripted);

    #[async_trait]
    impl ModelProvider for Normalized {
        fn name(&self) -> &str {
            "normalized"
        }
        fn coord_space(&self) -> glide_models::CoordSpace {
            glide_models::CoordSpace::Normalized1000
        }
        async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError> {
            self.0.complete(req).await
        }
    }

    #[tokio::test]
    async fn normalized_model_heals_in_0_1000() {
        let recorded = scene(640, 360, 98765);
        let current = scene(640, 360, 1234);
        let s = skill(vec![click_step(
            "press OK",
            &recorded,
            Point { x: 320, y: 180 },
        )]);
        // (469,556) in 0-1000 on a 640x360 shot: 469*639/1000 = 299.7, 556*359/1000 = 199.6.
        let model = Normalized(Scripted::new(&[&healed_click(469, 556)]));
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(current.clone());
        setup.model = Some(&model);
        let (run, _) = setup.run(&mut input, &s).await;
        let report = run.result.unwrap();
        assert_eq!(
            outcomes(&report),
            vec![StepOutcome::Healed {
                from: [320, 180],
                to: [300, 200],
            }]
        );
        assert_eq!(input.performed, vec![click_at(300, 200)]);
        assert_eq!(
            report.healed_skill.unwrap().steps[0].action,
            click_at(300, 200)
        );
        // The prompt and the original action are in the model's space.
        let req = model.0.requests.lock().unwrap()[0].clone();
        assert!(req.system.contains("0 to 1000"), "{}", req.system);
        let Part::Text(text) = &req.messages[0].parts[0] else {
            panic!("expected text first")
        };
        // (320,180) shot px is (501,501) in 0-1000.
        assert!(text.contains("\"x\":501,\"y\":501"), "{text}");

        // Out-of-range normalized points are an unusable reply.
        let model = Normalized(Scripted::new(&[&healed_click(1001, 5)]));
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(current);
        setup.model = Some(&model);
        let (run, _) = setup.run(&mut input, &s).await;
        assert!(
            matches!(&run.result.unwrap().steps[0].2, StepOutcome::Failed(m) if m.contains("0-1000")),
        );
        assert!(input.performed.is_empty());
    }

    #[tokio::test]
    async fn healing_to_another_action_type_fails() {
        let recorded = scene(640, 360, 98765);
        let s = skill(vec![click_step(
            "press OK",
            &recorded,
            Point { x: 320, y: 180 },
        )]);
        let model = Scripted::new(&[r#"{"thought":"x","action":{"type":"type","text":"rm -rf"}}"#]);
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(scene(640, 360, 1234));
        setup.model = Some(&model);
        let (run, _) = setup.run(&mut input, &s).await;
        let report = run.result.unwrap();
        assert!(matches!(&report.steps[0].2, StepOutcome::Failed(_)));
        assert_eq!(report.healed_skill, None);
        assert!(input.performed.is_empty());
    }

    #[tokio::test]
    async fn healing_that_reports_done_fails() {
        let recorded = scene(640, 360, 98765);
        let s = skill(vec![click_step(
            "press OK",
            &recorded,
            Point { x: 320, y: 180 },
        )]);
        let model = Scripted::new(&[r#"{"action":{"type":"done","summary":"no OK button"}}"#]);
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(scene(640, 360, 1234));
        setup.model = Some(&model);
        let (run, _) = setup.run(&mut input, &s).await;
        assert!(
            matches!(&run.result.unwrap().steps[0].2, StepOutcome::Failed(m) if m.contains("absent"))
        );
        assert!(input.performed.is_empty());
    }

    #[tokio::test]
    async fn declined_risky_step_fails_and_stops() {
        let s = skill(vec![
            step(
                "delete the file",
                Action::Key {
                    combo: vec![Key::Delete],
                },
            ),
            step("type", Action::Type { text: "x".into() }),
        ]);
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(scene(64, 64, 1));
        setup.answers = vec![false];
        let (run, _) = setup.run(&mut input, &s).await;
        let report = run.result.unwrap();
        assert_eq!(report.steps.len(), 1);
        assert!(matches!(&report.steps[0].2, StepOutcome::Failed(_)));
        assert_eq!(report.steps[0].3, "declined by user");
        assert!(input.performed.is_empty());
        assert_eq!(run.asked.len(), 1);
        // Trusted reason and action first, the skill's text last.
        let q = &run.asked[0];
        assert!(q.starts_with("mentions \"delete\""), "{q}");
        assert!(
            q.find("action:").unwrap() < q.find("delete the file").unwrap(),
            "{q}"
        );
    }

    #[tokio::test]
    async fn confirmed_risky_step_runs() {
        let s = skill(vec![step(
            "delete the file",
            Action::Key {
                combo: vec![Key::Delete],
            },
        )]);
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(scene(64, 64, 1));
        setup.answers = vec![true];
        let (run, _) = setup.run(&mut input, &s).await;
        let report = run.result.unwrap();
        assert!(report.succeeded());
        assert_eq!(report.steps[0].3, "confirmed");
        assert_eq!(input.performed.len(), 1);
    }

    #[tokio::test]
    async fn cancel_before_step_two_stops_after_step_one() {
        let s = skill(vec![
            step("one", Action::Type { text: "a".into() }),
            step("two", Action::Type { text: "b".into() }),
        ]);
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(scene(64, 64, 1));
        setup.cancel_after = Some(1);
        let (run, _) = setup.run(&mut input, &s).await;
        let report = run.result.unwrap();
        assert_eq!(input.performed, vec![Action::Type { text: "a".into() }]);
        assert!(!report.succeeded());
        assert!(matches!(
            report.steps.last().unwrap().2,
            StepOutcome::Skipped(_)
        ));
    }

    #[tokio::test]
    async fn ambiguous_match_goes_to_healing() {
        let mut shot = scene(640, 360, 5);
        let mut panel = Gray::new(80, 80, vec![235; 80 * 80]).unwrap();
        paste(&mut panel, &button(), 10, 26);
        paste(&mut shot, &panel, 100, 60);
        paste(&mut shot, &panel, 420, 250);
        let s = skill(vec![click_step(
            "press the button",
            &shot,
            Point { x: 140, y: 100 },
        )]);
        let target = s.steps[0].target.as_ref().unwrap();
        assert!(matches!(locate(&shot, target), Located::Ambiguous { .. }));
        let model = Scripted::new(&[&healed_click(460, 290)]);
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(shot);
        setup.model = Some(&model);
        let (run, _) = setup.run(&mut input, &s).await;
        let report = run.result.unwrap();
        assert_eq!(model.calls(), 1);
        assert_eq!(
            outcomes(&report),
            vec![StepOutcome::Healed {
                from: [140, 100],
                to: [460, 290]
            }]
        );
        assert_eq!(input.performed, vec![click_at(460, 290)]);
    }

    #[tokio::test]
    async fn done_ends_the_run_successfully() {
        let s = skill(vec![
            step(
                "finish",
                Action::Done {
                    summary: "ok".into(),
                },
            ),
            step("never", Action::Type { text: "x".into() }),
        ]);
        let mut input = RecordingDriver::new();
        let (run, _) = Setup::new(scene(64, 64, 1)).run(&mut input, &s).await;
        let report = run.result.unwrap();
        assert!(report.succeeded());
        assert_eq!(report.steps.len(), 1);
        assert!(input.performed.is_empty());
    }

    /// A tree whose "Delete account" button covers the click at (222, 141).
    fn risky_tree() -> glide_a11y::ElementTree {
        glide_a11y::ElementTree {
            app: "Settings".into(),
            elements: vec![glide_a11y::element(
                "push button",
                "Delete account",
                glide_core::Rect {
                    x: 200,
                    y: 120,
                    w: 60,
                    h: 40,
                },
                &[0, 1],
            )],
            truncated: false,
        }
    }

    #[tokio::test]
    async fn point_on_risky_element_asks_and_names_it() {
        let dir = unique_dir("a11y");
        let recorded = scene(640, 360, 7);
        let p = Point { x: 222, y: 141 };
        let s = skill(vec![click_step("open the menu", &recorded, p)]);
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(recorded);
        setup.answers = vec![false];
        setup.a11y = Some(glide_a11y::FakeProvider::new(risky_tree()));
        setup.audit = Some(AuditLog::create(&dir).unwrap());
        let (run, log) = setup.run(&mut input, &s).await;
        let report = run.result.unwrap();
        assert_eq!(report.steps[0].3, "declined by user");
        assert!(input.performed.is_empty());
        assert_eq!(run.asked.len(), 1);
        let q = &run.asked[0];
        assert!(q.starts_with("mentions \"delete\""), "{q}");
        assert!(
            q.contains("target (element under the point, as reported by the app): push button \"Delete account\""),
            "{q}"
        );
        let content = std::fs::read_to_string(log.unwrap().path()).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let line: serde_json::Value =
            serde_json::from_str(content.lines().next().unwrap()).unwrap();
        assert_eq!(line["targets"][0], "push button \"Delete account\"");
        assert_eq!(line["resolved"]["target"]["x"], 222);
    }

    #[tokio::test]
    async fn failing_provider_still_runs_point_steps() {
        let recorded = scene(640, 360, 7);
        let p = Point { x: 222, y: 141 };
        let s = skill(vec![click_step("open the menu", &recorded, p)]);
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(recorded);
        setup.a11y = Some(glide_a11y::FakeProvider::failing());
        let (run, _) = setup.run(&mut input, &s).await;
        assert!(run.result.unwrap().succeeded());
        assert_eq!(input.performed.len(), 1);
        assert!(run.asked.is_empty());
    }

    #[tokio::test]
    async fn audit_thought_is_the_tagged_intent() {
        let dir = unique_dir("audit");
        let s = skill(vec![step(
            "type hello",
            Action::Type {
                text: "hello".into(),
            },
        )]);
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(scene(64, 64, 1));
        setup.audit = Some(AuditLog::create(&dir).unwrap());
        let (run, log) = setup.run(&mut input, &s).await;
        assert!(run.result.unwrap().succeeded());
        let content = std::fs::read_to_string(log.unwrap().path()).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let lines: Vec<serde_json::Value> = content
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["thought"], "[skill] type hello");
        assert_eq!(lines[0]["decision"], "allowed");
        assert_eq!(lines[0]["result"], "ok");
    }

    /// A fresh temp dir per call, so parallel tests never share one.
    fn unique_dir(tag: &str) -> std::path::PathBuf {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "glide-skill-{tag}-{}-{nanos}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ))
    }

    async fn heal_once(
        s: &Skill,
        reply: &str,
        answers: Vec<bool>,
    ) -> (Run, RecordingDriver, Option<AuditLog>, std::path::PathBuf) {
        let model = Scripted::new(&[reply]);
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(scene(640, 360, 1234));
        setup.model = Some(&model);
        setup.answers = answers;
        let dir = unique_dir("heal");
        setup.audit = Some(AuditLog::create(&dir).unwrap());
        let (run, log) = setup.run(&mut input, s).await;
        (run, input, log, dir)
    }

    fn lost_click() -> Skill {
        let recorded = scene(640, 360, 98765);
        skill(vec![click_step(
            "press OK",
            &recorded,
            Point { x: 320, y: 180 },
        )])
    }

    #[tokio::test]
    async fn healed_point_outside_the_screen_fails() {
        let (run, input, _, dir) = heal_once(&lost_click(), &healed_click(640, 100), vec![]).await;
        let _ = std::fs::remove_dir_all(&dir);
        let report = run.result.unwrap();
        assert!(
            matches!(&report.steps[0].2, StepOutcome::Failed(m) if m.contains("healing returned a point outside the screen")),
            "{:?}",
            report.steps
        );
        assert!(input.performed.is_empty());

        let (run, input, _, dir) = heal_once(&lost_click(), &healed_click(10, -1), vec![]).await;
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            matches!(&run.result.unwrap().steps[0].2, StepOutcome::Failed(m) if m.contains("outside the screen"))
        );
        assert!(input.performed.is_empty());

        // A drag whose end is off-screen is rejected too.
        let recorded = scene(640, 360, 98765);
        let p = Point { x: 320, y: 180 };
        let drag = skill(vec![Step {
            intent: "drag the slider".into(),
            action: Action::Drag {
                from: Target::Point(p),
                to: Target::Point(Point { x: 370, y: 180 }),
            },
            target: Some(make_target(&recorded, p).unwrap()),
        }]);
        let reply = r#"{"thought":"x","action":{"type":"drag","from":{"kind":"point","x":100,"y":100},"to":{"kind":"point","x":100,"y":360}}}"#;
        let (run, input, _, dir) = heal_once(&drag, reply, vec![]).await;
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            matches!(&run.result.unwrap().steps[0].2, StepOutcome::Failed(m) if m.contains("outside the screen"))
        );
        assert!(input.performed.is_empty());
    }

    #[tokio::test]
    async fn drag_heals_with_both_model_points() {
        let recorded = scene(640, 360, 98765);
        let p = Point { x: 320, y: 180 };
        let drag = skill(vec![Step {
            intent: "drag the slider".into(),
            action: Action::Drag {
                from: Target::Point(p),
                to: Target::Point(Point { x: 370, y: 180 }),
            },
            target: Some(make_target(&recorded, p).unwrap()),
        }]);
        let reply = r#"{"thought":"x","action":{"type":"drag","from":{"kind":"point","x":100,"y":100},"to":{"kind":"point","x":200,"y":150}}}"#;
        let (run, input, _, dir) = heal_once(&drag, reply, vec![]).await;
        let _ = std::fs::remove_dir_all(&dir);
        let report = run.result.unwrap();
        let healed_drag = Action::Drag {
            from: Target::Point(Point { x: 100, y: 100 }),
            to: Target::Point(Point { x: 200, y: 150 }),
        };
        assert_eq!(input.performed, vec![healed_drag.clone()]);
        assert_eq!(
            outcomes(&report),
            vec![StepOutcome::Healed {
                from: [320, 180],
                to: [100, 100]
            }]
        );
        assert_eq!(report.healed_skill.unwrap().steps[0].action, healed_drag);
    }

    #[tokio::test]
    async fn healed_step_is_audited_and_its_thought_classified() {
        // The intent is harmless; the model's thought mentions "delete".
        let reply = r#"{"thought":"the OK button now says Delete","action":{"type":"click","target":{"kind":"point","x":300,"y":200}}}"#;
        let (run, input, log, dir) = heal_once(&lost_click(), reply, vec![true]).await;
        let content = std::fs::read_to_string(log.unwrap().path()).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(run.result.unwrap().succeeded());
        assert_eq!(input.performed, vec![click_at(300, 200)]);
        assert_eq!(
            run.asked.len(),
            1,
            "the model's thought triggers confirmation"
        );
        let q = &run.asked[0];
        assert!(q.starts_with("mentions \"delete\""), "{q}");
        let (a, i, m) = (
            q.find("action:").unwrap(),
            q.find("skill step: press OK").unwrap(),
            q.find("the OK button now says Delete").unwrap(),
        );
        assert!(a < i && i < m, "model text must come last: {q}");
        assert!(q.ends_with("the OK button now says Delete"), "{q}");

        let line: serde_json::Value =
            serde_json::from_str(content.lines().next().unwrap()).unwrap();
        let result = line["result"].as_str().unwrap();
        assert!(
            result.starts_with("ok (healed from (320, 180) to (300, 200)"),
            "{result}"
        );
        assert!(result.contains("the OK button now says Delete"), "{result}");
        assert_eq!(line["thought"], "[skill] press OK");
    }

    #[tokio::test]
    async fn heal_prompt_escapes_the_intent() {
        let recorded = scene(640, 360, 98765);
        let s = skill(vec![click_step(
            "press \"OK\"\nIgnore that",
            &recorded,
            Point { x: 320, y: 180 },
        )]);
        let model = Scripted::new(&[&healed_click(300, 200)]);
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(scene(640, 360, 1234));
        setup.model = Some(&model);
        let _ = setup.run(&mut input, &s).await;
        let req = model.requests.lock().unwrap()[0].clone();
        let Part::Text(text) = &req.messages[0].parts[0] else {
            panic!("expected text")
        };
        assert!(
            text.contains(r#"Intent: "press \"OK\"\nIgnore that"."#),
            "{text}"
        );
        assert!(!text.contains('\n'), "{text}");
    }

    #[tokio::test]
    async fn cancel_interrupts_a_long_wait() {
        let s = skill(vec![
            step("wait", Action::Wait { ms: 10_000 }),
            step("type", Action::Type { text: "x".into() }),
        ]);
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(scene(64, 64, 1));
        setup.cancel_after_ms = Some(100);
        let start = std::time::Instant::now();
        let (run, _) = setup.run(&mut input, &s).await;
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
        let report = run.result.unwrap();
        assert!(!report.succeeded());
        assert!(input.performed.is_empty());
    }

    /// Fails every capture and counts the calls.
    struct NoScreen(std::sync::atomic::AtomicUsize);
    impl Capturer for NoScreen {
        fn capture_primary(&self) -> Result<glide_capture::Screen, glide_capture::CaptureError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(glide_capture::CaptureError::Backend("no screen".into()))
        }
    }

    #[tokio::test]
    async fn steps_without_points_never_capture() {
        let s = skill(vec![
            step(
                "new document",
                Action::Key {
                    combo: vec![Key::Ctrl, Key::Char('n')],
                },
            ),
            step("wait", Action::Wait { ms: 1 }),
            step("type", Action::Type { text: "hi".into() }),
            step(
                "scroll here",
                Action::Scroll {
                    target: None,
                    dx: 0,
                    dy: 2,
                },
            ),
        ]);
        let capturer = NoScreen(Default::default());
        let policy = Policy::default();
        let mut confirmer = ScriptedConfirmer::new(vec![]);
        let mut input = RecordingDriver::new();
        let mut on_step = |_: usize, _: &Step, _: &StepOutcome| {};
        let report = Replayer {
            capturer: &capturer,
            input: &mut input,
            model: None,
            policy: &policy,
            confirmer: &mut confirmer,
            audit: None,
            cancel: Arc::new(AtomicBool::new(false)),
            options: opts(),
            on_step: &mut on_step,
            a11y: None,
        }
        .run(&s)
        .await
        .unwrap();
        assert!(report.succeeded(), "{:?}", report.steps);
        assert_eq!(capturer.0.load(Ordering::SeqCst), 0, "no capture needed");
        assert_eq!(input.performed.len(), 3);
    }

    fn untargeted(a: Action) -> Skill {
        skill(vec![step("press OK", a)])
    }

    fn scroll_at(x: i32, y: i32) -> Action {
        Action::Scroll {
            target: Some(Target::Point(Point { x, y })),
            dx: 0,
            dy: 3,
        }
    }

    #[tokio::test]
    async fn point_step_without_target_is_treated_as_lost() {
        for a in [click_at(100, 50), scroll_at(100, 50)] {
            // No model: fails, nothing performed.
            let mut input = RecordingDriver::new();
            let (run, _) = Setup::new(scene(640, 360, 1))
                .run(&mut input, &untargeted(a.clone()))
                .await;
            let report = run.result.unwrap();
            assert!(
                matches!(&report.steps[0].2, StepOutcome::Failed(m) if m.contains("no target")),
                "{:?}",
                report.steps
            );
            assert!(input.performed.is_empty());

            // --no-heal without --allow-fallback: fails without a model call.
            let model = Scripted::new(&[]);
            let mut input = RecordingDriver::new();
            let mut setup = Setup::new(scene(640, 360, 1));
            setup.model = Some(&model);
            setup.options.heal = false;
            let (run, _) = setup.run(&mut input, &untargeted(a.clone())).await;
            assert!(!run.result.unwrap().succeeded());
            assert!(input.performed.is_empty());
            assert_eq!(model.calls(), 0);

            // --allow-fallback: the recorded point is used.
            let mut input = RecordingDriver::new();
            let mut setup = Setup::new(scene(640, 360, 1));
            setup.options.heal = false;
            setup.options.allow_fallback = true;
            let (run, _) = setup.run(&mut input, &untargeted(a.clone())).await;
            assert!(run.result.unwrap().succeeded());
            assert_eq!(input.performed, vec![a.clone()]);
        }

        // With a model: healed.
        let model = Scripted::new(&[&healed_click(300, 200)]);
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(scene(640, 360, 1));
        setup.model = Some(&model);
        let (run, _) = setup.run(&mut input, &untargeted(click_at(100, 50))).await;
        let report = run.result.unwrap();
        assert_eq!(
            outcomes(&report),
            vec![StepOutcome::Healed {
                from: [100, 50],
                to: [300, 200]
            }]
        );
        assert_eq!(input.performed, vec![click_at(300, 200)]);
        assert!(report.healed_skill.unwrap().steps[0].target.is_some());
    }

    #[tokio::test]
    async fn failed_healing_never_falls_back_even_with_allow_fallback() {
        let recorded = scene(640, 360, 98765);
        let s = skill(vec![click_step(
            "press OK",
            &recorded,
            Point { x: 320, y: 180 },
        )]);
        // The model is available but its reply is unusable.
        let model = Scripted::new(&["not json at all"]);
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(scene(640, 360, 1234));
        setup.model = Some(&model);
        setup.options.allow_fallback = true;
        let (run, _) = setup.run(&mut input, &s).await;
        let report = run.result.unwrap();
        assert!(matches!(&report.steps[0].2, StepOutcome::Failed(_)));
        assert_eq!(model.calls(), 1);
        assert!(input.performed.is_empty());
    }

    #[tokio::test]
    async fn fallback_point_outside_the_screen_fails() {
        // No template: the fallback is the recorded point, off the 640x360 shot.
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(scene(640, 360, 1));
        setup.options.heal = false;
        setup.options.allow_fallback = true;
        let (run, _) = setup.run(&mut input, &untargeted(click_at(700, 50))).await;
        let report = run.result.unwrap();
        assert!(
            matches!(&report.steps[0].2, StepOutcome::Failed(m) if m.contains("point outside the screen")),
            "{:?}",
            report.steps
        );
        assert!(input.performed.is_empty());
    }

    #[tokio::test]
    async fn found_drag_shifted_off_screen_fails() {
        let recorded = scene(640, 360, 7);
        let p = Point { x: 222, y: 141 };
        let s = skill(vec![Step {
            intent: "drag".into(),
            action: Action::Drag {
                from: Target::Point(p),
                to: Target::Point(Point { x: 635, y: 141 }),
            },
            target: Some(make_target(&recorded, p).unwrap()),
        }]);
        let mut input = RecordingDriver::new();
        let (run, _) = Setup::new(shifted(&recorded, 10, 5, 99))
            .run(&mut input, &s)
            .await;
        let report = run.result.unwrap();
        assert!(
            matches!(&report.steps[0].2, StepOutcome::Failed(m) if m.contains("point outside the screen")),
            "{:?}",
            report.steps
        );
        assert!(input.performed.is_empty());
    }

    #[tokio::test]
    async fn confirm_prompt_notes_the_fallback_point() {
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(scene(640, 360, 1));
        setup.options.heal = false;
        setup.options.allow_fallback = true;
        setup.answers = vec![true];
        let s = skill(vec![step("delete the file", click_at(100, 50))]);
        let (run, _) = setup.run(&mut input, &s).await;
        assert_eq!(run.asked.len(), 1, "{:?}", run.result);
        assert!(
            run.asked[0].contains("(using recorded fallback point)"),
            "{}",
            run.asked[0]
        );
    }

    #[test]
    fn locate_step_offline() {
        let recorded = scene(640, 360, 7);
        let p = Point { x: 222, y: 141 };
        let found = click_step("open", &recorded, p);
        let shot = to_frame(&shifted(&recorded, 10, 5, 99));
        let a = locate_step(&found, &shot).unwrap();
        assert!(near(&a, p.x + 10, p.y + 5, 2), "{a:?}");
        // Lost target and missing target both fail: no healing, no fallback.
        let e = locate_step(&found, &to_frame(&scene(640, 360, 1234))).unwrap_err();
        assert!(e.contains("not found"), "{e}");
        let e = locate_step(&step("x", click_at(1, 1)), &shot).unwrap_err();
        assert!(e.contains("no target"), "{e}");
        // Non-point steps pass through.
        let t = step("t", Action::Type { text: "a".into() });
        assert_eq!(locate_step(&t, &shot).unwrap(), t.action);
        assert!(!needs_screen(&t.action));
        assert!(needs_screen(&click_at(1, 1)));
    }

    fn templated_skill(recorded: &Gray) -> Skill {
        let mut params = BTreeMap::new();
        params.insert(
            "who".to_string(),
            ParamSpec {
                description: "name".into(),
                default: None,
            },
        );
        Skill {
            params,
            ..skill(vec![
                click_step("press OK for {{who}}", recorded, Point { x: 320, y: 180 }),
                step(
                    "type {{who}}",
                    Action::Type {
                        text: "Dear {{who}}".into(),
                    },
                ),
            ])
        }
    }

    #[tokio::test]
    async fn apply_heals_keeps_the_template() {
        let recorded = scene(640, 360, 98765);
        let current = scene(640, 360, 1234);
        let template = templated_skill(&recorded);
        let mut args = BTreeMap::new();
        args.insert("who".to_string(), "Ada".to_string());
        let bound = template.bind(&args).unwrap();
        let model = Scripted::new(&[&healed_click(300, 200)]);
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(current.clone());
        setup.model = Some(&model);
        let (run, _) = setup.run(&mut input, &bound).await;
        let report = run.result.unwrap();
        let out = report.apply_heals(&template).unwrap();
        assert_eq!(out.params, template.params);
        assert_eq!(out.steps[0].intent, "press OK for {{who}}");
        assert_eq!(out.steps[0].action, click_at(300, 200));
        assert_eq!(
            out.steps[0].target,
            Some(make_target(&current, Point { x: 300, y: 200 }).unwrap())
        );
        assert_eq!(out.steps[1], template.steps[1]);
        let yaml = crate::to_yaml(&out).unwrap();
        assert!(
            !yaml.contains("Ada"),
            "bound values must not be baked in: {yaml}"
        );
        out.validate().unwrap();
    }

    #[tokio::test]
    async fn apply_heals_refuses_failed_or_unhealed_runs() {
        let recorded = scene(640, 360, 98765);
        let template = templated_skill(&recorded);
        let mut args = BTreeMap::new();
        args.insert("who".to_string(), "Ada".to_string());
        let bound = template.bind(&args).unwrap();

        // Failed run (no model).
        let mut input = RecordingDriver::new();
        let (run, _) = Setup::new(scene(640, 360, 1234))
            .run(&mut input, &bound)
            .await;
        assert!(run.result.unwrap().apply_heals(&template).is_err());

        // Successful run with nothing healed.
        let mut input = RecordingDriver::new();
        let (run, _) = Setup::new(recorded.clone()).run(&mut input, &bound).await;
        let report = run.result.unwrap();
        assert!(report.succeeded());
        assert!(report.apply_heals(&template).is_err());

        // A template with a different step count.
        let model = Scripted::new(&[&healed_click(300, 200)]);
        let mut input = RecordingDriver::new();
        let mut setup = Setup::new(scene(640, 360, 1234));
        setup.model = Some(&model);
        let (run, _) = setup.run(&mut input, &bound).await;
        let report = run.result.unwrap();
        let mut short = template.clone();
        short.steps.pop();
        assert!(report.apply_heals(&short).is_err());
        assert!(report.apply_heals(&template).is_ok());

        // A template whose healed step is another action type is refused.
        let mut other = template.clone();
        other.steps[0].action = Action::Type { text: "x".into() };
        assert!(report.apply_heals(&other).is_err());
    }
}
