//! Accessibility grounding: the element list shown to the model, element
//! targets resolved to points, and the element under a point click.
//!
//! Element names come from apps and are untrusted (like on-screen text): they
//! are sanitized and truncated wherever they are shown.
use crate::{point_to_model, CoordSpace, ShotMap};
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
    element_lines_in(tree, map, max, CoordSpace::Pixels)
}

/// [`element_lines`] with centers in the model's coordinate `space` (the
/// same space its system prompt asks for).
pub fn element_lines_in(
    tree: &ElementTree,
    map: &ShotMap,
    max: usize,
    space: CoordSpace,
) -> Vec<String> {
    tree.elements
        .iter()
        .filter_map(|e| map.from_screen(e.bounds.center()).map(|c| (e, c)))
        .take(max)
        .enumerate()
        .map(|(i, (e, c))| {
            let c = point_to_model(c, space, map.shot_w, map.shot_h);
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

/// Error for an element target where element positions can't be trusted.
pub const ELEMENTS_DISABLED: &str = "element targets are disabled here (on Wayland the accessibility tree's positions are not reliable); use a point target";

/// Most chars of an element name the safety policy reads.
pub const POLICY_NAME_CHARS: usize = 1024;
/// Interactive ancestors of the element under a point that the policy also reads.
pub const MAX_ANCESTORS: usize = 2;

/// Whether `glide` runs in a Wayland session, from `WAYLAND_DISPLAY` and
/// `XDG_SESSION_TYPE`.
pub fn wayland_session(wayland_display: Option<&str>, session_type: Option<&str>) -> bool {
    wayland_display.is_some_and(|d| !d.trim().is_empty())
        || session_type.is_some_and(|t| t.eq_ignore_ascii_case("wayland"))
}

/// Whether element targets may be offered and executed. On Wayland, AT-SPI
/// positions are often window-relative, and a driver with its own input
/// space (the portal) does not work in global screen pixels, so a click on an
/// element's reported center could land somewhere other than the element the
/// policy approved.
pub fn element_targets_allowed(wayland_session: bool, driver_has_input_space: bool) -> bool {
    !wayland_session && !driver_has_input_space
}

/// Like [`element_lines`] but without positions or paths, for where
/// positions can't be trusted: `[id] role "name"`.
pub fn element_names(tree: &ElementTree, max: usize) -> Vec<String> {
    tree.elements
        .iter()
        .take(max)
        .enumerate()
        .map(|(i, e)| {
            format!(
                "[{}] {} \"{}\"{}",
                i + 1,
                clean(&e.role, ROLE_CHARS),
                clean(&e.name, NAME_CHARS),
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
    /// Up to [`MAX_ANCESTORS`] interactive ancestors as (role, name), nearest first.
    pub ancestors: Vec<(String, String)>,
}

impl Touched {
    fn of(e: &Element) -> Touched {
        Touched {
            role: e.role.clone(),
            name: e.name.clone(),
            ancestors: Vec::new(),
        }
    }

    fn with_ancestors(e: &Element, tree: &ElementTree) -> Touched {
        Touched {
            ancestors: tree
                .ancestors(e, MAX_ANCESTORS)
                .into_iter()
                .map(|a| (a.role.clone(), a.name.clone()))
                .collect(),
            ..Touched::of(e)
        }
    }
}

/// Resolves every element target of `action` to a point in screenshot pixels
/// (the element's center, from `tree`), and looks up the element (and its
/// interactive ancestors) under every point target. Returns the point-only
/// action and the elements touched, as the tree names them (not as the model
/// named them). With `allow_elements` false, element targets are an error.
pub fn resolve_targets(
    action: &Action,
    tree: Option<&ElementTree>,
    map: &ShotMap,
    allow_elements: bool,
) -> Result<(Action, Vec<Touched>), String> {
    let mut touched = Vec::new();
    let shown = |s: &str| clean(s, NAME_CHARS);
    let mut conv = |t: &Target| -> Result<Target, String> {
        match t {
            Target::Element(r) => {
                if !allow_elements {
                    return Err(ELEMENTS_DISABLED.to_string());
                }
                let tree = tree.ok_or_else(|| NO_TREE.to_string())?;
                let label = format!(
                    "{} \"{}\"",
                    clean(&r.role, ROLE_CHARS),
                    clean(&r.name, NAME_CHARS)
                );
                let e = tree
                    .resolve_by(r, &shown)
                    .map_err(|err| format!("element {label} not found: {err}"))?;
                let p = map
                    .from_screen(e.bounds.center())
                    .ok_or_else(|| format!("element {label} is outside the screenshot"))?;
                touched.push(Touched::with_ancestors(e, tree));
                Ok(Target::Point(p))
            }
            Target::Point(p) => {
                if let Some(tree) = tree {
                    if let Some(e) = tree.element_at(map.to_screen(*p)) {
                        touched.push(Touched::with_ancestors(e, tree));
                    }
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

fn label(role: &str, name: &str, name_chars: usize) -> String {
    format!(
        "{} \"{}\"",
        clean(role, ROLE_CHARS),
        clean(name, name_chars)
    )
}

fn describe_with(touched: &[Touched], name_chars: usize) -> Vec<String> {
    touched
        .iter()
        .map(|t| {
            let mut s = label(&t.role, &t.name, name_chars);
            for (role, name) in &t.ancestors {
                s.push_str(" inside ");
                s.push_str(&label(role, name, name_chars));
            }
            s
        })
        .collect()
}

/// Text appended to the thought/intent before classification: `""`, or
/// ` [target: push button "Delete account"]`. Names are sanitized but kept
/// whole (up to [`POLICY_NAME_CHARS`]) so a risky word late in a long name
/// still counts; ancestors are included.
pub fn target_note(touched: &[Touched]) -> String {
    if touched.is_empty() {
        return String::new();
    }
    format!(
        " [target: {}]",
        describe_with(touched, POLICY_NAME_CHARS).join("; ")
    )
}

/// One entry per touched element (full names), for the audit log.
pub fn audit_targets(touched: &[Touched]) -> Vec<String> {
    describe_with(touched, POLICY_NAME_CHARS)
}

/// `push button "OK" inside menu "File"; link "Help"`, shortened for display.
pub fn describe(touched: &[Touched]) -> String {
    describe_with(touched, NOTE_NAME_CHARS).join("; ")
}

/// The confirmation line naming the touched elements, or `""`.
pub fn confirm_target_line(touched: &[Touched], positions_trusted: bool) -> String {
    if touched.is_empty() {
        return String::new();
    }
    let caveat = if positions_trusted {
        ""
    } else {
        "; position may be inaccurate"
    };
    format!(
        "\n   target (element under the point, as reported by the app{caveat}): {}",
        describe(touched)
    )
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
    fn normalized_lines_use_0_1000_centers() {
        let px = element_lines(&tree(), &map(), 60);
        let lines = element_lines_in(&tree(), &map(), 60, CoordSpace::Normalized1000);
        assert_eq!(lines.len(), px.len());
        // (100,65) in the 1280x720 shot: 100*1000/1279 = 78.2, 65*1000/719 = 90.4.
        assert_eq!(lines[0], "[1] push button \"Save\" at (78,90) path=[0, 1]");
        assert_eq!(
            element_lines_in(&tree(), &map(), 60, CoordSpace::Pixels),
            px
        );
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
            resolve_targets(&click(el("push button", "save")), Some(&t), &map(), true).unwrap();
        assert_eq!(a, click(Target::Point(Point { x: 100, y: 65 })));
        assert_eq!(
            touched,
            vec![Touched {
                role: "push button".into(),
                name: "Save".into(),
                ancestors: vec![],
            }]
        );
    }

    #[test]
    fn point_target_picks_up_the_element_under_it() {
        let t = tree();
        let p = Target::Point(Point { x: 550, y: 515 });
        let (a, touched) = resolve_targets(&click(p.clone()), Some(&t), &map(), true).unwrap();
        assert_eq!(a, click(p));
        assert_eq!(touched.len(), 1);
        assert!(touched[0].name.starts_with("Delete account"));
        let empty = Target::Point(Point { x: 1200, y: 10 });
        assert!(resolve_targets(&click(empty), Some(&t), &map(), true)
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
        let (a, touched) = resolve_targets(&d, Some(&t), &map(), true).unwrap();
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
        let (a, _) = resolve_targets(&s, Some(&t), &map(), true).unwrap();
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
        let e =
            resolve_targets(&click(el("push button", "Nope")), Some(&t), &map(), true).unwrap_err();
        assert!(e.contains("not found"), "{e}");
        let e = resolve_targets(&click(el("push button", "Hidden")), Some(&t), &map(), true)
            .unwrap_err();
        assert!(e.contains("outside the screenshot"), "{e}");
        let e = resolve_targets(&click(el("push button", "Save")), None, &map(), true).unwrap_err();
        assert_eq!(e, NO_TREE);
        let e =
            resolve_targets(&click(el("x", "\u{1b}[2Jevil")), Some(&t), &map(), true).unwrap_err();
        assert!(!e.contains('\u{1b}'), "{e:?}");
    }

    #[test]
    fn non_target_actions_pass_through() {
        let a = Action::Type { text: "hi".into() };
        assert_eq!(
            resolve_targets(&a, Some(&tree()), &map(), true).unwrap(),
            (a.clone(), vec![])
        );
        assert_eq!(
            resolve_targets(&a, None, &map(), true).unwrap(),
            (a, vec![])
        );
    }

    fn touched(role: &str, name: &str) -> Touched {
        Touched {
            role: role.into(),
            name: name.into(),
            ancestors: vec![],
        }
    }

    #[test]
    fn note_names_the_elements() {
        assert_eq!(target_note(&[]), "");
        let t = [touched("push button", "Delete \"all\"\n")];
        assert_eq!(target_note(&t), " [target: push button \"Delete 'all' \"]");
        // Display is short; the policy note keeps the name (up to 1 KB).
        let long = [touched("link", &"x".repeat(5000))];
        assert!(describe(&long).len() < 120);
        let note = target_note(&long);
        assert!(note.len() > 1000 && note.len() < 1100, "{}", note.len());
    }

    #[test]
    fn policy_sees_a_risky_word_late_in_a_long_name() {
        use glide_safety::{Policy, Risk};
        let name = format!("{} and delete everything", "Settings ".repeat(15));
        assert!(name.find("delete").unwrap() > 80);
        let note = target_note(&[touched("push button", &name)]);
        let c = click(Target::Point(Point { x: 1, y: 1 }));
        assert!(matches!(
            Policy::default().classify(&format!("click it{note}"), &c),
            Risk::Confirm(_)
        ));
        // ...which the shortened display form would have missed.
        assert!(!describe(&[touched("push button", &name)]).contains("delete"));
    }

    #[test]
    fn icon_inside_a_risky_menu_item_needs_confirmation() {
        use glide_safety::{Policy, Risk};
        let t = ElementTree {
            app: "Files".into(),
            elements: vec![
                element("menu", "Edit", r(0, 0, 400, 400), &[0]),
                element("menu item", "Delete", r(0, 40, 400, 40), &[0, 3]),
                element("push button", "", r(4, 44, 30, 30), &[0, 3, 0]),
            ],
            truncated: false,
        };
        // Shot (10,30) is screen (20,60): inside the unnamed icon button.
        let c = click(Target::Point(Point { x: 10, y: 30 }));
        let (_, touched) = resolve_targets(&c, Some(&t), &map(), true).unwrap();
        assert_eq!(touched.len(), 1);
        assert_eq!(touched[0].name, "");
        let note = target_note(&touched);
        assert_eq!(
            note,
            " [target: push button \"\" inside menu item \"Delete\" inside menu \"Edit\"]"
        );
        assert!(matches!(
            Policy::default().classify(&format!("click the icon{note}"), &c),
            Risk::Confirm(_)
        ));
    }

    #[test]
    fn element_target_includes_ancestors() {
        use glide_safety::{Policy, Risk};
        let t = ElementTree {
            app: "Files".into(),
            elements: vec![
                element("menu", "Edit", r(0, 0, 400, 400), &[0]),
                element("menu item", "Delete", r(0, 40, 400, 40), &[0, 3]),
                element("push button", "", r(4, 44, 30, 30), &[0, 3, 0]),
            ],
            truncated: false,
        };
        let target = Target::Element(ElementRef {
            role: "push button".into(),
            name: String::new(),
            path: vec![0, 3, 0],
        });
        let (resolved, touched) = resolve_targets(&click(target), Some(&t), &map(), true).unwrap();
        let note = target_note(&touched);
        assert!(note.contains("inside menu item \"Delete\""), "{note}");
        assert!(matches!(
            Policy::default().classify(&format!("click the icon{note}"), &resolved),
            Risk::Confirm(_)
        ));
    }

    #[test]
    fn names_only_list_has_no_positions() {
        let lines = element_names(&tree(), 60);
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0], "[1] push button \"Save\"");
        assert!(lines
            .iter()
            .all(|l| !l.contains(" at (") && !l.contains("path=")));
        assert!(lines[3].ends_with("(disabled)"));
    }

    #[test]
    fn element_names_match_in_their_displayed_form() {
        let long = format!("Download the {} report", "quarterly ".repeat(8));
        assert!(long.chars().count() > NAME_CHARS);
        let t = ElementTree {
            app: "a".into(),
            elements: vec![
                element("push button", &long, r(100, 100, 200, 60), &[0]),
                element("link", "Open \"Docs\"", r(400, 100, 200, 60), &[1]),
            ],
            truncated: false,
        };
        // The model copies the names from the list it was shown.
        let lines = element_lines(&t, &map(), 60);
        let shown = |i: usize| {
            let l = &lines[i];
            let a = l.find('"').unwrap();
            let b = l.rfind('"').unwrap();
            l[a + 1..b].to_string()
        };
        for (i, role) in [(0, "push button"), (1, "link")] {
            let (_, touched) =
                resolve_targets(&click(el(role, &shown(i))), Some(&t), &map(), true).unwrap();
            // The policy gets the real name, not the displayed one.
            assert_eq!(touched[0].name, t.elements[i].name);
        }
    }

    #[test]
    fn wayland_disables_element_targets() {
        assert!(wayland_session(Some("wayland-0"), None));
        assert!(wayland_session(None, Some("wayland")));
        assert!(!wayland_session(Some(""), Some("x11")));
        assert!(!wayland_session(None, None));
        assert!(element_targets_allowed(false, false));
        assert!(!element_targets_allowed(true, false));
        assert!(!element_targets_allowed(false, true));
        let e = resolve_targets(
            &click(el("push button", "Save")),
            Some(&tree()),
            &map(),
            false,
        )
        .unwrap_err();
        assert_eq!(e, ELEMENTS_DISABLED);
        // Points still pick up the element under them (stricter only).
        let p = click(Target::Point(Point { x: 550, y: 515 }));
        assert_eq!(
            resolve_targets(&p, Some(&tree()), &map(), false)
                .unwrap()
                .1
                .len(),
            1
        );
    }

    #[test]
    fn confirm_line_labels_the_source() {
        assert_eq!(confirm_target_line(&[], true), "");
        let t = [touched("push button", "Delete account")];
        assert_eq!(
            confirm_target_line(&t, true),
            "\n   target (element under the point, as reported by the app): push button \"Delete account\""
        );
        assert!(confirm_target_line(&t, false).contains("; position may be inaccurate)"));
    }
}
