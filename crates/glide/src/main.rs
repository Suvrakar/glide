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
        save,
        name,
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
            save.as_deref().map(|p| (p, name.as_deref())),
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

    if let Command::Record { path, name } = &cli.command {
        if let Err(e) = run_record(path, name.as_deref()) {
            eprintln!(
                "glide: error: {}",
                glide_safety::sanitize(&format!("{e:#}"), 2000)
            );
            std::process::exit(1);
        }
        return Ok(());
    }

    if let Command::Mcp {
        max_actions,
        max_side,
    } = &cli.command
    {
        if let Err(e) = run_mcp(cli.dry_run, *max_actions, *max_side).await {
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
async fn run_mcp(dry_run: bool, max_actions: u32, max_side: Option<u32>) -> Result<()> {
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
        })
    };
    let worker = WorkerHandle::spawn(WorkerConfig { max_actions }, make)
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
    save: Option<(&std::path::Path, Option<&str>)>,
) -> Result<i32> {
    use glide_capture::Capturer;
    use glide_engine::{Agent, AgentOptions, Outcome, StepRecord};
    use glide_input::{InputDriver, RecordingDriver};
    use glide_safety::{AuditLog, Policy, TerminalConfirmer};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let skill_name = save.map(|(path, name)| skill_name(path, name));
    if let Some(n) = &skill_name {
        if n.trim().is_empty() || n.chars().count() > glide_skills::MAX_NAME_CHARS {
            bail!(
                "skill name must be 1-{} characters (use --name)",
                glide_skills::MAX_NAME_CHARS
            );
        }
    }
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
    let mut dry_input = RecordingDriver::new();
    let input: &mut dyn InputDriver = match real_input.as_mut() {
        Some(i) => i.as_mut(),
        None => &mut dry_input,
    };
    let mut confirmer = TerminalConfirmer;
    let mut records: Vec<StepRecord> = Vec::new();
    let keep = save.is_some();
    let mut on_step = |r: &StepRecord| {
        eprintln!("{}", step_line(r));
        if keep {
            records.push(r.clone());
        }
    };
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
            keep_shots: keep,
            ..AgentOptions::default()
        },
        on_step: &mut on_step,
    };
    let outcome = agent.run(task).await?;
    let code = match &outcome {
        Outcome::Done(summary) => {
            println!("{}", glide_safety::sanitize(summary, 2000));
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
    };
    if let (Some((path, _)), Some(name)) = (save, skill_name) {
        if matches!(outcome, Outcome::Done(_)) {
            let skill = glide_skills::skill_from_trace(&name, task, &records)?;
            glide_skills::save(&skill, path)?;
            eprintln!(
                "glide: saved skill `{}` ({} steps) to {}",
                glide_safety::sanitize(&skill.name, 200),
                skill.steps.len(),
                path.display()
            );
            if dry_run {
                eprintln!(
                    "glide: note: this was a dry run, so the saved steps were planned, not performed"
                );
            }
        } else {
            eprintln!("glide: not saving skill (task did not finish)");
        }
    }
    Ok(code)
}

/// `glide record`: listen to the user's own mouse and keyboard until
/// Ctrl+Alt+End, then save the demonstration as a skill. Sends no input, so
/// `--dry-run` changes nothing here.
fn run_record(path: &std::path::Path, name: Option<&str>) -> Result<()> {
    let kind = backend::detect();
    // Decided before any listener or capture starts.
    if let Some(msg) = backend::record_refusal(kind) {
        eprintln!("glide: {msg}");
        std::process::exit(2);
    }
    let name = skill_name(path, name);
    if name.trim().is_empty() || name.chars().count() > glide_skills::MAX_NAME_CHARS {
        bail!(
            "skill name must be 1-{} characters (use --name)",
            glide_skills::MAX_NAME_CHARS
        );
    }
    let capturer = backend::open_capturer(kind)?;
    eprintln!("glide: WARNING: everything you type is saved in the skill file; don't type secrets");
    eprintln!("glide: recording — do the task now, then press Ctrl+Alt+End to finish");
    let events = glide_skills::record::listen::record(capturer.as_ref(), |ev| {
        eprintln!("  {}", record_line(ev));
    })?;
    let skill = glide_skills::skill_from_events(&name, "recorded with glide record", &events)?;
    glide_skills::save(&skill, path)?;
    eprintln!(
        "glide: saved skill `{}` ({} steps) to {}",
        glide_safety::sanitize(&skill.name, 200),
        skill.steps.len(),
        path.display()
    );
    Ok(())
}

/// Progress line for one recorded event. Typed characters are not echoed.
fn record_line(ev: &glide_skills::RawEvent) -> String {
    use glide_skills::RawEvent;
    match ev {
        RawEvent::Click { x, y, button } => format!("click {button:?} at ({x}, {y})"),
        RawEvent::KeyDown(k) => format!("key {}", k.name()),
        RawEvent::KeyUp(k) => format!("key up {}", k.name()),
        RawEvent::Text(_) => "typed a character".into(),
        RawEvent::Scroll { dx, dy, x, y } => format!("scroll ({dx}, {dy}) at ({x}, {y})"),
    }
}

/// The skill's name: `--name`, else the save path's file name without extension.
fn skill_name(path: &std::path::Path, name: Option<&str>) -> String {
    match name {
        Some(n) => n.to_string(),
        None => path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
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
    fn skill_name_defaults_to_file_stem() {
        let p = std::path::Path::new("/tmp/open-calc.yaml");
        assert_eq!(skill_name(p, None), "open-calc");
        assert_eq!(skill_name(p, Some("x")), "x");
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
            shot: None,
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
            shot: None,
        };
        assert!(!step_line(&r).contains(&"x".repeat(301)));
    }
}
