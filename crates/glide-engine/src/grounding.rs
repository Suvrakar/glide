//! Accessibility grounding: the element list shown to the model, element
//! targets resolved to points, and the element under a point click.
//!
//! Element names come from apps and are untrusted (like on-screen text): they
//! are sanitized and truncated wherever they are shown.
use crate::ShotMap;
use glide_a11y::{Element, ElementTree};
use glide_core::{Action, Target};
use glide_safety::sanitize;

/// Most elements listed in one prompt.
pub const MAX_PROMPT_ELEMENTS: usize = 60;
const NAME_CHARS: usize = 60;
const NOTE_NAME_CHARS: usize = 80;
const ROLE_CHARS: usize = 30;

/// Error for an element target when there is no accessibility tree.
pub const NO_TREE: &str =
    "element targets need the accessibility tree, which is unavailable; use a point target";

fn clean(s: &str, max: usize) -> String {
    sanitize(s, max).replace('"', "'")
}

/// One line per element whose center is inside the screenshot, at most `max`:
/// `[id] role "name" at (x,y) path=[..]`, coordinates in screenshot pixels.
pub fn element_lines(tree: &ElementTree, map: &ShotMap, max: usize) -> Vec<String> {
    tree.elements
        .iter()
        .filter_map(|e| map.from_screen(e.bounds.center()).map(|c| (e, c)))
        .take(max)
        .enumerate()
        .map(|(i, (e, c))| {
            format!(
                "[{}] {} \"{}\" at ({},{}) path={:?}{}",
                i + 1,
                clean(&e.role, ROLE_CHARS),
                clean(&e.name, NAME_CHARS),
                c.x,
                c.y,
                e.path,
                if e.enabled { "" } else { " (disabled)" }
            )
        })
        .collect()
}

/// An element an action touches, as the accessibility tree names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Touched {
    pub role: String,
    pub name: String,
}

impl Touched {
    fn of(e: &Element) -> Touched {
        Touched {
            role: e.role.clone(),
            name: e.name.clone(),
        }
    }
}

/// Resolves every element target of `action` to a point in screenshot pixels
/// (the element's center, from `tree`), and looks up the element under every
/// point target. Returns the point-only action and the elements touched, as
/// the tree names them (not as the model named them).
pub fn resolve_targets(
    action: &Action,
    tree: Option<&ElementTree>,
    map: &ShotMap,
) -> Result<(Action, Vec<Touched>), String> {
    let mut touched = Vec::new();
    let mut conv = |t: &Target| -> Result<Target, String> {
        match t {
            Target::Element(r) => {
                let tree = tree.ok_or_else(|| NO_TREE.to_string())?;
                let label = format!(
                    "{} \"{}\"",
                    clean(&r.role, ROLE_CHARS),
                    clean(&r.name, NAME_CHARS)
                );
                let e = tree
                    .resolve(r)
                    .map_err(|err| format!("element {label} not found: {err}"))?;
                let p = map
                    .from_screen(e.bounds.center())
                    .ok_or_else(|| format!("element {label} is outside the screenshot"))?;
                touched.push(Touched::of(e));
                Ok(Target::Point(p))
            }
            Target::Point(p) => {
                if let Some(e) = tree.and_then(|t| t.element_at(map.to_screen(*p))) {
                    touched.push(Touched::of(e));
                }
                Ok(Target::Point(*p))
            }
        }
    };
    let resolved = match action {
        Action::Click {
            target,
            button,
            count,
        } => Action::Click {
            target: conv(target)?,
            button: *button,
            count: *count,
        },
        Action::Scroll { target, dx, dy } => Action::Scroll {
            target: target.as_ref().map(&mut conv).transpose()?,
            dx: *dx,
            dy: *dy,
        },
        Action::Drag { from, to } => Action::Drag {
            from: conv(from)?,
            to: conv(to)?,
        },
        other => other.clone(),
    };
    Ok((resolved, touched))
}

/// Text appended to the thought/intent before classification:
/// `""`, or ` [target: push button "Delete account"]`.
pub fn target_note(touched: &[Touched]) -> String {
    if touched.is_empty() {
        return String::new();
    }
    format!(" [target: {}]", describe(touched))
}

/// `push button "OK"; link "Help"` (sanitized), for notes and dialogs.
pub fn describe(touched: &[Touched]) -> String {
    touched
        .iter()
        .map(|t| {
            format!(
                "{} \"{}\"",
                clean(&t.role, ROLE_CHARS),
                clean(&t.name, NOTE_NAME_CHARS)
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_a11y::element;
    use glide_core::{ElementRef, MouseButton, Point, Rect};

    /// Screenshot is half the size of a 2560x1440 screen.
    fn map() -> ShotMap {
        ShotMap {
            shot_w: 1280,
            shot_h: 720,
            phys_w: 2560,
            phys_h: 1440,
            origin_x: 0,
            origin_y: 0,
            input_scale: 1.0,
        }
    }

    fn r(x: i32, y: i32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }

    fn tree() -> ElementTree {
        let mut off = element("push button", "Hidden", r(5000, 10, 20, 20), &[9]);
        off.enabled = true;
        let mut disabled = element("push button", "Apply", r(400, 400, 100, 40), &[0, 3]);
        disabled.enabled = false;
        ElementTree {
            app: "Settings".into(),
            elements: vec![
                element("push button", "Save", r(100, 100, 200, 60), &[0, 1]),
                off,
                element(
                    "push button",
                    "Delete account\u{202E} \"now\"",
                    r(1000, 1000, 200, 60),
                    &[0, 2],
                ),
                disabled,
            ],
            truncated: false,
        }
    }

    fn click(target: Target) -> Action {
        Action::Click {
            target,
            button: MouseButton::Left,
            count: 1,
        }
    }

    fn el(role: &str, name: &str) -> Target {
        Target::Element(ElementRef {
            role: role.into(),
            name: name.into(),
            path: vec![],
        })
    }

    #[test]
    fn lines_use_shot_coordinates_and_skip_offscreen() {
        let lines = element_lines(&tree(), &map(), 60);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert_eq!(lines[0], "[1] push button \"Save\" at (100,65) path=[0, 1]");
        assert_eq!(
            lines[1],
            "[2] push button \"Delete account 'now'\" at (550,515) path=[0, 2]"
        );
        assert!(lines[2].ends_with("(disabled)"), "{}", lines[2]);
        assert_eq!(element_lines(&tree(), &map(), 1).len(), 1);
    }

    #[test]
    fn element_target_resolves_to_shot_space_center() {
        let t = tree();
        let (a, touched) =
            resolve_targets(&click(el("push button", "save")), Some(&t), &map()).unwrap();
        assert_eq!(a, click(Target::Point(Point { x: 100, y: 65 })));
        assert_eq!(
            touched,
            vec![Touched {
                role: "push button".into(),
                name: "Save".into()
            }]
        );
    }

    #[test]
    fn point_target_picks_up_the_element_under_it() {
        let t = tree();
        let p = Target::Point(Point { x: 550, y: 515 });
        let (a, touched) = resolve_targets(&click(p.clone()), Some(&t), &map()).unwrap();
        assert_eq!(a, click(p));
        assert_eq!(touched.len(), 1);
        assert!(touched[0].name.starts_with("Delete account"));
        let empty = Target::Point(Point { x: 1200, y: 10 });
        assert!(resolve_targets(&click(empty), Some(&t), &map())
            .unwrap()
            .1
            .is_empty());
    }

    #[test]
    fn drag_and_scroll_targets_are_resolved() {
        let t = tree();
        let d = Action::Drag {
            from: el("", "Save"),
            to: Target::Point(Point { x: 550, y: 515 }),
        };
        let (a, touched) = resolve_targets(&d, Some(&t), &map()).unwrap();
        assert_eq!(
            a,
            Action::Drag {
                from: Target::Point(Point { x: 100, y: 65 }),
                to: Target::Point(Point { x: 550, y: 515 }),
            }
        );
        assert_eq!(touched.len(), 2);
        let s = Action::Scroll {
            target: Some(el("push button", "Save")),
            dx: 0,
            dy: 3,
        };
        let (a, _) = resolve_targets(&s, Some(&t), &map()).unwrap();
        assert!(matches!(
            a,
            Action::Scroll {
                target: Some(Target::Point(_)),
                ..
            }
        ));
    }

    #[test]
    fn unresolvable_targets_are_errors() {
        let t = tree();
        let e = resolve_targets(&click(el("push button", "Nope")), Some(&t), &map()).unwrap_err();
        assert!(e.contains("not found"), "{e}");
        let e = resolve_targets(&click(el("push button", "Hidden")), Some(&t), &map()).unwrap_err();
        assert!(e.contains("outside the screenshot"), "{e}");
        let e = resolve_targets(&click(el("push button", "Save")), None, &map()).unwrap_err();
        assert_eq!(e, NO_TREE);
        let e = resolve_targets(&click(el("x", "\u{1b}[2Jevil")), Some(&t), &map()).unwrap_err();
        assert!(!e.contains('\u{1b}'), "{e:?}");
    }

    #[test]
    fn non_target_actions_pass_through() {
        let a = Action::Type { text: "hi".into() };
        assert_eq!(
            resolve_targets(&a, Some(&tree()), &map()).unwrap(),
            (a.clone(), vec![])
        );
        assert_eq!(resolve_targets(&a, None, &map()).unwrap(), (a, vec![]));
    }

    #[test]
    fn note_names_the_elements() {
        assert_eq!(target_note(&[]), "");
        let t = [Touched {
            role: "push button".into(),
            name: "Delete \"all\"\n".into(),
        }];
        assert_eq!(target_note(&t), " [target: push button \"Delete 'all' \"]");
        let long = [Touched {
            role: "link".into(),
            name: "x".repeat(500),
        }];
        assert!(target_note(&long).len() < 120);
    }
}
