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
                        s("--width"),
                        s("480"),
                    ],
                    env: vec![],
                })
            } else if have("kdialog") {
                Some(DialogCmd {
                    program: s("kdialog"),
                    args: vec![s("--title"), s(TITLE), s("--yesno"), s(question)],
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
                s(question),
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
        let Some(cmd) = dialog_command(std::env::consts::OS, &q, &on_path) else {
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
        assert_eq!(c.args.last().unwrap(), q);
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
    fn unknown_os_is_none() {
        assert!(dialog_command("plan9", "q", &|_| true).is_none());
    }
}
