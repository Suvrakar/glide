use crate::{Key, Point};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    #[default]
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElementRef {
    pub role: String,
    pub name: String,
    /// Child indices from the window root; optional when role + name are unique.
    #[serde(default)]
    pub path: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    Point(Point),
    Element(ElementRef),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    Click {
        target: Target,
        #[serde(default)]
        button: MouseButton,
        #[serde(default = "one")]
        count: u8,
    },
    Type {
        text: String,
    },
    Key {
        #[serde(deserialize_with = "crate::key::combo_serde::deserialize")]
        combo: Vec<Key>,
    },
    Scroll {
        target: Option<Target>,
        dx: i32,
        dy: i32,
    },
    Drag {
        from: Target,
        to: Target,
    },
    Wait {
        ms: u64,
    },
    Done {
        summary: String,
    },
}

fn one() -> u8 {
    1
}

/// Longest wait a single `Wait` action may request.
pub const MAX_WAIT_MS: u64 = 10_000;
/// Longest text (in chars) a single `Type` action may contain.
pub const MAX_TYPE_CHARS: usize = 2000;
/// Largest scroll amount per axis for a single `Scroll` action.
pub const MAX_SCROLL: i32 = 50;

impl Action {
    /// Rejects actions that parse but must not run (e.g. from a model).
    pub fn validate(&self) -> Result<(), crate::CoreError> {
        let bad = |m: &str| Err(crate::CoreError::InvalidAction(m.to_string()));
        match self {
            Action::Click { count, .. } if !(1..=3).contains(count) => {
                bad("click count must be 1-3")
            }
            Action::Wait { ms } if *ms > MAX_WAIT_MS => bad("wait must be at most 10000 ms"),
            Action::Key { combo } if combo.is_empty() => bad("key combo is empty"),
            Action::Type { text } if text.is_empty() => bad("type text is empty"),
            Action::Type { text } if text.chars().count() > MAX_TYPE_CHARS => {
                bad("type text must be at most 2000 characters")
            }
            Action::Scroll { dx, dy, .. }
                if dx.unsigned_abs() > MAX_SCROLL.unsigned_abs()
                    || dy.unsigned_abs() > MAX_SCROLL.unsigned_abs() =>
            {
                bad("scroll dx/dy must be between -50 and 50")
            }
            Action::Key { combo }
                if combo
                    .iter()
                    .any(|k| matches!(k, Key::F(n) if !(1..=12).contains(n))) =>
            {
                bad("function keys must be f1-f12")
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CoreError;
    use serde_json::json;

    #[test]
    fn click_serializes_with_type_and_kind_tags() {
        let a = Action::Click {
            target: Target::Point(Point { x: 5, y: 7 }),
            button: MouseButton::Left,
            count: 1,
        };
        assert_eq!(
            serde_json::to_value(&a).unwrap(),
            json!({"type":"click","target":{"kind":"point","x":5,"y":7},"button":"left","count":1})
        );
    }

    #[test]
    fn click_defaults_button_and_count() {
        let a: Action =
            serde_json::from_value(json!({"type":"click","target":{"kind":"point","x":1,"y":2}}))
                .unwrap();
        assert_eq!(
            a,
            Action::Click {
                target: Target::Point(Point { x: 1, y: 2 }),
                button: MouseButton::Left,
                count: 1
            }
        );
    }

    #[test]
    fn key_combo_is_array_of_strings() {
        let a = Action::Key {
            combo: vec![Key::Ctrl, Key::Char('s'), Key::F(5), Key::PageDown],
        };
        assert_eq!(
            serde_json::to_value(&a).unwrap(),
            json!({"type":"key","combo":["ctrl","s","f5","pagedown"]})
        );
    }

    #[test]
    fn key_combo_accepts_plus_string_and_aliases() {
        let a: Action =
            serde_json::from_value(json!({"type":"key","combo":"cmd+Shift+S"})).unwrap();
        assert_eq!(
            a,
            Action::Key {
                combo: vec![Key::Meta, Key::Shift, Key::Char('s')]
            }
        );
        let b: Action =
            serde_json::from_value(json!({"type":"key","combo":["control","return"]})).unwrap();
        assert_eq!(
            b,
            Action::Key {
                combo: vec![Key::Ctrl, Key::Enter]
            }
        );
    }

    #[test]
    fn key_combo_rejects_unknown_and_out_of_range() {
        assert!(serde_json::from_value::<Action>(json!({"type":"key","combo":["f13"]})).is_err());
        assert!(
            serde_json::from_value::<Action>(json!({"type":"key","combo":"ctrl+hyper"})).is_err()
        );
    }

    #[test]
    fn all_variants_round_trip() {
        let actions = vec![
            Action::Type { text: "hi".into() },
            Action::Key {
                combo: vec![Key::Ctrl, Key::Char('s'), Key::F(5)],
            },
            Action::Scroll {
                target: None,
                dx: 0,
                dy: -3,
            },
            Action::Drag {
                from: Target::Point(Point { x: 0, y: 0 }),
                to: Target::Element(ElementRef {
                    role: "button".into(),
                    name: "OK".into(),
                    path: vec![0, 2],
                }),
            },
            Action::Wait { ms: 250 },
            Action::Done {
                summary: "ok".into(),
            },
        ];
        for a in actions {
            let s = serde_json::to_string(&a).unwrap();
            let back: Action = serde_json::from_str(&s).unwrap();
            assert_eq!(a, back, "round trip failed for {s}");
        }
    }

    #[test]
    fn element_target_path_is_optional() {
        let t: Target =
            serde_json::from_value(json!({"kind":"element","role":"button","name":"OK"})).unwrap();
        assert_eq!(
            t,
            Target::Element(ElementRef {
                role: "button".into(),
                name: "OK".into(),
                path: vec![],
            })
        );
    }

    #[test]
    fn validate_enforces_size_limits() {
        let ty = |n: usize| Action::Type {
            text: "é".repeat(n),
        };
        assert!(ty(MAX_TYPE_CHARS).validate().is_ok());
        assert!(ty(MAX_TYPE_CHARS + 1).validate().is_err());
        let scroll = |dx, dy| Action::Scroll {
            target: None,
            dx,
            dy,
        };
        for (dx, dy) in [(50, 0), (-50, 0), (0, 50), (0, -50)] {
            assert!(scroll(dx, dy).validate().is_ok(), "{dx},{dy}");
        }
        for (dx, dy) in [(51, 0), (-51, 0), (0, 51), (0, -51), (0, i32::MIN)] {
            assert!(scroll(dx, dy).validate().is_err(), "{dx},{dy}");
        }
        let f = |n| Action::Key {
            combo: vec![Key::Ctrl, Key::F(n)],
        };
        assert!(f(1).validate().is_ok());
        assert!(f(12).validate().is_ok());
        assert!(f(0).validate().is_err());
        assert!(f(13).validate().is_err());
    }

    #[test]
    fn validate_rejects_bad_actions() {
        let click = |count| Action::Click {
            target: Target::Point(Point { x: 0, y: 0 }),
            button: MouseButton::Left,
            count,
        };
        assert!(click(1).validate().is_ok());
        assert!(click(3).validate().is_ok());
        assert!(matches!(
            click(0).validate(),
            Err(CoreError::InvalidAction(_))
        ));
        assert!(matches!(
            click(4).validate(),
            Err(CoreError::InvalidAction(_))
        ));
        assert!(Action::Wait { ms: 10_000 }.validate().is_ok());
        assert!(Action::Wait { ms: 10_001 }.validate().is_err());
        assert!(Action::Key { combo: vec![] }.validate().is_err());
        assert!(Action::Type {
            text: String::new()
        }
        .validate()
        .is_err());
        assert!(Action::Done {
            summary: String::new()
        }
        .validate()
        .is_ok());
    }
}
