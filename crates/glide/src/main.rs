mod cli;
mod config;

use anyhow::{bail, Context, Result};
use clap::Parser;
use cli::{Cli, Command};
use glide_capture::{Capturer, XcapCapturer};
use glide_input::{EnigoDriver, InputDriver};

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
    } = &cli.command
    {
        let code = run_do(
            cli.dry_run,
            task,
            *provider,
            model.clone(),
            base_url.clone(),
            *max_steps,
            config.as_deref(),
        )
        .await?;
        std::process::exit(code);
    }

    if let Command::Shot { output, max_side } = &cli.command {
        if cli.dry_run {
            println!(
                "{}",
                serde_json::json!({ "type": "shot", "output": output, "max_side": max_side })
            );
            return Ok(());
        }
        let screen = XcapCapturer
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
    EnigoDriver::new()?.perform(&action)?;
    Ok(())
}

async fn run_do(
    dry_run: bool,
    task: &str,
    provider: Option<config::Provider>,
    model: Option<String>,
    base_url: Option<String>,
    max_steps: Option<u32>,
    config_path: Option<&std::path::Path>,
) -> Result<i32> {
    use glide_engine::{Agent, AgentOptions, Outcome, StepRecord};
    use glide_input::RecordingDriver;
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
    let suffix = if dry_run {
        " (dry run: no input sent)"
    } else {
        ""
    };
    eprintln!(
        "glide: {:?} / {}{}",
        resolved.provider, resolved.model, suffix
    );

    let mut real_input;
    let mut dry_input = RecordingDriver::new();
    let input: &mut dyn InputDriver = if dry_run {
        &mut dry_input
    } else {
        real_input = EnigoDriver::new()?;
        &mut real_input
    };
    let mut confirmer = TerminalConfirmer;
    let mut on_step = |r: &StepRecord| {
        let json = serde_json::to_string(&r.action).unwrap_or_default();
        eprintln!(
            "[{}] {}\n    -> {}  ({}: {})",
            r.step, r.thought, json, r.decision, r.result
        );
    };
    let mut agent = Agent {
        capturer: &XcapCapturer,
        input,
        model: provider.as_ref(),
        policy: &policy,
        confirmer: &mut confirmer,
        audit: audit.as_mut(),
        cancel,
        options: AgentOptions {
            max_steps: max_steps.unwrap_or(cfg.safety.max_steps),
            ..AgentOptions::default()
        },
        on_step: &mut on_step,
    };
    Ok(match agent.run(task).await? {
        Outcome::Done(summary) => {
            println!("{summary}");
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
