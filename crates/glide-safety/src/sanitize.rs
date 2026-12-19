/// Make untrusted text safe to print on a terminal: control characters become
/// spaces, Unicode bidi and invisible format controls are removed, and the
/// result is truncated to `max` chars (plus "…").
pub fn sanitize(s: &str, max: usize) -> String {
    let cleaned: String = s
        .chars()
        .filter(|c| !is_bidi_or_format(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    truncate(cleaned, max)
}

/// Remove bidi/zero-width characters and all control characters, without
/// truncating or substituting spaces.
pub fn strip_invisible(s: &str) -> String {
    s.chars()
        .filter(|c| !is_bidi_or_format(*c) && !c.is_control())
        .collect()
}

fn truncate(cleaned: String, max: usize) -> String {
    if cleaned.chars().count() > max {
        let mut t: String = cleaned.chars().take(max).collect();
        t.push('…');
        t
    } else {
        cleaned
    }
}

/// Zero-width, directional and BOM characters that can hide or reorder text.
fn is_bidi_or_format(c: char) -> bool {
    matches!(
        c,
        '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}'
    )
}

#[cfg(test)]
mod tests {
    use super::{sanitize, strip_invisible};

    #[test]
    fn replaces_control_chars() {
        assert_eq!(sanitize("a\nb\r\tc", 200), "a b  c");
    }

    #[test]
    fn truncates_on_char_boundary() {
        let s = "é".repeat(300);
        let out = sanitize(&s, 200);
        assert_eq!(out.chars().count(), 201);
        assert!(out.ends_with('…'));
        assert_eq!(sanitize("short", 200), "short");
    }

    #[test]
    fn strips_escape_sequences_introducer() {
        let out = sanitize("\x1b[2Jhi", 200);
        assert!(!out.contains('\x1b'), "{out:?}");
        assert!(out.ends_with("hi"));
    }

    #[test]
    fn removes_bidi_and_format_controls() {
        assert_eq!(sanitize("abc\u{202E}def", 200), "abcdef");
        for c in [
            '\u{200B}', '\u{200F}', '\u{202A}', '\u{202E}', '\u{2066}', '\u{2069}', '\u{FEFF}',
        ] {
            assert_eq!(sanitize(&format!("x{c}y"), 200), "xy", "U+{:04X}", c as u32);
        }
    }

    #[test]
    fn strip_invisible_removes_without_truncating() {
        assert_eq!(strip_invisible("a\u{202E}b\u{200B}c"), "abc");
        assert_eq!(strip_invisible("a\nb\x1b"), "ab");
        let long = "x".repeat(5000);
        assert_eq!(strip_invisible(&long).chars().count(), 5000);
    }
}
