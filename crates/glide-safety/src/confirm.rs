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
        let mut line = String::new();
        if stdin.lock().read_line(&mut line).is_err() {
            return false;
        }
        matches!(line.trim().to_lowercase().as_str(), "y" | "yes")
    }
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

    #[test]
    fn scripted_answers_in_order_then_refuses() {
        let mut c = ScriptedConfirmer::new(vec![true, false]);
        assert!(c.confirm("a"));
        assert!(!c.confirm("b"));
        assert!(!c.confirm("c"));
        assert_eq!(c.asked, vec!["a", "b", "c"]);
    }
}
