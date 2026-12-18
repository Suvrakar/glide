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
        button: MouseButton,
        count: u8,
    },
    Type {
        text: String,
    },
    Key {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_serializes_with_type_and_kind_tags() {
        let a = Action::Click {
            target: Target::Point(Point { x: 5, y: 7 }),
            button: MouseButton::Left,
            count: 1,
        };
        let json = serde_json::to_value(&a).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "click",
                "target": { "kind": "point", "x": 5, "y": 7 },
                "button": "left",
                "count": 1
            })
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
}
