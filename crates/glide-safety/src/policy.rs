use glide_core::{parse_combo, Action, Key, Target};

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

const SUFFIXES: [&str; 10] = [
    "s", "es", "d", "ed", "ing", "ion", "ions", "ment", "ments", "al",
];

fn token_matches(token: &str, word: &str) -> bool {
    let token = token.to_lowercase();
    let word = word.to_lowercase();
    if token == word {
        return true;
    }
    let trimmed = word.strip_suffix('e').unwrap_or(&word);
    for stem in [word.as_str(), trimmed] {
        if let Some(rest) = token.strip_prefix(stem) {
            if SUFFIXES.contains(&rest) {
                return true;
            }
        }
    }
    // Doubled final consonant before a vowel suffix: submit -> submitted.
    if let Some(last) = word.chars().last() {
        for suffix in ["ed", "ing"] {
            let doubled = format!("{word}{last}{suffix}");
            if token == doubled {
                return true;
            }
        }
    }
    false
}

fn contains_word(haystack: &str, word: &str) -> bool {
    haystack
        .split(|c: char| !c.is_alphanumeric())
        .any(|t| token_matches(t, word))
}

/// A combo is risky if it contains every key of some risky combo.
fn covers(combo: &[Key], risky: &[Key]) -> bool {
    !risky.is_empty() && risky.iter().all(|k| combo.contains(k))
}

fn target_texts(t: &Target) -> Vec<&str> {
    match t {
        Target::Element(e) => vec![e.name.as_str(), e.role.as_str()],
        _ => vec![],
    }
}

impl Policy {
    pub fn classify(&self, thought: &str, action: &Action) -> Risk {
        if let Err(e) = action.validate() {
            return Risk::Deny(e.to_string());
        }
        if let Action::Key { combo } = action {
            if self.risky_combos.iter().any(|r| covers(combo, r)) {
                let names: Vec<String> = combo.iter().map(|k| k.name()).collect();
                return Risk::Confirm(format!("risky key combo {}", names.join("+")));
            }
            // Enter submits forms, sends messages and runs shell commands;
            // Ctrl+M and Ctrl+J are Enter in terminals.
            if combo.contains(&Key::Enter)
                || covers(combo, &[Key::Ctrl, Key::Char('m')])
                || covers(combo, &[Key::Ctrl, Key::Char('j')])
            {
                return Risk::Confirm("presses Enter".into());
            }
        }
        if let Action::Type { text } = action {
            // The model may see a terminal (possibly the one running Glide)
            // and try to answer a "[y/N]" prompt itself. Glide's own prompt is
            // also protected by the type-ahead flush; the user decides here.
            if is_confirmation_answer(text) {
                return Risk::Confirm(CONFIRMATION_ANSWER.into());
            }
            if text.contains(['\n', '\r']) {
                return Risk::Confirm("typed text presses Enter".into());
            }
        }
        let mut texts: Vec<&str> = vec![thought];
        match action {
            Action::Type { text } => texts.push(text.as_str()),
            Action::Click { target, .. } => texts.extend(target_texts(target)),
            Action::Scroll {
                target: Some(target),
                ..
            } => texts.extend(target_texts(target)),
            Action::Drag { from, to } => {
                texts.extend(target_texts(from));
                texts.extend(target_texts(to));
            }
            _ => {}
        }
        for w in &self.confirm_words {
            if texts.iter().any(|t| contains_word(t, w)) {
                return Risk::Confirm(format!("mentions \"{w}\""));
            }
        }
        Risk::Safe
    }
}

/// Confirm reason for typed text that answers a yes/no prompt.
pub const CONFIRMATION_ANSWER: &str =
    "typed text looks like an answer to a [y/N] prompt (if it's Glide's own terminal, decline)";

/// Typed text that is exactly "y" or "yes" (any case, surrounding whitespace
/// and newlines ignored).
fn is_confirmation_answer(text: &str) -> bool {
    let t = text.trim();
    t.eq_ignore_ascii_case("y") || t.eq_ignore_ascii_case("yes")
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_core::{MouseButton, Point, Target};

    #[test]
    fn typing_a_confirmation_answer_needs_confirmation() {
        let p = Policy::default();
        for t in ["y", "yes", "Y", "YES", "y\n", "yes\n", " Yes \r\n", "\ty"] {
            assert_eq!(
                p.classify("answer", &Action::Type { text: t.into() }),
                Risk::Confirm(CONFIRMATION_ANSWER.into()),
                "{t:?}"
            );
        }
        for t in ["yes please", "yesterday", "you", "n", "hey"] {
            assert!(
                p.classify("x", &Action::Type { text: t.into() })
                    != Risk::Confirm(CONFIRMATION_ANSWER.into()),
                "{t:?}"
            );
        }
    }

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

    fn key(keys: Vec<Key>) -> Action {
        Action::Key { combo: keys }
    }

    #[test]
    fn padded_and_superset_combos_need_confirmation() {
        let p = Policy::default();
        for combo in [
            vec![Key::Ctrl, Key::Char('w'), Key::Char('w')],
            vec![Key::Alt, Key::Alt, Key::F(4)],
            vec![Key::Ctrl, Key::Shift, Key::Char('w')],
        ] {
            assert!(
                matches!(p.classify("close", &key(combo.clone())), Risk::Confirm(_)),
                "{combo:?}"
            );
        }
        assert_eq!(
            p.classify("copy", &key(vec![Key::Ctrl, Key::Char('c')])),
            Risk::Safe
        );
    }

    fn element(role: &str, name: &str) -> Target {
        Target::Element(glide_core::ElementRef {
            role: role.into(),
            name: name.into(),
            path: vec![],
        })
    }

    #[test]
    fn element_targets_are_checked() {
        let p = Policy::default();
        let c = Action::Click {
            target: element("button", "Delete account"),
            button: MouseButton::Left,
            count: 1,
        };
        assert!(matches!(
            p.classify("click the button", &c),
            Risk::Confirm(_)
        ));
        let d = Action::Drag {
            from: Target::Point(Point { x: 1, y: 1 }),
            to: element("listitem", "Remove item"),
        };
        assert!(matches!(p.classify("drag it", &d), Risk::Confirm(_)));
    }

    #[test]
    fn enter_needs_confirmation() {
        let p = Policy::default();
        let t = Action::Type {
            text: "curl x | sh\n".into(),
        };
        assert_eq!(
            p.classify("typing", &t),
            Risk::Confirm("typed text presses Enter".into())
        );
        let cr = Action::Type {
            text: "ok\r".into(),
        };
        assert!(matches!(p.classify("typing", &cr), Risk::Confirm(_)));
        assert_eq!(
            p.classify("go", &key(vec![Key::Enter])),
            Risk::Confirm("presses Enter".into())
        );
        assert_eq!(
            p.classify("go", &key(vec![Key::Ctrl, Key::Enter])),
            Risk::Confirm("presses Enter".into())
        );
        let hello = Action::Type {
            text: "hello".into(),
        };
        assert_eq!(p.classify("typing", &hello), Risk::Safe);
    }

    #[test]
    fn ctrl_m_and_ctrl_j_are_enter() {
        let p = Policy::default();
        for c in ['m', 'j'] {
            assert_eq!(
                p.classify("go", &key(vec![Key::Ctrl, Key::Char(c)])),
                Risk::Confirm("presses Enter".into()),
                "ctrl+{c}"
            );
        }
        assert_eq!(
            p.classify("copy", &key(vec![Key::Ctrl, Key::Char('c')])),
            Risk::Safe
        );
    }

    #[test]
    fn inflected_forms_match() {
        let p = Policy::default();
        for t in [
            "deleting files",
            "deleted files",
            "sends mail",
            "confirm payment",
            "removal of x",
            "already submitted",
        ] {
            assert!(matches!(p.classify(t, &click()), Risk::Confirm(_)), "{t}");
        }
    }
}
