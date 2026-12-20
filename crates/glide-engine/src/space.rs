//! Converting points between the model's coordinate space and shot pixels.
//!
//! Every point the model sends is converted to shot pixels right after the
//! reply is parsed ([`parse_reply_in`]), so the policy, the target lookup,
//! input mapping, the audit log and the step records all work in shot pixels
//! whatever the model's convention. Only text shown back to the model (the
//! step history and the element list) is converted the other way, with
//! [`action_to_model`] / [`point_to_model`], so the model always reads its own
//! convention. The agent loop keeps the action exactly as the model wrote it
//! ([`ModelStep::said`]) for its history, so the model reads its own numbers
//! back unchanged (converting back from pixels could drift by 1).
use crate::protocol::{parse_reply, AgentStep, ParseError};
use glide_core::{Action, Point, Target};
use glide_models::CoordSpace;

/// Largest normalized coordinate.
pub const NORM_MAX: i32 = 1000;

fn to_shot_axis(v: i32, len: u32) -> i32 {
    let max = len.max(1) as i64 - 1;
    let px = (v as f64 * max as f64 / NORM_MAX as f64).round() as i64;
    px.clamp(0, max) as i32
}

fn to_model_axis(px: i32, len: u32) -> i32 {
    let max = len.max(1) as i64 - 1;
    if max == 0 {
        return 0;
    }
    let v = (px as f64 * NORM_MAX as f64 / max as f64).round() as i64;
    v.clamp(0, NORM_MAX as i64) as i32
}

/// A model-space point in shot pixels: `round(v * (len-1) / 1000)`, clamped
/// into the shot. Normalized values outside 0..=1000 are an error.
pub fn point_to_shot(
    p: Point,
    space: CoordSpace,
    shot_w: u32,
    shot_h: u32,
) -> Result<Point, ParseError> {
    match space {
        CoordSpace::Pixels => Ok(p),
        CoordSpace::Normalized1000 => {
            if !(0..=NORM_MAX).contains(&p.x) || !(0..=NORM_MAX).contains(&p.y) {
                return Err(ParseError(format!(
                    "point ({},{}) is outside 0-1000; coordinates are normalized 0-1000",
                    p.x, p.y
                )));
            }
            Ok(Point {
                x: to_shot_axis(p.x, shot_w),
                y: to_shot_axis(p.y, shot_h),
            })
        }
    }
}

/// A shot-pixel point in the model's space (inverse of [`point_to_shot`],
/// exact when the shot is at least 1001 px along the axis).
pub fn point_to_model(p: Point, space: CoordSpace, shot_w: u32, shot_h: u32) -> Point {
    match space {
        CoordSpace::Pixels => p,
        CoordSpace::Normalized1000 => Point {
            x: to_model_axis(p.x, shot_w),
            y: to_model_axis(p.y, shot_h),
        },
    }
}

fn map_points<E>(
    action: &Action,
    mut f: impl FnMut(Point) -> Result<Point, E>,
) -> Result<Action, E> {
    let mut t = |target: &Target| -> Result<Target, E> {
        Ok(match target {
            Target::Point(p) => Target::Point(f(*p)?),
            other => other.clone(),
        })
    };
    Ok(match action {
        Action::Click {
            target,
            button,
            count,
        } => Action::Click {
            target: t(target)?,
            button: *button,
            count: *count,
        },
        Action::Scroll { target, dx, dy } => Action::Scroll {
            target: target.as_ref().map(&mut t).transpose()?,
            dx: *dx,
            dy: *dy,
        },
        Action::Drag { from, to } => Action::Drag {
            from: t(from)?,
            to: t(to)?,
        },
        other => other.clone(),
    })
}

/// Every point of a model action (click, scroll target, both drag ends) in shot pixels.
pub fn action_to_shot(
    action: &Action,
    space: CoordSpace,
    shot_w: u32,
    shot_h: u32,
) -> Result<Action, ParseError> {
    map_points(action, |p| point_to_shot(p, space, shot_w, shot_h))
}

/// Every point of a shot-pixel action in the model's space, for text shown to the model.
pub fn action_to_model(action: &Action, space: CoordSpace, shot_w: u32, shot_h: u32) -> Action {
    map_points::<std::convert::Infallible>(action, |p| Ok(point_to_model(p, space, shot_w, shot_h)))
        .unwrap_or_else(|e| match e {})
}

/// A parsed reply with its points in shot pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelStep {
    pub thought: String,
    /// The action in shot pixels.
    pub action: Action,
    /// The action exactly as the model wrote it (its own coordinate space),
    /// for text shown back to the model.
    pub said: Action,
}

/// [`parse_reply`], then every point converted from `space` to shot pixels.
/// The one entry point for model replies (agent loop and skill healing).
pub fn parse_reply_in(
    text: &str,
    space: CoordSpace,
    shot_w: u32,
    shot_h: u32,
) -> Result<ModelStep, ParseError> {
    let AgentStep { thought, action } = parse_reply(text)?;
    Ok(ModelStep {
        thought,
        action: action_to_shot(&action, space, shot_w, shot_h)?,
        said: action,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_core::MouseButton;

    const N: CoordSpace = CoordSpace::Normalized1000;

    fn pt(x: i32, y: i32) -> Point {
        Point { x, y }
    }

    #[test]
    fn corners_map_to_the_shot_corners() {
        assert_eq!(point_to_shot(pt(0, 0), N, 1280, 720).unwrap(), pt(0, 0));
        assert_eq!(
            point_to_shot(pt(1000, 1000), N, 1280, 720).unwrap(),
            pt(1279, 719)
        );
        assert_eq!(
            point_to_shot(pt(1000, 0), N, 1280, 720).unwrap(),
            pt(1279, 0)
        );
        assert_eq!(point_to_shot(pt(0, 1000), N, 960, 540).unwrap(), pt(0, 539));
    }

    #[test]
    fn rounds_to_the_nearest_pixel() {
        // 500 * 1279 / 1000 = 639.5 -> 640; 500 * 719 / 1000 = 359.5 -> 360.
        assert_eq!(
            point_to_shot(pt(500, 500), N, 1280, 720).unwrap(),
            pt(640, 360)
        );
        // 24 * 959 / 1000 = 23.016 -> 23; 43 * 539 / 1000 = 23.177 -> 23.
        assert_eq!(point_to_shot(pt(24, 43), N, 960, 540).unwrap(), pt(23, 23));
        // 1 * 539 / 1000 = 0.539 -> 1.
        assert_eq!(point_to_shot(pt(0, 1), N, 960, 540).unwrap(), pt(0, 1));
    }

    #[test]
    fn out_of_range_is_rejected() {
        for p in [pt(-1, 0), pt(0, -1), pt(1001, 0), pt(0, 1001)] {
            let e = point_to_shot(p, N, 1280, 720).unwrap_err();
            assert!(e.0.contains("0-1000"), "{e}");
        }
    }

    #[test]
    fn pixels_are_unchanged() {
        let p = pt(5000, -3);
        assert_eq!(point_to_shot(p, CoordSpace::Pixels, 10, 10).unwrap(), p);
        assert_eq!(point_to_model(p, CoordSpace::Pixels, 10, 10), p);
    }

    #[test]
    fn back_to_model_round_trips() {
        for v in [0, 1, 37, 499, 500, 501, 999, 1000] {
            let shot = point_to_shot(pt(v, v), N, 1280, 1080).unwrap();
            assert_eq!(point_to_model(shot, N, 1280, 1080), pt(v, v), "{v}");
        }
        // A tiny shot never divides by zero.
        assert_eq!(point_to_model(pt(0, 0), N, 1, 1), pt(0, 0));
        assert_eq!(point_to_shot(pt(1000, 1000), N, 1, 1).unwrap(), pt(0, 0));
    }

    #[test]
    fn converts_click_scroll_and_both_drag_ends() {
        let reply = r#"{"thought":"t","action":{"type":"drag","from":{"kind":"point","x":0,"y":0},"to":{"kind":"point","x":1000,"y":1000}}}"#;
        let s = parse_reply_in(reply, N, 1001, 501).unwrap();
        assert_eq!(s.thought, "t");
        assert_eq!(s.said, parse_reply(reply).unwrap().action);
        assert_eq!(
            s.action,
            Action::Drag {
                from: Target::Point(pt(0, 0)),
                to: Target::Point(pt(1000, 500)),
            }
        );
        let reply = r#"{"action":{"type":"scroll","target":{"kind":"point","x":500,"y":500},"dx":0,"dy":-3}}"#;
        assert_eq!(
            parse_reply_in(reply, N, 1001, 501).unwrap().action,
            Action::Scroll {
                target: Some(Target::Point(pt(500, 250))),
                dx: 0,
                dy: -3
            }
        );
        let reply = r#"{"action":{"type":"click","target":{"kind":"point","x":100,"y":200},"button":"right"}}"#;
        let a = parse_reply_in(reply, N, 1001, 501).unwrap().action;
        assert_eq!(
            a,
            Action::Click {
                target: Target::Point(pt(100, 100)),
                button: MouseButton::Right,
                count: 1
            }
        );
        assert_eq!(
            action_to_model(&a, N, 1001, 501),
            Action::Click {
                target: Target::Point(pt(100, 200)),
                button: MouseButton::Right,
                count: 1
            }
        );
    }

    #[test]
    fn out_of_range_drag_end_or_scroll_is_a_parse_error() {
        let drag = r#"{"action":{"type":"drag","from":{"kind":"point","x":0,"y":0},"to":{"kind":"point","x":1001,"y":5}}}"#;
        assert!(parse_reply_in(drag, N, 1280, 720).is_err());
        assert!(parse_reply_in(drag, CoordSpace::Pixels, 1280, 720).is_ok());
        let scroll =
            r#"{"action":{"type":"scroll","target":{"kind":"point","x":5,"y":-2},"dx":0,"dy":1}}"#;
        assert!(parse_reply_in(scroll, N, 1280, 720).is_err());
    }

    #[test]
    fn non_point_actions_pass_through() {
        let a = parse_reply_in(r#"{"action":{"type":"type","text":"hi"}}"#, N, 10, 10)
            .unwrap()
            .action;
        assert_eq!(a, Action::Type { text: "hi".into() });
    }
}
