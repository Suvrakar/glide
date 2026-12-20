use anyhow::Result;
use clap::{Parser, Subcommand};
use glide_core::{parse_combo, Action, MouseButton, Point, Target};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(name = "glide", version, about = "Open-source desktop agent")]
pub struct Cli {
    /// Print actions as JSON instead of executing them.
    #[arg(long, global = true)]
    pub dry_run: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Open the desktop app: do a task, confirm risky steps, replay skills, settings.
    Gui,
    /// First-time setup: choose a provider and model, enter the API key
    /// (hidden), test it and save it to the config file (owner-only).
    Setup {
        /// Config file to write (default: GLIDE_CONFIG or <config dir>/glide/config.toml).
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Save a screenshot of the primary monitor as PNG.
    Shot {
        #[arg(short, long, default_value = "screenshot.png")]
        output: PathBuf,
        /// Downscale so the longest side is at most N pixels.
        #[arg(long)]
        max_side: Option<u32>,
    },
    /// Click at absolute screen coordinates.
    Click {
        x: i32,
        y: i32,
        #[arg(long)]
        right: bool,
        #[arg(long)]
        double: bool,
    },
    /// Type text.
    Type { text: String },
    /// Press a key combo, e.g. ctrl+s.
    Key { combo: String },
    /// Scroll vertically by DY (negative = up), optionally horizontally.
    Scroll {
        #[arg(allow_hyphen_values = true)]
        dy: i32,
        #[arg(long, default_value_t = 0, allow_hyphen_values = true)]
        dx: i32,
    },
    /// Let the AI do a task on your desktop, e.g. glide do "open the calculator".
    Do {
        /// What you want done, in plain words.
        task: String,
        #[command(flatten)]
        opts: RunOpts,
        /// Save a successful run as a replayable skill (YAML) at this path.
        /// Edit the file afterwards to turn literals into `{{param}}` placeholders.
        /// Typed text is saved verbatim — review before sharing. The file is
        /// owner-only. Exit code 3: the task finished but the skill was not saved.
        #[arg(long, value_name = "PATH")]
        save: Option<std::path::PathBuf>,
        /// Name for the saved skill (default: the file name without extension).
        #[arg(long, requires = "save")]
        name: Option<String>,
        /// Overwrite the --save file if it already exists.
        #[arg(long, requires = "save")]
        force: bool,
    },
    /// Teach a skill by doing the task yourself (X11, Windows, macOS; not Wayland).
    /// Press Ctrl+Alt+End to finish (on a Mac keyboard: Ctrl+Option+fn+Right).
    /// Everything you type is saved in the file.
    Record {
        /// Where to save the skill (YAML).
        path: std::path::PathBuf,
        /// Name for the skill (default: the file name without extension).
        #[arg(long)]
        name: Option<String>,
        /// Overwrite an existing skill file.
        #[arg(long)]
        force: bool,
    },
    /// Replay a saved skill, e.g. glide run note.yaml --param title=Hello.
    /// Risky steps still ask; a lost target is healed by the model (unless --no-heal).
    Run {
        /// The skill file (YAML).
        path: std::path::PathBuf,
        /// A skill parameter, NAME=VALUE (repeatable).
        #[arg(long = "param", value_name = "NAME=VALUE", value_parser = parse_param)]
        params: Vec<(String, String)>,
        /// Never call the model: a step whose target is lost fails (unless --allow-fallback).
        #[arg(long)]
        no_heal: bool,
        /// Use a lost target's recorded point, but only with --no-heal or when no model
        /// is available; if healing was tried and failed, the step still fails.
        #[arg(long)]
        allow_fallback: bool,
        /// After a successful run, write healed steps back into the skill file.
        #[arg(long, conflicts_with = "no_heal")]
        update: bool,
        #[arg(long, value_enum)]
        provider: Option<crate::config::Provider>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        base_url: Option<String>,
        /// Config file (default: <config dir>/glide/config.toml).
        #[arg(long)]
        config: Option<std::path::PathBuf>,
        /// Don't read the accessibility tree (screenshots only).
        #[arg(long)]
        no_a11y: bool,
        /// Heal only with a local Ollama: no proxies, no redirects; nothing leaves this machine.
        #[arg(long)]
        offline: bool,
    },
    /// Speak a task: press Enter, talk, press Enter. Transcribed locally, shown, and run only if you confirm.
    Listen {
        #[command(flatten)]
        opts: RunOpts,
        /// Whisper model (tiny, base, small, tiny.en, base.en, small.en). Default: [voice] model or base.
        #[arg(long)]
        voice_model: Option<String>,
        /// Spoken language code (e.g. en, de) or auto.
        #[arg(long)]
        language: Option<String>,
        /// Stop recording after N seconds (1-300).
        #[arg(long)]
        max_seconds: Option<u32>,
        /// Also stop after 1.5 s of silence.
        #[arg(long)]
        auto_stop: bool,
        /// Microphone: part of the device name (see `glide voice devices`).
        #[arg(long)]
        device: Option<String>,
    },
    /// Manage local speech-to-text.
    Voice {
        #[command(subcommand)]
        cmd: VoiceCmd,
    },
    /// Run an MCP server on stdio so Claude Code, Codex or Cursor can drive your desktop.
    Mcp {
        /// Maximum input actions per session.
        #[arg(long, default_value_t = 200)]
        max_actions: u32,
        /// Default screenshot long side when the client doesn't specify one (256-2048, default 1280).
        #[arg(long)]
        max_side: Option<u32>,
        /// Don't read the accessibility tree (no a11y_tree tool, no element checks).
        #[arg(long)]
        no_a11y: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum VoiceCmd {
    /// List voice models and whether they are installed.
    List,
    /// Download a voice model (verified by SHA-256). The only Glide command that downloads.
    DownloadModel {
        name: String,
        /// Download again even if a verified copy is installed.
        #[arg(long)]
        force: bool,
        /// Download even though the config has preset = "offline".
        #[arg(long)]
        allow_online: bool,
    },
    /// Transcribe a WAV file locally (needs the voice feature).
    Transcribe {
        wav: PathBuf,
        #[arg(long)]
        voice_model: Option<String>,
        #[arg(long)]
        language: Option<String>,
    },
    /// List microphones (needs the voice feature).
    Devices,
}

/// Model and run options shared by `do` and `listen`.
#[derive(Debug, clap::Args, Clone, Default)]
pub struct RunOpts {
    #[arg(long, value_enum)]
    pub provider: Option<crate::config::Provider>,
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long)]
    pub base_url: Option<String>,
    #[arg(long)]
    pub max_steps: Option<u32>,
    /// Config file (default: <config dir>/glide/config.toml).
    #[arg(long)]
    pub config: Option<PathBuf>,
    /// Guarantee nothing leaves this machine: local Ollama only, no proxies, no redirects.
    #[arg(long)]
    pub offline: bool,
    /// Don't read the accessibility tree (screenshots only).
    #[arg(long)]
    pub no_a11y: bool,
}

impl Command {
    /// Converts an input command into an `Action`. `Shot` returns `None`.
    pub fn to_action(&self) -> Result<Option<Action>> {
        Ok(Some(match self {
            Command::Shot { .. }
            | Command::Do { .. }
            | Command::Record { .. }
            | Command::Run { .. }
            | Command::Listen { .. }
            | Command::Voice { .. }
            | Command::Mcp { .. }
            | Command::Setup { .. }
            | Command::Gui => return Ok(None),
            Command::Click {
                x,
                y,
                right,
                double,
            } => Action::Click {
                target: Target::Point(Point { x: *x, y: *y }),
                button: if *right {
                    MouseButton::Right
                } else {
                    MouseButton::Left
                },
                count: if *double { 2 } else { 1 },
            },
            Command::Type { text } => Action::Type { text: text.clone() },
            Command::Key { combo } => Action::Key {
                combo: parse_combo(combo)?,
            },
            Command::Scroll { dy, dx } => Action::Scroll {
                target: None,
                dx: *dx,
                dy: *dy,
            },
        }))
    }
}

/// Parses `--param NAME=VALUE` (the value may contain `=`).
pub fn parse_param(s: &str) -> Result<(String, String), String> {
    match s.split_once('=') {
        Some((k, v)) if !k.trim().is_empty() => Ok((k.trim().to_string(), v.to_string())),
        _ => Err(format!("expected NAME=VALUE, got {s:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_param_splits_on_first_equals() {
        assert_eq!(parse_param("a=b=c"), Ok(("a".into(), "b=c".into())));
        assert_eq!(parse_param("title="), Ok(("title".into(), String::new())));
        assert!(parse_param("novalue").is_err());
        assert!(parse_param("=x").is_err());
    }
}
