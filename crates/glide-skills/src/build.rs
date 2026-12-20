//! Turn a successful agent run into a skill ("teach by doing").
//!
//! The skill has no params. Edit the YAML to replace a literal with
//! `{{param}}` and declare it under `params:`.
use crate::{make_target, Gray, Skill, SkillError, Step, MAX_DESCRIPTION_CHARS, MAX_INTENT_CHARS};
use glide_core::{Action, Point, Target};
use glide_engine::{StepRecord, DECISION_ALLOWED, DECISION_CONFIRMED};
use glide_safety::sanitize;

/// The point a step's template targets: a click's or scroll's point, or a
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

/// Build a skill from a finished run's step records.
///
/// Keeps steps that were executed (`allowed`/`confirmed`) and succeeded
/// (`ok`); `Done` is dropped (the end is implicit) and `Wait` is kept. Point
/// actions get a template target cut from the shot the step was decided on,
/// so records must come from a run with `keep_shots`.
pub fn skill_from_trace(
    name: &str,
    task: &str,
    records: &[StepRecord],
) -> Result<Skill, SkillError> {
    let bad = |m: String| Err(SkillError::Invalid(m));
    let name = name.trim();
    if name.is_empty() {
        return bad("skill name is empty".into());
    }
    if name.chars().count() > crate::MAX_NAME_CHARS {
        return bad(format!(
            "skill name is longer than {} characters",
            crate::MAX_NAME_CHARS
        ));
    }
    let mut steps = Vec::new();
    for r in records {
        let executed = r.decision == DECISION_ALLOWED || r.decision == DECISION_CONFIRMED;
        if !executed || r.result != "ok" || matches!(r.action, Action::Done { .. }) {
            continue;
        }
        let mut intent = sanitize(&r.thought, MAX_INTENT_CHARS);
        if intent.trim().is_empty() {
            intent = format!("step {}", r.step);
        }
        let has_braces = intent.contains("{{")
            || matches!(&r.action, Action::Type { text } if text.contains("{{"));
        if has_braces {
            return bad(format!(
                "step {} contains `{{{{`, which skill files cannot express; \
                 not saving the skill",
                r.step
            ));
        }
        // An element target is saved as the point it resolved to, in the
        // shot's pixels: skills replay points only.
        let action = r.shot_action.as_ref().unwrap_or(&r.action);
        let target = match primary_point(action) {
            Some(p) => {
                let Some(shot) = &r.shot else {
                    return bad(format!(
                        "step {} has no recorded screenshot (run with keep_shots)",
                        r.step
                    ));
                };
                Some(make_target(&Gray::from_rgba(shot), p)?)
            }
            None => None,
        };
        steps.push(Step {
            intent,
            action: action.clone(),
            target,
        });
    }
    if steps.is_empty() {
        return bad("the run executed no steps, so there is nothing to save".into());
    }
    let skill = Skill {
        name: name.to_string(),
        description: sanitize(task, MAX_DESCRIPTION_CHARS),
        params: Default::default(),
        steps,
        version: 1,
    };
    skill.validate()?;
    Ok(skill)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_capture::Frame;
    use glide_core::MouseButton;
    use std::sync::Arc;

    fn frame() -> Arc<Frame> {
        let (w, h) = (200u32, 120u32);
        let mut rgba = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = ((x * 7 + y * 13) % 251) as u8;
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
        }
        Arc::new(Frame {
            width: w,
            height: h,
            rgba,
        })
    }

    fn rec(step: u32, action: Action, decision: &str, result: &str) -> StepRecord {
        StepRecord {
            step,
            thought: format!("thought {step}"),
            action,
            decision: decision.into(),
            result: result.into(),
            resolved: None,
            targets: Vec::new(),
            shot: Some(frame()),
            shot_action: None,
        }
    }

    fn click(x: i32, y: i32) -> Action {
        Action::Click {
            target: Target::Point(Point { x, y }),
            button: MouseButton::Left,
            count: 1,
        }
    }

    #[test]
    fn keeps_executed_steps_only() {
        let trace = vec![
            rec(1, click(50, 40), "allowed", "ok"),
            rec(2, Action::Type { text: "hi".into() }, "confirmed", "ok"),
            rec(3, click(10, 10), "declined by user", "not executed"),
            rec(
                4,
                Action::Done {
                    summary: "x".into(),
                },
                "done",
                "ok",
            ),
        ];
        let s = skill_from_trace("demo", "do the thing", &trace).unwrap();
        assert_eq!(s.steps.len(), 2);
        let t = s.steps[0].target.as_ref().unwrap();
        assert_eq!(t.fallback_point, [50, 40]);
        assert_eq!(t.shot_size, [200, 120]);
        assert!(s.steps[1].target.is_none());
        assert_eq!(s.description, "do the thing");
        assert_eq!(s.steps[0].intent, "thought 1");
        assert!(s.params.is_empty());
    }

    #[test]
    fn keeps_wait_and_drops_errored_steps() {
        let trace = vec![
            rec(1, Action::Wait { ms: 100 }, "allowed", "ok"),
            rec(2, click(5, 5), "allowed", "error: boom"),
        ];
        let s = skill_from_trace("demo", "t", &trace).unwrap();
        assert_eq!(s.steps.len(), 1);
    }

    #[test]
    fn no_executed_steps_is_an_error() {
        let trace = vec![rec(1, click(5, 5), "denied: no", "not executed")];
        assert!(skill_from_trace("demo", "t", &trace).is_err());
        assert!(skill_from_trace("demo", "t", &[]).is_err());
    }

    #[test]
    fn bad_names_are_rejected() {
        let trace = vec![rec(1, Action::Wait { ms: 1 }, "allowed", "ok")];
        assert!(skill_from_trace("  ", "t", &trace).is_err());
        assert!(skill_from_trace(&"n".repeat(101), "t", &trace).is_err());
    }

    #[test]
    fn braces_name_the_step() {
        let mut r = rec(
            3,
            Action::Type {
                text: "a {{b}}".into(),
            },
            "allowed",
            "ok",
        );
        let e = skill_from_trace("demo", "t", std::slice::from_ref(&r)).unwrap_err();
        assert!(e.to_string().contains("step 3"), "{e}");
        r.action = Action::Wait { ms: 1 };
        r.thought = "open {{x".into();
        let e = skill_from_trace("demo", "t", &[r]).unwrap_err();
        assert!(e.to_string().contains("step 3"), "{e}");
    }

    #[test]
    fn point_action_without_shot_is_an_error() {
        let mut r = rec(1, click(5, 5), "allowed", "ok");
        r.shot = None;
        assert!(skill_from_trace("demo", "t", &[r]).is_err());
    }

    #[test]
    fn element_target_is_saved_as_its_resolved_point() {
        let mut r = rec(
            1,
            Action::Click {
                target: Target::Element(glide_core::ElementRef {
                    role: "button".into(),
                    name: "Save".into(),
                    path: vec![],
                }),
                button: MouseButton::Left,
                count: 2,
            },
            "allowed",
            "ok",
        );
        r.shot_action = Some(Action::Click {
            target: Target::Point(Point { x: 60, y: 30 }),
            button: MouseButton::Left,
            count: 2,
        });
        let s = skill_from_trace("demo", "t", &[r.clone()]).unwrap();
        assert_eq!(
            s.steps[0].action,
            Action::Click {
                target: Target::Point(Point { x: 60, y: 30 }),
                button: MouseButton::Left,
                count: 2,
            }
        );
        assert_eq!(s.steps[0].target.as_ref().unwrap().fallback_point, [60, 30]);
        // Unresolved, it can't be saved.
        r.shot_action = None;
        assert!(skill_from_trace("demo", "t", &[r]).is_err());
    }

    #[test]
    fn result_round_trips_through_yaml() {
        let trace = vec![rec(1, click(50, 40), "allowed", "ok")];
        let s = skill_from_trace("demo", "t", &trace).unwrap();
        assert_eq!(crate::parse(&crate::to_yaml(&s).unwrap()).unwrap(), s);
    }
}
