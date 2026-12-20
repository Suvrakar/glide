mod backend;
mod cli;
mod config;

use anyhow::{bail, Context, Result};
use clap::Parser;
use cli::{Cli, Command};

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    if let Command::Do {
        task,
        provider,
        model,
        base_url,
        max_steps,
        config,
        no_a11y,
    } = &cli.command
    {
        let code = match run_do(
            cli.dry_run,
            task,
            *provider,
            model.clone(),
            base_url.clone(),
            *max_steps,
            config.as_deref(),
            *no_a11y,
        )
        .await
        {
            Ok(code) => code,
            Err(e) => {
                eprintln!(
                    "glide: error: {}",
                    glide_safety::sanitize(&format!("{e:#}"), 2000)
                );
                std::process::exit(1);
            }
        };
        std::process::exit(code);
    }

    if let Command::Mcp {
        max_actions,
        max_side,
        no_a11y,
    } = &cli.command
    {
        if let Err(e) = run_mcp(cli.dry_run, *max_actions, *max_side, *no_a11y).await {
            eprintln!(
                "glide: error: {}",
                glide_safety::sanitize(&format!("{e:#}"), 2000)
            );
            std::process::exit(1);
        }
        // The client is gone: exit now so jobs still queued on the desktop
        // worker are never executed after the disconnect.
        use std::io::Write;
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        std::process::exit(0);
    }

    if let Command::Shot { output, max_side } = &cli.command {
        if cli.dry_run {
            println!(
                "{}",
                serde_json::json!({ "type": "shot", "output": output, "max_side": max_side })
            );
            return Ok(());
        }
        let screen = backend::open_capturer(backend::detect())?
            .capture_primary()
            .context("screen capture failed")?;
        let mut frame = screen.frame;
        if let Some(n) = max_side {
            frame = frame.downscale_to_max(*n);
        }
        std::fs::write(output, frame.to_png()?)
            .with_context(|| format!("writing {}", output.display()))?;
        println!(
            "saved {} ({}x{})",
            output.display(),
            frame.width,
            frame.height
        );
        return Ok(());
    }

    let Some(action) = cli.command.to_action()? else {
        bail!("internal: no action");
    };
    if cli.dry_run {
        println!("{}", serde_json::to_string(&action)?);
        return Ok(());
    }
    let kind = backend::detect();
    // Only the portal reads the config here, so a broken config file does not
    // break plain X11/Windows/macOS input.
    let remember = kind != backend::BackendKind::Portal
        || config::load(None)?.safety.remember_portal_permission;
    let (_capturer, mut input) = backend::open_backend(kind, remember)?;
    input.perform(&action)?;
    Ok(())
}

/// Runs the MCP stdio server. stdout carries protocol frames only; logs go to stderr.
async fn run_mcp(
    dry_run: bool,
    max_actions: u32,
    max_side: Option<u32>,
    no_a11y: bool,
) -> Result<()> {
    use glide_mcp::{serve_stdio, Desktop, GlideServer, WorkerConfig, WorkerHandle};
    use glide_safety::{AuditLog, DialogConfirmer, Policy};

    let cfg = config::load(None)?;
    let remember = cfg.safety.remember_portal_permission;
    let mut policy = Policy::default();
    if let Some(words) = cfg.safety.confirm_words.clone() {
        policy.confirm_words = words;
    }
    if dry_run {
        eprintln!("glide: dry run: no mouse/keyboard input is performed");
    }
    let make = move || -> Result<Desktop, String> {
        let kind = backend::detect();
        let (capturer, input): (_, Box<dyn glide_input::InputDriver>) = if dry_run {
            let c = backend::open_capturer(kind).map_err(|e| format!("{e:#}"))?;
            (c, Box::new(glide_input::RecordingDriver::new()))
        } else {
            backend::open_backend(kind, remember).map_err(|e| format!("{e:#}"))?
        };
        let audit = match config::dirs() {
            Some(d) => match AuditLog::create(&d.data_dir().join("audit")) {
                Ok(a) => {
                    eprintln!("glide: audit log {}", a.path().display());
                    Some(a)
                }
                Err(e) => {
                    eprintln!("glide: WARNING: no audit log ({e}); actions will not be recorded");
                    None
                }
            },
            None => {
                eprintln!("glide: WARNING: no audit log (no home directory)");
                None
            }
        };
        Ok(Desktop {
            capturer,
            input,
            policy,
            confirmer: Box::new(DialogConfirmer),
            audit,
            a11y: open_a11y(no_a11y),
        })
    };
    let worker = WorkerHandle::spawn(
        WorkerConfig {
            max_actions,
            wayland_session: is_wayland_session(),
        },
        make,
    )
    .context("starting desktop worker")?;
    eprintln!("glide: MCP server on stdio (max {max_actions} actions)");
    let mut server = GlideServer::new(worker);
    if let Some(n) = max_side {
        server = server.with_default_max_side(n);
    }
    serve_stdio(server).await
}

#[allow(clippy::too_many_arguments)]
async fn run_do(
    dry_run: bool,
    task: &str,
    provider: Option<config::Provider>,
    model: Option<String>,
    base_url: Option<String>,
    max_steps: Option<u32>,
    config_path: Option<&std::path::Path>,
    no_a11y: bool,
) -> Result<i32> {
    use glide_capture::Capturer;
    use glide_engine::{Agent, AgentOptions, Outcome, StepRecord};
    use glide_input::{InputDriver, RecordingDriver};
    use glide_safety::{AuditLog, Policy, TerminalConfirmer};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let mut cfg = config::load(config_path)?;
    if let Some(p) = provider {
        cfg.model.provider = p;
    }
    if model.is_some() {
        cfg.model.model = model;
    }
    if base_url.is_some() {
        cfg.model.base_url = base_url;
    }
    let resolved = config::resolve(&cfg.model)?;
    if config::key_withheld(&cfg.model, &resolved) {
        eprintln!("glide: not sending API key to non-local plain-http endpoint");
    }
    let provider = config::build_provider(&resolved)?;

    let mut policy = Policy::default();
    if let Some(words) = cfg.safety.confirm_words.clone() {
        policy.confirm_words = words;
    }

    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    ctrlc::set_handler(move || {
        if flag.swap(true, Ordering::SeqCst) {
            std::process::exit(130);
        }
        eprintln!("\nglide: stopping after the current step (Ctrl+C again to quit now)");
    })?;

    let mut audit = match config::dirs() {
        Some(d) => match AuditLog::create(&d.data_dir().join("audit")) {
            Ok(a) => Some(a),
            Err(e) => {
                eprintln!("glide: WARNING: no audit log ({e}); steps will not be recorded");
                None
            }
        },
        None => {
            eprintln!(
                "glide: WARNING: no audit log (no home directory); steps will not be recorded"
            );
            None
        }
    };
    if let Some(a) = &audit {
        eprintln!("glide: audit log {}", a.path().display());
    }
    if dry_run {
        eprintln!(
            "glide: dry run: screenshots are still sent to the model; no mouse/keyboard input is performed"
        );
    }
    let suffix = if dry_run {
        " (dry run: no input sent)"
    } else {
        ""
    };
    eprintln!(
        "glide: {:?} / {}{}",
        resolved.provider, resolved.model, suffix
    );

    // Backend is opened only after config/model resolution above, so config
    // errors fail before any portal dialog.
    let kind = backend::detect();
    let (capturer, mut real_input): (Box<dyn Capturer>, Option<Box<dyn InputDriver>>) = if dry_run {
        (backend::open_capturer(kind)?, None)
    } else {
        let (c, i) = backend::open_backend(kind, cfg.safety.remember_portal_permission)?;
        (c, Some(i))
    };
    let a11y = open_a11y(no_a11y);
    let mut dry_input = RecordingDriver::new();
    let input: &mut dyn InputDriver = match real_input.as_mut() {
        Some(i) => i.as_mut(),
        None => &mut dry_input,
    };
    let mut confirmer = TerminalConfirmer;
    let mut on_step = |r: &StepRecord| eprintln!("{}", step_line(r));
    let mut agent = Agent {
        capturer: capturer.as_ref(),
        input,
        model: provider.as_ref(),
        policy: &policy,
        confirmer: &mut confirmer,
        audit: audit.as_mut(),
        cancel,
        options: AgentOptions {
            max_steps: effective_max_steps(dry_run, max_steps, cfg.safety.max_steps),
            wayland_session: is_wayland_session(),
            ..AgentOptions::default()
        },
        on_step: &mut on_step,
        a11y: a11y.as_deref(),
    };
    Ok(match agent.run(task).await? {
        Outcome::Done(summary) => {
            println!("{}", glide_safety::sanitize(&summary, 2000));
            0
        }
        Outcome::MaxSteps => {
            eprintln!("glide: stopped after the step limit without finishing");
            2
        }
        Outcome::Cancelled => {
            eprintln!("glide: cancelled");
            130
        }
    })
}

/// Whether this is a Wayland session (accessibility positions untrusted).
fn is_wayland_session() -> bool {
    glide_engine::wayland_session(
        std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
        std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
    )
}

/// The platform's accessibility provider unless disabled, with a stderr note.
fn open_a11y(disabled: bool) -> Option<Box<dyn glide_a11y::A11yProvider>> {
    let provider = if disabled {
        None
    } else {
        glide_a11y::platform_provider()
    };
    eprintln!("{}", a11y_status(disabled, provider.is_some()));
    provider
}

fn a11y_status(disabled: bool, available: bool) -> &'static str {
    match (disabled, available) {
        (true, _) => "glide: accessibility tree: off (--no-a11y)",
        (false, true) => "glide: accessibility tree: on (falls back to screenshots if unavailable)",
        (false, false) => "glide: accessibility tree: off (not supported on this platform yet)",
    }
}

/// Step limit for `glide do`: an explicit --max-steps wins; a dry run defaults to 1.
fn effective_max_steps(dry_run: bool, flag: Option<u32>, configured: u32) -> u32 {
    match flag {
        Some(n) => n,
        None if dry_run => 1,
        None => configured,
    }
}

/// One progress line per step, with model-controlled text made terminal-safe.
fn step_line(r: &glide_engine::StepRecord) -> String {
    use glide_safety::sanitize;
    let json = serde_json::to_string(&r.action).unwrap_or_default();
    format!(
        "[{}] {}\n    -> {}  ({}: {})",
        r.step,
        sanitize(&r.thought, 300),
        sanitize(&json, 500),
        r.decision,
        sanitize(&r.result, 300)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_core::Action;
    use glide_engine::StepRecord;

    #[test]
    fn a11y_status_lines() {
        assert!(a11y_status(true, true).ends_with("off (--no-a11y)"));
        assert!(a11y_status(false, true).contains(": on"));
        assert!(a11y_status(false, false).contains("not supported"));
    }

    #[test]
    fn no_a11y_flag_parses() {
        use clap::Parser;
        let c = Cli::try_parse_from(["glide", "do", "x", "--no-a11y"]).unwrap();
        assert!(matches!(c.command, Command::Do { no_a11y: true, .. }));
        let c = Cli::try_parse_from(["glide", "mcp"]).unwrap();
        assert!(matches!(c.command, Command::Mcp { no_a11y: false, .. }));
        let c = Cli::try_parse_from(["glide", "mcp", "--no-a11y"]).unwrap();
        assert!(matches!(c.command, Command::Mcp { no_a11y: true, .. }));
    }

    #[test]
    fn dry_run_defaults_to_one_step() {
        assert_eq!(effective_max_steps(true, None, 30), 1);
        assert_eq!(effective_max_steps(true, Some(5), 30), 5);
        assert_eq!(effective_max_steps(false, None, 30), 30);
        assert_eq!(effective_max_steps(false, Some(7), 30), 7);
    }

    #[test]
    fn step_line_strips_escapes_and_bidi() {
        let r = StepRecord {
            step: 1,
            thought: "\x1b[2Jclick \u{202E}OK".into(),
            action: Action::Type {
                text: "a\x1b]0;pwn\x07b".into(),
            },
            decision: "allowed".into(),
            result: "ok".into(),
            resolved: None,
            targets: vec![],
        };
        let line = step_line(&r);
        assert!(!line.contains('\x1b'), "{line:?}");
        assert!(!line.contains('\u{202E}'), "{line:?}");
        assert!(line.contains("click OK"), "{line:?}");
    }

    #[test]
    fn step_line_truncates_long_thought() {
        let r = StepRecord {
            step: 1,
            thought: "x".repeat(1000),
            action: Action::Wait { ms: 1 },
            decision: "allowed".into(),
            result: "ok".into(),
            resolved: None,
            targets: vec![],
        };
        assert!(!step_line(&r).contains(&"x".repeat(301)));
    }
}
