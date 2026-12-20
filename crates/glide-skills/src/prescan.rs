//! Cheap, linear pre-checks run on skill YAML *before* it reaches the YAML
//! parser. Skill files are untrusted, and libyaml's scanner is super-linear on
//! deeply nested input, so size, nesting and aliases are bounded here first.
use crate::SkillError;

/// Largest skill file / text accepted.
pub const MAX_YAML_BYTES: usize = 2 * 1024 * 1024;
/// Deepest flow nesting (`[` / `{`) accepted.
pub const MAX_FLOW_DEPTH: usize = 64;
/// Widest indentation (columns) accepted; bounds block nesting depth.
pub const MAX_INDENT: usize = 128;
/// Most block indicators (`- `, `? `, `: `) on one line; bounds `- - - x` nesting.
pub const MAX_LINE_INDICATORS: usize = 64;

/// Reject oversized input, deep flow or block nesting, and any YAML anchor or
/// alias (`&name` / `*name` in node position, outside quotes, comments and
/// block scalars). Skills never need anchors, and rejecting them rules out
/// "billion laughs" expansion regardless of the parser's own limits.
///
/// This is a conservative lexer, not a YAML parser: it may reject some exotic
/// but valid documents (e.g. a multi-line plain scalar whose continuation line
/// starts with `*x`); it never accepts nesting or aliases beyond the limits.
/// Everything `to_yaml` emits passes it.
pub(crate) fn check(text: &str) -> Result<(), SkillError> {
    let bad = |m: &str| Err(SkillError::Invalid(format!("skill YAML rejected: {m}")));
    if text.len() > MAX_YAML_BYTES {
        return bad("larger than 2 MiB");
    }
    let mut quote: Option<u8> = None;
    let mut depth = 0usize;
    // Inside a block scalar: content lines are indented more than this.
    let mut block_scalar: Option<usize> = None;
    for line in text.split('\n') {
        let lb = line.strip_suffix('\r').unwrap_or(line).as_bytes();
        let indent = lb.iter().take_while(|&&c| c == b' ').count();
        let blank = lb[indent..].iter().all(|&c| c == b' ' || c == b'\t');
        if let Some(threshold) = block_scalar {
            if blank || indent > threshold {
                continue;
            }
            block_scalar = None;
        }
        let in_quote_at_start = quote.is_some();
        if !in_quote_at_start && !blank && indent > MAX_INDENT {
            return bad("indentation deeper than 128 columns");
        }
        let mut i = if in_quote_at_start { 0 } else { indent };
        let mut node_start = !in_quote_at_start;
        let mut indicators = 0usize;
        let mut first_token_col: Option<usize> = None;
        // Document markers.
        if !in_quote_at_start
            && (lb.starts_with(b"---") || lb.starts_with(b"..."))
            && matches!(lb.get(3), None | Some(b' ') | Some(b'\t'))
        {
            i = 3;
        }
        while i < lb.len() {
            let c = lb[i];
            let next = lb.get(i + 1).copied();
            let next_is_space = matches!(next, None | Some(b' ') | Some(b'\t'));
            if let Some(q) = quote {
                if q == b'"' {
                    if c == b'\\' {
                        i += 2;
                        continue;
                    }
                    if c == b'"' {
                        quote = None;
                    }
                } else if c == b'\'' {
                    if next == Some(b'\'') {
                        i += 2;
                        continue;
                    }
                    quote = None;
                }
                i += 1;
                continue;
            }
            if c == b' ' || c == b'\t' {
                i += 1;
                continue;
            }
            if c == b'#' && (i == 0 || matches!(lb[i - 1], b' ' | b'\t')) {
                break;
            }
            if node_start {
                let is_block_indicator = matches!(c, b'-' | b'?') && next_is_space;
                match c {
                    b'"' | b'\'' => {
                        quote = Some(c);
                        node_start = false;
                    }
                    b'&' | b'*' if !next_is_space => {
                        return bad("anchors and aliases are not allowed")
                    }
                    b'-' | b'?' | b':' if next_is_space => {
                        indicators += 1;
                        if indicators > MAX_LINE_INDICATORS {
                            return bad("too many nested block indicators on one line");
                        }
                    }
                    b'!' => {
                        // A tag: skip it, the node (and a possible anchor) follows.
                        while i < lb.len() && !matches!(lb[i], b' ' | b'\t') {
                            i += 1;
                        }
                        continue;
                    }
                    b'[' | b'{' => {
                        depth += 1;
                        if depth > MAX_FLOW_DEPTH {
                            return bad("flow nesting deeper than 64");
                        }
                    }
                    b']' | b'}' => {
                        depth = depth.saturating_sub(1);
                        node_start = false;
                    }
                    b',' if depth > 0 => {}
                    b'|' | b'>' if depth == 0 => {
                        block_scalar = Some(first_token_col.unwrap_or(indent));
                        break;
                    }
                    _ => node_start = false,
                }
                if first_token_col.is_none() && !is_block_indicator {
                    first_token_col = Some(i);
                }
            } else {
                let flow_next = matches!(next, Some(b',' | b'[' | b']' | b'{' | b'}'));
                match c {
                    b':' if next_is_space || (depth > 0 && flow_next) => {
                        indicators += 1;
                        if indicators > MAX_LINE_INDICATORS {
                            return bad("too many nested block indicators on one line");
                        }
                        node_start = true;
                    }
                    b',' if depth > 0 => node_start = true,
                    b'[' | b'{' if depth > 0 => {
                        depth += 1;
                        if depth > MAX_FLOW_DEPTH {
                            return bad("flow nesting deeper than 64");
                        }
                        node_start = true;
                    }
                    b']' | b'}' if depth > 0 => depth -= 1,
                    _ => {}
                }
            }
            i += 1;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn rejected_fast(text: &str) {
        let start = Instant::now();
        let r = check(text);
        assert!(start.elapsed() < Duration::from_millis(100), "too slow");
        assert!(matches!(r, Err(SkillError::Invalid(_))), "{r:?}");
    }

    #[test]
    fn deep_flow_nesting_is_rejected_fast() {
        rejected_fast(&format!("name: {}", "[".repeat(200_000)));
        rejected_fast(&format!("name: {}", "{a: ".repeat(40_000)));
        let ok = format!("x: {}1{}", "[".repeat(64), "]".repeat(64));
        assert!(check(&ok).is_ok());
        let bad = format!("x: {}1{}", "[".repeat(65), "]".repeat(65));
        assert!(check(&bad).is_err());
    }

    #[test]
    fn deep_block_nesting_is_rejected_fast() {
        let mut deep = String::new();
        for i in 0..2000 {
            deep.push_str(&" ".repeat(i));
            deep.push_str("a:\n");
        }
        rejected_fast(&deep);
        rejected_fast(&format!("{}x\n", "- ".repeat(100_000)));
        rejected_fast(&format!("{}x\n", "? ".repeat(100_000)));
    }

    #[test]
    fn oversize_is_rejected() {
        let big = format!("name: x\n#{}\n", "a".repeat(MAX_YAML_BYTES));
        rejected_fast(&big);
    }

    #[test]
    fn anchors_and_aliases_are_rejected() {
        let laughs = "a: &a [\"lol\",\"lol\"]\nb: &b [*a,*a,*a]\nc: [*b,*b,*b]\n";
        rejected_fast(laughs);
        for bad in [
            "x: &a 1\n",
            "x: *a\n",
            "- &a x\n",
            "- *a\n",
            "x: [1, *a]\n",
            "x: {k: *a}\n",
            "&a x: 1\n",
            "x: !tag &a 1\n",
            "--- &a\nx: 1\n",
            "x:\n  - y: 1\n    z: *a\n",
        ] {
            assert!(check(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn literal_ampersands_and_stars_are_fine() {
        for ok in [
            "x: a & b\n",
            "x: a *b* c\n",
            "x: \"*a\"\n",
            "x: '&a'\n",
            "x: 'it''s *a'\n",
            "x: \"q \\\" *a\"\n",
            "x: * \n",
            "x: a&b\n",
            "x: |\n  *a\n  - &b\n  y: *c\n",
            "- text: >-\n    &a\n    *b\nz: 1\n",
            "x: 1 # &a *b\n",
            "x: \"multi\n  *line\"\n",
            "combo: [ctrl, s]\n",
        ] {
            assert!(check(ok).is_ok(), "{ok:?}");
        }
    }

    #[test]
    fn block_scalar_ends_at_dedent() {
        let doc = "- text: |\n    fine *a\n  other: *b\n";
        assert!(check(doc).is_err());
    }
}
