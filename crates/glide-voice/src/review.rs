//! Show the transcript and ask before anything runs.
use crate::transcribe::clean_typed;
use std::io::Write;

const MAX_EDITS: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Review {
    Run { task: String, edited: bool },
    Cancelled,
}

/// Shows `Heard: "<t>"` then `Run this task? [y]es / [e]dit / [N]o: `.
/// y/yes (any case) → Run; e/edit → "New task: " + line, cleaned with `clean_typed`
/// (brackets kept: they are the user's words), then shown as `Task: "<t>"` and asked again (at most 3 edits); anything else, empty, or None (EOF) → Cancelled.
pub fn review_transcript(
    transcript: &str,
    next_line: &mut dyn FnMut() -> Option<String>,
    out: &mut dyn Write,
) -> Review {
    let mut task = transcript.to_string();
    let mut edits = 0u32;
    loop {
        // Output errors are ignored: the answer, not the prompt, decides.
        let label = if edits == 0 { "Heard" } else { "Task" };
        let _ = writeln!(out, "{label}: \"{task}\"");
        let _ = write!(out, "Run this task? [y]es / [e]dit / [N]o: ");
        let _ = out.flush();
        let Some(answer) = next_line() else {
            return Review::Cancelled;
        };
        match answer.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => {
                return Review::Run {
                    task,
                    edited: edits > 0,
                }
            }
            "e" | "edit" if edits < MAX_EDITS => {
                edits += 1;
                let _ = write!(out, "New task: ");
                let _ = out.flush();
                match next_line().as_deref().and_then(clean_typed) {
                    Some(t) => task = t,
                    None => return Review::Cancelled,
                }
            }
            _ => return Review::Cancelled,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(t: &str, lines: &[&str]) -> (Review, String) {
        let mut it = lines.iter().map(|s| s.to_string());
        let mut out = Vec::new();
        let r = review_transcript(t, &mut || it.next(), &mut out);
        (r, String::from_utf8(out).unwrap())
    }

    fn ran(task: &str, edited: bool) -> Review {
        Review::Run {
            task: task.into(),
            edited,
        }
    }

    #[test]
    fn yes_runs() {
        let (r, out) = run("open calc", &["y"]);
        assert_eq!(r, ran("open calc", false));
        assert!(out.contains("Heard: \"open calc\""), "{out}");
        assert!(
            out.contains("Run this task? [y]es / [e]dit / [N]o: "),
            "{out}"
        );
        assert_eq!(run("open calc", &["YES"]).0, ran("open calc", false));
        assert_eq!(run("open calc", &[" Yes \n"]).0, ran("open calc", false));
    }

    #[test]
    fn default_is_no() {
        assert_eq!(run("t", &[""]).0, Review::Cancelled);
    }

    #[test]
    fn eof_is_no() {
        assert_eq!(run("t", &[]).0, Review::Cancelled);
    }

    #[test]
    fn other_text_is_no() {
        assert_eq!(run("t", &["sure"]).0, Review::Cancelled);
    }

    #[test]
    fn edit_then_confirm() {
        let (r, out) = run("open firefux", &["e", "open firefox", "y"]);
        assert_eq!(r, ran("open firefox", true));
        assert!(out.contains("New task: "), "{out}");
        assert!(out.contains("Task: \"open firefox\""), "{out}");
        assert!(!out.contains("Heard: \"open firefox\""), "{out}");
    }

    #[test]
    fn edit_then_decline() {
        assert_eq!(run("t", &["e", "x", "n"]).0, Review::Cancelled);
    }

    #[test]
    fn edit_eof_is_no() {
        assert_eq!(run("t", &["edit"]).0, Review::Cancelled);
    }

    #[test]
    fn edit_limit() {
        let lines = ["e", "a", "e", "b", "e", "c", "e", "d", "y"];
        assert_eq!(run("t", &lines).0, Review::Cancelled);
        let three = ["e", "a", "e", "b", "e", "c", "y"];
        assert_eq!(run("t", &three).0, ran("c", true));
    }

    #[test]
    fn typed_edit_keeps_brackets_and_parens() {
        let (r, _) = run("t", &["e", "open (the) file [draft] *now*", "y"]);
        assert_eq!(r, ran("open (the) file [draft] *now*", true));
    }

    #[test]
    fn edit_text_is_cleaned() {
        let (r, _) = run("t", &["e", "open\x1b[2J notepad\u{202E}", "y"]);
        match r {
            Review::Run { task, edited } => {
                assert!(edited);
                assert!(
                    !task.contains('\x1b') && !task.contains('\u{202E}'),
                    "{task:?}"
                );
                assert_eq!(task, "open notepad");
            }
            other => panic!("{other:?}"),
        }
    }
}
