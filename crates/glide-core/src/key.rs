use crate::CoreError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Key {
    Ctrl,
    Shift,
    Alt,
    Meta,
    Enter,
    Tab,
    Escape,
    Backspace,
    Delete,
    Space,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
    Char(char),
}

pub fn parse_combo(s: &str) -> Result<Vec<Key>, CoreError> {
    if s.trim().is_empty() {
        return Err(CoreError::EmptyCombo);
    }
    s.split('+').map(|part| parse_key(part.trim())).collect()
}

fn parse_key(raw: &str) -> Result<Key, CoreError> {
    let lower = raw.to_lowercase();
    let key = match lower.as_str() {
        "ctrl" | "control" => Key::Ctrl,
        "shift" => Key::Shift,
        "alt" | "option" => Key::Alt,
        "meta" | "cmd" | "command" | "super" | "win" => Key::Meta,
        "enter" | "return" => Key::Enter,
        "tab" => Key::Tab,
        "esc" | "escape" => Key::Escape,
        "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "space" => Key::Space,
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        _ => {
            let mut chars = lower.chars();
            match (chars.next(), chars.as_str()) {
                (Some(c), "") => Key::Char(c),
                (Some('f'), num) => match num.parse::<u8>() {
                    Ok(n @ 1..=12) => Key::F(n),
                    _ => return Err(CoreError::UnknownKey(raw.to_string())),
                },
                _ => return Err(CoreError::UnknownKey(raw.to_string())),
            }
        }
    };
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modifier_combo_case_insensitive() {
        assert_eq!(
            parse_combo("Ctrl+Shift+s").unwrap(),
            vec![Key::Ctrl, Key::Shift, Key::Char('s')]
        );
    }

    #[test]
    fn parses_aliases_and_named_keys() {
        assert_eq!(
            parse_combo("cmd+enter").unwrap(),
            vec![Key::Meta, Key::Enter]
        );
        assert_eq!(
            parse_combo("control+esc").unwrap(),
            vec![Key::Ctrl, Key::Escape]
        );
        assert_eq!(parse_combo("alt+f4").unwrap(), vec![Key::Alt, Key::F(4)]);
        assert_eq!(parse_combo("pagedown").unwrap(), vec![Key::PageDown]);
    }

    #[test]
    fn trims_whitespace() {
        assert_eq!(
            parse_combo(" ctrl + c ").unwrap(),
            vec![Key::Ctrl, Key::Char('c')]
        );
    }

    #[test]
    fn rejects_empty_and_unknown() {
        assert_eq!(parse_combo(""), Err(CoreError::EmptyCombo));
        assert_eq!(
            parse_combo("ctrl+"),
            Err(CoreError::UnknownKey(String::new()))
        );
        assert_eq!(
            parse_combo("hyper"),
            Err(CoreError::UnknownKey("hyper".into()))
        );
        assert_eq!(parse_combo("f13"), Err(CoreError::UnknownKey("f13".into())));
    }
}
