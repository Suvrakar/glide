use crate::CoreError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

impl Key {
    /// Canonical, model-friendly name; `parse_combo(&k.name())` returns `[k]`.
    pub fn name(&self) -> String {
        match self {
            Key::Ctrl => "ctrl".into(),
            Key::Shift => "shift".into(),
            Key::Alt => "alt".into(),
            Key::Meta => "meta".into(),
            Key::Enter => "enter".into(),
            Key::Tab => "tab".into(),
            Key::Escape => "escape".into(),
            Key::Backspace => "backspace".into(),
            Key::Delete => "delete".into(),
            Key::Space => "space".into(),
            Key::Up => "up".into(),
            Key::Down => "down".into(),
            Key::Left => "left".into(),
            Key::Right => "right".into(),
            Key::Home => "home".into(),
            Key::End => "end".into(),
            Key::PageUp => "pageup".into(),
            Key::PageDown => "pagedown".into(),
            Key::F(n) => format!("f{n}"),
            Key::Char(c) => c.to_string(),
        }
    }
}

impl Serialize for Key {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.name())
    }
}

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        parse_key(s.trim()).map_err(serde::de::Error::custom)
    }
}

/// Serde helpers for `Action::Key.combo`: an array of key names, or one `"ctrl+s"` string.
pub(crate) mod combo_serde {
    use super::{parse_combo, Key};
    use serde::{Deserialize, Deserializer};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        One(String),
        Many(Vec<Key>),
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Key>, D::Error> {
        match Raw::deserialize(d)? {
            Raw::One(s) => parse_combo(&s).map_err(serde::de::Error::custom),
            Raw::Many(v) => Ok(v),
        }
    }
}

pub fn parse_combo(s: &str) -> Result<Vec<Key>, CoreError> {
    if s.trim().is_empty() {
        return Err(CoreError::EmptyCombo);
    }
    s.split('+').map(|part| parse_key(part.trim())).collect()
}

pub(crate) fn parse_key(raw: &str) -> Result<Key, CoreError> {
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

    #[test]
    fn key_names_round_trip_through_parser() {
        let keys = [
            Key::Ctrl,
            Key::Shift,
            Key::Alt,
            Key::Meta,
            Key::Enter,
            Key::Tab,
            Key::Escape,
            Key::Backspace,
            Key::Delete,
            Key::Space,
            Key::Up,
            Key::Down,
            Key::Left,
            Key::Right,
            Key::Home,
            Key::End,
            Key::PageUp,
            Key::PageDown,
            Key::F(1),
            Key::F(12),
            Key::Char('a'),
            Key::Char('7'),
        ];
        for k in keys {
            assert_eq!(
                parse_combo(&k.name()).unwrap(),
                vec![k],
                "name {}",
                k.name()
            );
        }
    }
}
