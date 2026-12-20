use std::collections::VecDeque;
use std::io::{BufRead, IsTerminal, Write};

/// Asks the human. Implementations must never be driven by model output.
pub trait Confirmer {
    fn confirm(&mut self, question: &str) -> bool;
}

/// Asks on the terminal; refuses when stdin is not interactive.
pub struct TerminalConfirmer;

impl Confirmer for TerminalConfirmer {
    fn confirm(&mut self, question: &str) -> bool {
        let stdin = std::io::stdin();
        if !stdin.is_terminal() {
            eprintln!("glide: refusing \"{question}\" (no interactive terminal to confirm)");
            return false;
        }
        eprint!("\n⚠️  {question}\n   Allow? [y/N] ");
        let _ = std::io::stderr().flush();
        flush_tty_input();
        let mut line = String::new();
        if stdin.lock().read_line(&mut line).is_err() {
            return false;
        }
        matches!(line.trim().to_lowercase().as_str(), "y" | "yes")
    }
}

/// Discards keystrokes typed before a prompt appeared (Unix terminals:
/// `tcflush(TCIFLUSH)` on stdin), so type-ahead can't answer it. Returns
/// whether anything was flushed; a no-op when stdin isn't a terminal.
pub fn flush_tty_input() -> bool {
    flush_input_of(&std::io::stdin())
}

#[cfg(unix)]
fn flush_input_of<F: std::os::fd::AsFd + IsTerminal>(f: &F) -> bool {
    f.is_terminal() && rustix::termios::tcflush(f, rustix::termios::QueueSelector::IFlush).is_ok()
}

#[cfg(not(unix))]
fn flush_input_of<F: IsTerminal>(_f: &F) -> bool {
    false
}

/// Pre-programmed answers, for tests. Answers `false` once the script runs out.
pub struct ScriptedConfirmer {
    answers: VecDeque<bool>,
    pub asked: Vec<String>,
}

impl ScriptedConfirmer {
    pub fn new(answers: Vec<bool>) -> Self {
        ScriptedConfirmer {
            answers: answers.into(),
            asked: Vec::new(),
        }
    }
}

impl Confirmer for ScriptedConfirmer {
    fn confirm(&mut self, question: &str) -> bool {
        self.asked.push(question.to_string());
        self.answers.pop_front().unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn flush_is_a_noop_on_non_terminals() {
        let f = std::fs::File::open("Cargo.toml").unwrap();
        assert!(!flush_input_of(&f));
    }

    #[test]
    fn scripted_answers_in_order_then_refuses() {
        let mut c = ScriptedConfirmer::new(vec![true, false]);
        assert!(c.confirm("a"));
        assert!(!c.confirm("b"));
        assert!(!c.confirm("c"));
        assert_eq!(c.asked, vec!["a", "b", "c"]);
    }
}
