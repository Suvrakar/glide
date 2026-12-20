//! Native OS yes/no dialog. Fails closed: anything but an explicit Yes is No.
use crate::{sanitize, Confirmer};

/// A planned dialog process: program, args and env (never a shell string).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogCmd {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

const TITLE: &str = "Glide: confirm action";

fn s(v: &str) -> String {
    v.to_string()
}

/// kdialog renders its text as Qt rich text; neutralize markup.
fn qt_escape(v: &str) -> String {
    v.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Sanitizes the question (single line, max 600 chars) then plans the dialog.
pub fn plan_confirmation(
    os: &str,
    question: &str,
    have: &dyn Fn(&str) -> bool,
) -> Option<DialogCmd> {
    dialog_command(os, &sanitize(question, 600), have)
}

/// Pure planner. `have(prog)` says whether a program is on PATH.
/// The question is only ever an argv element or an env value, never spliced
/// into a shell or script string.
pub fn dialog_command(os: &str, question: &str, have: &dyn Fn(&str) -> bool) -> Option<DialogCmd> {
    match os {
        "linux" => {
            if have("zenity") {
                Some(DialogCmd {
                    program: s("zenity"),
                    args: vec![
                        s("--question"),
                        s("--title"),
                        s(TITLE),
                        s("--text"),
                        s(question),
                        s("--no-markup"),
                        s("--default-cancel"),
                        s("--width"),
                        s("480"),
                    ],
                    env: vec![],
                })
            } else if have("kdialog") {
                Some(DialogCmd {
                    program: s("kdialog"),
                    args: vec![s("--title"), s(TITLE), s("--yesno"), s(&qt_escape(question))],
                    env: vec![],
                })
            } else {
                None
            }
        }
        "macos" => Some(DialogCmd {
            program: s("osascript"),
            args: vec![
                s("-e"),
                s("on run argv"),
                s("-e"),
                s("display dialog (item 1 of argv) with title \"Glide: confirm action\" buttons {\"Deny\",\"Allow\"} default button \"Deny\" cancel button \"Deny\""),
                s("-e"),
                s("end run"),
                format!("Glide wants to: {question}"),
            ],
            env: vec![],
        }),
        "windows" => Some(DialogCmd {
            program: s("powershell"),
            args: vec![
                s("-NoProfile"),
                s("-NonInteractive"),
                s("-Command"),
                s("Add-Type -AssemblyName System.Windows.Forms; if ([System.Windows.Forms.MessageBox]::Show($env:GLIDE_Q,'Glide: confirm action','YesNo','Warning','Button2') -eq 'Yes') { exit 0 } else { exit 1 }"),
            ],
            env: vec![(s("GLIDE_Q"), s(question))],
        }),
        _ => None,
    }
}

fn on_path(prog: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| {
        dir.join(prog).is_file() || (cfg!(windows) && dir.join(format!("{prog}.exe")).is_file())
    })
}

/// Asks via a native OS dialog. Only exit status 0 (explicit Yes) allows.
pub struct DialogConfirmer;

impl Confirmer for DialogConfirmer {
    fn confirm(&mut self, question: &str) -> bool {
        let q = sanitize(question, 600);
        let Some(cmd) = plan_confirmation(std::env::consts::OS, question, &on_path) else {
            eprintln!("glide: refusing \"{q}\" (no confirmation dialog available)");
            return false;
        };
        let mut c = std::process::Command::new(&cmd.program);
        c.args(&cmd.args)
            .envs(cmd.env.iter().map(|(k, v)| (k, v)))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::inherit());
        match c.status() {
            Ok(st) if st.success() => true,
            Ok(st) => {
                eprintln!("glide: confirmation declined or dialog failed ({st})");
                false
            }
            Err(e) => {
                eprintln!("glide: could not run {}: {e}", cmd.program);
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_prefers_zenity_then_kdialog_else_none() {
        let z = dialog_command("linux", "ok?", &|p| p == "zenity").unwrap();
        assert_eq!(z.program, "zenity");
        assert!(z.args.contains(&"--question".to_string()));
        assert!(z.args.contains(&"ok?".to_string()));
        let k = dialog_command("linux", "ok?", &|p| p == "kdialog").unwrap();
        assert_eq!(k.program, "kdialog");
        assert!(dialog_command("linux", "ok?", &|_| false).is_none());
    }

    #[test]
    fn macos_passes_question_as_argv_not_script() {
        let q = "evil\" & do shell script \"rm -rf ~\"";
        let c = dialog_command("macos", q, &|_| true).unwrap();
        assert_eq!(c.program, "osascript");
        assert_eq!(c.args.last().unwrap(), &format!("Glide wants to: {q}"));
        assert!(c.args[..c.args.len() - 1]
            .iter()
            .all(|a| !a.contains("rm -rf")));
    }

    #[test]
    fn windows_passes_question_via_env() {
        let c = dialog_command("windows", "q'; Remove-Item C:\\ #", &|_| true).unwrap();
        assert_eq!(c.program, "powershell");
        assert!(c
            .env
            .iter()
            .any(|(k, v)| k == "GLIDE_Q" && v.contains("Remove-Item")));
        assert!(c.args.iter().all(|a| !a.contains("Remove-Item")));
    }

    #[test]
    fn zenity_disables_markup_and_defaults_to_cancel() {
        let z = dialog_command("linux", "q", &|p| p == "zenity").unwrap();
        assert!(z.args.contains(&"--no-markup".to_string()));
        assert!(z.args.contains(&"--default-cancel".to_string()));
    }

    #[test]
    fn kdialog_escapes_rich_text() {
        let k = dialog_command("linux", "a <b> & c", &|p| p == "kdialog").unwrap();
        assert!(k.args.contains(&"a &lt;b&gt; &amp; c".to_string()));
        assert!(!k.args.iter().any(|a| a.contains("<b>")));
    }

    #[test]
    fn macos_prefixes_question_so_it_cannot_be_an_option() {
        let q = "-e do shell script \"x\"";
        let c = dialog_command("macos", q, &|_| true).unwrap();
        assert!(c.args.last().unwrap().starts_with("Glide wants to: "));
        assert!(c.args.iter().all(|a| a != q));
    }

    #[test]
    fn plan_confirmation_sanitizes_and_truncates() {
        let q = format!("line1\n{}", "a".repeat(5000));
        let c = plan_confirmation("linux", &q, &|p| p == "zenity").unwrap();
        let qa = &c.args[c.args.iter().position(|a| a == "--text").unwrap() + 1];
        assert!(!qa.contains('\n'));
        assert!(qa.chars().count() <= 601, "{}", qa.chars().count());
        let m = plan_confirmation("macos", &q, &|_| true).unwrap();
        let ma = m.args.last().unwrap();
        assert!(!ma.contains('\n'));
        assert!(ma.chars().count() <= 601 + "Glide wants to: ".len());
    }

    #[test]
    fn unknown_os_is_none() {
        assert!(dialog_command("plan9", "q", &|_| true).is_none());
    }
}
