use glide_core::{parse_combo, Action, Key};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Risk {
    Safe,
    Confirm(String),
    Deny(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub confirm_words: Vec<String>,
    pub risky_combos: Vec<Vec<Key>>,
}

impl Default for Policy {
    fn default() -> Self {
        let words = [
            "delete",
            "remove",
            "send",
            "submit",
            "purchase",
            "buy",
            "pay",
            "transfer",
            "format",
            "shutdown",
            "uninstall",
        ];
        let combos = [
            "alt+f4",
            "ctrl+w",
            "ctrl+q",
            "meta+q",
            "shift+delete",
            "ctrl+alt+delete",
        ];
        Policy {
            confirm_words: words.iter().map(|w| w.to_string()).collect(),
            risky_combos: combos
                .iter()
                .map(|c| parse_combo(c).expect("valid default combo"))
                .collect(),
        }
    }
}

fn contains_word(haystack: &str, word: &str) -> bool {
    haystack
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w.eq_ignore_ascii_case(word))
}

fn same_keys(a: &[Key], b: &[Key]) -> bool {
    a.len() == b.len() && a.iter().all(|k| b.contains(k))
}

impl Policy {
    pub fn classify(&self, thought: &str, action: &Action) -> Risk {
        if let Err(e) = action.validate() {
            return Risk::Deny(e.to_string());
        }
        if let Action::Key { combo } = action {
            if self.risky_combos.iter().any(|r| same_keys(r, combo)) {
                let names: Vec<String> = combo.iter().map(|k| k.name()).collect();
                return Risk::Confirm(format!("risky key combo {}", names.join("+")));
            }
        }
        let typed = match action {
            Action::Type { text } => text.as_str(),
            _ => "",
        };
        for w in &self.confirm_words {
            if contains_word(thought, w) || contains_word(typed, w) {
                return Risk::Confirm(format!("mentions \"{w}\""));
            }
        }
        Risk::Safe
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_core::{MouseButton, Point, Target};

    fn click() -> Action {
        Action::Click {
            target: Target::Point(Point { x: 1, y: 1 }),
            button: MouseButton::Left,
            count: 1,
        }
    }

    #[test]
    fn plain_click_is_safe() {
        assert_eq!(
            Policy::default().classify("open the File menu", &click()),
            Risk::Safe
        );
    }

    #[test]
    fn confirm_word_in_thought_needs_confirmation() {
        assert!(matches!(
            Policy::default().classify("Click Send to email Bob", &click()),
            Risk::Confirm(_)
        ));
    }

    #[test]
    fn words_match_whole_words_only() {
        assert_eq!(
            Policy::default().classify("open the sender column", &click()),
            Risk::Safe
        );
        assert_eq!(
            Policy::default().classify("click the paycheck tab", &click()),
            Risk::Safe
        );
    }

    #[test]
    fn typed_text_is_checked_too() {
        let a = Action::Type {
            text: "rm -rf and DELETE everything".into(),
        };
        assert!(matches!(
            Policy::default().classify("typing", &a),
            Risk::Confirm(_)
        ));
    }

    #[test]
    fn risky_combo_needs_confirmation_regardless_of_order() {
        let a = Action::Key {
            combo: vec![Key::F(4), Key::Alt],
        };
        assert!(matches!(
            Policy::default().classify("close", &a),
            Risk::Confirm(_)
        ));
        let ok = Action::Key {
            combo: vec![Key::Ctrl, Key::Char('c')],
        };
        assert_eq!(Policy::default().classify("copy", &ok), Risk::Safe);
    }

    #[test]
    fn invalid_action_is_denied() {
        let a = Action::Click {
            target: Target::Point(Point { x: 1, y: 1 }),
            button: MouseButton::Left,
            count: 9,
        };
        assert!(matches!(
            Policy::default().classify("spam", &a),
            Risk::Deny(_)
        ));
    }
}
