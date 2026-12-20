mod backend;
mod cli;
mod config;
#[cfg(feature = "gui")]
mod gui_host;
mod setup;
mod voice_cmd;

use anyhow::{bail, Context, Result};
use clap::Parser;
use cli::{Cli, Command};

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    if let Command::Gui = &cli.command {
        if let Err(e) = run_gui(cli.dry_run) {
            eprintln!(
                "glide: error: {}",
                glide_safety::sanitize(&format!("{e:#}"), 2000)
            );
            std::process::exit(1);
        }
        return Ok(());
    }

    if let Command::Setup { config } = &cli.command {
        match run_setup_cmd(cli.dry_run, config.as_deref()) {
            Ok(setup::SetupOutcome::Saved) => return Ok(()),
            Ok(setup::SetupOutcome::NotSaved) => std::process::exit(1),
            Err(e) => {
                eprintln!(
                    "glide: error: {}",
                    glide_safety::sanitize(&format!("{e:#}"), 2000)
                );
                std::process::exit(1);
            }
        }
    }

    if let Command::Do {
        task,
        opts,
        save,
        name,
        force,
    } = &cli.command
    {
        let code = match run_do(
            cli.dry_run,
            task,
            opts,
            save.as_deref().map(|p| (p, name.as_deref())),
            *force,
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

    if let Command::Voice { cmd } = &cli.command {
        if let Err(e) = run_voice(cmd).await {
            eprintln!(
                "glide: error: {}",
                glide_safety::sanitize(&format!("{e:#}"), 2000)
            );
            std::process::exit(1);
        }
        return Ok(());
    }

    if let Command::Listen {
        opts,
        voice_model,
        language,
        max_seconds,
        auto_stop,
        device,
    } = &cli.command
    {
        let args = ListenArgs {
            voice_model: voice_model.as_deref(),
            language: language.as_deref(),
            max_seconds: *max_seconds,
            auto_stop: *auto_stop,
            device: device.as_deref(),
        };
        let code = match run_listen(cli.dry_run, opts, args).await {
            Ok(code) => code,
            Err(e) => {
                eprintln!(
                    "glide: error: {}",
                    glide_safety::sanitize(&format!("{e:#}"), 2000)
                );
                1
            }
        };
        std::process::exit(code);
    }

    if let Command::Run {
        path,
        params,
        no_heal,
        allow_fallback,
        update,
        provider,
        model,
        base_url,
        config,
        no_a11y,
        offline,
    } = &cli.command
    {
        let opts = SkillOpts {
            dry_run: cli.dry_run,
            params,
            no_heal: *no_heal,
            allow_fallback: *allow_fallback,
            update: *update,
            provider: *provider,
            model: model.clone(),
            base_url: base_url.clone(),
            config: config.as_deref(),
            no_a11y: *no_a11y,
            offline: *offline,
        };
        let code = match run_skill(path, opts).await {
            Ok(code) => code,
            Err(e) => {
                eprintln!(
                    "glide: error: {}",
                    glide_safety::sanitize(&format!("{e:#}"), 2000)
                );
                1
            }
        };
        std::process::exit(code);
    }

    if let Command::Record { path, name, force } = &cli.command {
        if let Err(e) = run_record(cli.dry_run, path, name.as_deref(), *force) {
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

/// `glide gui`: the desktop app. Runs until its window is closed.
#[cfg(feature = "gui")]
fn run_gui(dry_run: bool) -> Result<()> {
    if dry_run {
        bail!("glide gui has its own Dry run switch; run it without --dry-run");
    }
    glide_gui::run(std::sync::Arc::new(gui_host::CliHost)).map_err(anyhow::Error::msg)
}

#[cfg(not(feature = "gui"))]
fn run_gui(_dry_run: bool) -> Result<()> {
    bail!("this glide was built without the desktop app; reinstall with the default features (`cargo install glide-agent`)")
}

/// `glide setup`: interactive only (the key is typed, hidden, at a terminal).
fn run_setup_cmd(dry_run: bool, path: Option<&std::path::Path>) -> Result<setup::SetupOutcome> {
    use std::io::IsTerminal;
    if dry_run {
        bail!("glide setup has no --dry-run (it only writes the config file after asking you)");
    }
    if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
        bail!("glide setup needs an interactive terminal (or edit the config file by hand)");
    }
    let path = match path {
        Some(p) => p.to_path_buf(),
        None => config::default_config_path()
            .context("no config directory (no home directory?); pass --config <path>")?,
    };
    let env_key = std::env::var_os("GLIDE_API_KEY").is_some_and(|v| !v.is_empty());
    setup::run_setup(
        &path,
        &mut setup::TerminalPrompter,
        &setup::RealTester,
        env_key,
    )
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
    if let Some(note) = mcp_offline_note(&cfg.model) {
        eprintln!("{note}");
    }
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
    let mut server = GlideServer::new(worker).with_skill_roots(skill_roots(
        config::dirs().map(|d| d.config_dir().join("skills")),
        std::env::current_dir().ok(),
    ));
    if let Some(n) = max_side {
        server = server.with_default_max_side(n);
    }
    serve_stdio(server).await
}

async fn run_do(
    dry_run: bool,
    task: &str,
    opts: &cli::RunOpts,
    save: Option<(&std::path::Path, Option<&str>)>,
    force: bool,
) -> Result<i32> {
    let skill_name = save.map(|(path, name)| skill_name(path, name));
    if let Some(n) = &skill_name {
        if n.trim().is_empty() || n.chars().count() > glide_skills::MAX_NAME_CHARS {
            bail!(
                "skill name must be 1-{} characters (use --name)",
                glide_skills::MAX_NAME_CHARS
            );
        }
    }
    if let Some((path, _)) = save {
        check_save_path(path, force).map_err(anyhow::Error::msg)?;
    }
    let (cfg, prepared) = prepare_run(opts)?;
    execute_task(
        TaskRun {
            dry_run,
            task,
            max_steps: opts.max_steps,
            no_a11y: opts.no_a11y,
            save: save.zip(skill_name).map(|((p, _), n)| (p, n)),
            pre_audit: None,
            confirmer: None,
        },
        &cfg,
        prepared,
    )
    .await
}

/// Applies CLI model overrides to the loaded config.
fn apply_model_overrides(
    cfg: &mut config::Config,
    provider: Option<config::Provider>,
    model: Option<String>,
    base_url: Option<String>,
) {
    if let Some(p) = provider {
        cfg.model.provider = p;
    }
    if model.is_some() {
        cfg.model.model = model;
    }
    if base_url.is_some() {
        cfg.model.base_url = base_url;
    }
}

/// Loads config, applies CLI overrides and prepares the model (enforcing
/// offline mode). Opens no backend, portal or microphone.
fn prepare_run(opts: &cli::RunOpts) -> Result<(config::Config, config::PreparedModel)> {
    let mut cfg = config::load(opts.config.as_deref())?;
    apply_model_overrides(
        &mut cfg,
        opts.provider,
        opts.model.clone(),
        opts.base_url.clone(),
    );
    let prepared = prepare_and_report(&cfg.model, opts.offline)?;
    Ok((cfg, prepared))
}

/// `config::prepare_model` plus the user-facing notes about the key and offline mode.
fn prepare_and_report(m: &config::ModelConfig, offline: bool) -> Result<config::PreparedModel> {
    let prepared = config::prepare_model(m, offline)?;
    if config::key_withheld(m, &prepared.resolved) {
        eprintln!("glide: not sending API key to non-local plain-http endpoint");
    }
    if prepared.offline {
        eprintln!("{}", offline_note(&prepared.resolved.base_url));
    }
    Ok(prepared)
}

fn offline_note(base_url: &str) -> String {
    format!(
        "glide: offline mode: Ollama at {} (no proxies, no redirects; nothing leaves this machine)",
        glide_safety::sanitize(base_url, 200)
    )
}

/// `glide mcp` can't enforce offline mode: the client decides where
/// screenshots go.
fn mcp_offline_note(m: &config::ModelConfig) -> Option<&'static str> {
    (m.preset == Some(config::Preset::Offline)).then_some(
        "glide: note: preset = \"offline\" can't be enforced over MCP: the MCP client receives the screenshots and may send them to a cloud model",
    )
}

/// `glide voice …`.
async fn run_voice(cmd: &cli::VoiceCmd) -> Result<()> {
    use cli::VoiceCmd;
    match cmd {
        VoiceCmd::List => voice_cmd::list(),
        VoiceCmd::DownloadModel {
            name,
            force,
            allow_online,
        } => voice_cmd::download_model(name, *force, *allow_online).await,
        #[cfg(feature = "voice")]
        VoiceCmd::Transcribe {
            wav,
            voice_model,
            language,
        } => {
            let cfg = config::load(None)?;
            voice_cmd::transcribe_file(wav, voice_model.as_deref(), language.as_deref(), &cfg.voice)
        }
        #[cfg(feature = "voice")]
        VoiceCmd::Devices => voice_cmd::devices(),
        #[cfg(not(feature = "voice"))]
        VoiceCmd::Transcribe { .. } | VoiceCmd::Devices => bail!(voice_cmd::NO_VOICE),
    }
}

/// `glide listen` voice flags.
#[cfg_attr(not(feature = "voice"), allow(dead_code))]
struct ListenArgs<'a> {
    voice_model: Option<&'a str>,
    language: Option<&'a str>,
    max_seconds: Option<u32>,
    auto_stop: bool,
    device: Option<&'a str>,
}

#[cfg(not(feature = "voice"))]
async fn run_listen(_dry_run: bool, _opts: &cli::RunOpts, _args: ListenArgs<'_>) -> Result<i32> {
    bail!(voice_cmd::NO_VOICE)
}

#[cfg(feature = "voice")]
async fn run_listen(dry_run: bool, opts: &cli::RunOpts, args: ListenArgs<'_>) -> Result<i32> {
    use std::io::IsTerminal;
    let mut load_stt =
        |vs: &voice_cmd::VoiceSettings| -> Result<Box<dyn glide_voice::Transcriber>> {
            Ok(Box::new(glide_voice::WhisperTranscriber::load(
                &voice_cmd::models_dir()?,
                vs.spec,
            )?))
        };
    let mut make_source = |vs: &voice_cmd::VoiceSettings| -> Box<dyn glide_voice::AudioSource> {
        Box::new(glide_voice::CpalSource::new(
            vs.device.clone(),
            vs.max_seconds,
        ))
    };
    listen_flow(
        dry_run,
        opts,
        args,
        ListenDeps {
            interactive: std::io::stdin().is_terminal() && std::io::stderr().is_terminal(),
            load_stt: &mut load_stt,
            make_source: &mut make_source,
        },
    )
    .await
}

/// What `glide listen` needs from the outside world, injected so the order of
/// checks can be tested without a microphone or a model.
#[cfg_attr(not(feature = "voice"), allow(dead_code))]
struct ListenDeps<'a> {
    /// stdin and stderr are terminals.
    interactive: bool,
    /// Verifies and loads the speech model.
    load_stt:
        &'a mut dyn FnMut(&voice_cmd::VoiceSettings) -> Result<Box<dyn glide_voice::Transcriber>>,
    /// Builds the audio source; the microphone opens when it is started.
    make_source: &'a mut dyn FnMut(&voice_cmd::VoiceSettings) -> Box<dyn glide_voice::AudioSource>,
}

/// Steps 1-3 of `glide listen`: terminal check, model preparation (offline
/// enforcement) and voice settings. Touches no audio and no speech model.
#[cfg_attr(not(feature = "voice"), allow(dead_code))]
fn listen_preflight(
    opts: &cli::RunOpts,
    args: &ListenArgs<'_>,
    interactive: bool,
) -> Result<(
    config::Config,
    config::PreparedModel,
    voice_cmd::VoiceSettings,
)> {
    // 1. Interactive terminal only (there is no --yes).
    if !interactive {
        bail!("glide listen needs an interactive terminal");
    }
    // 2. Config, offline enforcement and provider: fails fast, before the mic.
    let (cfg, prepared) = prepare_run(opts)?;
    // 3. Voice settings: CLI over [voice].
    let vs = voice_cmd::voice_settings(
        args.voice_model,
        args.language,
        args.max_seconds,
        args.auto_stop,
        args.device,
        &cfg.voice,
    )?;
    Ok((cfg, prepared, vs))
}

/// `glide listen`: push-to-talk, local transcription, explicit confirmation,
/// then the unchanged `glide do` path. Order matters: preflight (terminal,
/// offline enforcement, settings), then the verified speech model, and only
/// then the audio source.
#[cfg_attr(not(feature = "voice"), allow(dead_code))]
async fn listen_flow(
    dry_run: bool,
    opts: &cli::RunOpts,
    args: ListenArgs<'_>,
    deps: ListenDeps<'_>,
) -> Result<i32> {
    use glide_voice::{Review, StopReason, VoiceError};
    use std::sync::mpsc::TryRecvError;

    let (cfg, prepared, vs) = listen_preflight(opts, &args, deps.interactive)?;
    // 4. Verify (SHA-256) and load the model. Never downloads.
    let mut stt = (deps.load_stt)(&vs)?;

    // 5. The one stdin reader, for push-to-talk, review and confirmations.
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut line = String::new();
        loop {
            line.clear();
            match stdin.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if tx
                        .send(line.trim_end_matches(['\r', '\n']).to_string())
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
    });

    // 6. Push to talk.
    eprintln!("Press Enter to start talking (Ctrl+C to quit).");
    if rx.recv().is_err() {
        eprintln!("glide: cancelled");
        return Ok(130);
    }
    // 7. Record on this thread (cpal streams may be !Send).
    eprintln!(
        "● recording… press Enter to stop (max {} s)",
        vs.max_seconds
    );
    let rec_opts = glide_voice::RecordOptions {
        max_seconds: vs.max_seconds,
        auto_stop: vs.auto_stop,
        ..Default::default()
    };
    let mut mic = (deps.make_source)(&vs);
    let recorded = glide_voice::record(mic.as_mut(), &rec_opts, &mut || {
        !matches!(rx.try_recv(), Err(TryRecvError::Empty))
    });
    drop(mic);
    let (audio, why) = recorded?;
    let reason = match why {
        StopReason::User => "you pressed Enter",
        StopReason::Silence => "silence",
        StopReason::MaxDuration => "time limit",
        StopReason::SourceEnded => "microphone closed",
    };
    eprintln!("■ stopped ({reason}, {:.1} s)", audio.seconds());

    // 8. Transcribe locally, then drop the audio.
    let topts = glide_voice::TranscribeOptions {
        language: vs.language.clone(),
        threads: None,
    };
    let transcript = glide_voice::transcribe_audio(stt.as_mut(), &audio, &topts);
    drop(audio);
    drop(stt);
    let transcript = match transcript {
        Ok(t) => t,
        Err(VoiceError::Empty) => {
            eprintln!("glide: heard nothing");
            return Ok(1);
        }
        Err(e) => return Err(e.into()),
    };

    // 9-10. Always shown; runs only on an explicit yes. Before each answer
    // is read, type-ahead (queued lines and unread terminal input) is dropped.
    let mut next_answer = || {
        glide_safety::flush_tty_input();
        while rx.try_recv().is_ok() {}
        rx.recv().ok()
    };
    let review =
        glide_voice::review_transcript(&transcript, &mut next_answer, &mut std::io::stderr());
    let (task, edited) = match review {
        Review::Cancelled => {
            eprintln!("glide: cancelled");
            return Ok(130);
        }
        Review::Run { task, edited } => (task, edited),
    };
    // 11. The unchanged agent path, with the confirmed transcript audited first.
    execute_task(
        TaskRun {
            dry_run,
            task: &task,
            max_steps: opts.max_steps,
            no_a11y: opts.no_a11y,
            save: None,
            pre_audit: Some(pre_audit_entry(&task, edited)),
            confirmer: Some(Box::new(ChannelConfirmer::new(rx))),
        },
        &cfg,
        prepared,
    )
    .await
}

/// The audit entry recording a confirmed spoken task.
#[cfg_attr(not(feature = "voice"), allow(dead_code))]
fn pre_audit_entry(task: &str, edited: bool) -> glide_safety::AuditEntry {
    glide_safety::AuditEntry {
        step: 0,
        thought: format!(
            "[voice] task{}: {}",
            if edited { " (edited)" } else { "" },
            glide_safety::strip_invisible(task)
        ),
        action: None,
        risk: "n/a".into(),
        decision: "confirmed".into(),
        result: String::new(),
        resolved: None,
        targets: Vec::new(),
    }
}

/// Asks like `TerminalConfirmer`, but reads answers from the single stdin
/// reader `glide listen` owns (a second reader would steal lines). Lines typed
/// before the question appeared are discarded.
#[cfg_attr(not(feature = "voice"), allow(dead_code))]
struct ChannelConfirmer {
    rx: std::sync::mpsc::Receiver<String>,
}

#[cfg_attr(not(feature = "voice"), allow(dead_code))]
impl ChannelConfirmer {
    fn new(rx: std::sync::mpsc::Receiver<String>) -> Self {
        ChannelConfirmer { rx }
    }
}

impl glide_safety::Confirmer for ChannelConfirmer {
    fn confirm(&mut self, question: &str) -> bool {
        use std::io::Write;
        eprint!("\n⚠️  {question}\n   Allow? [y/N] ");
        let _ = std::io::stderr().flush();
        glide_safety::flush_tty_input();
        while self.rx.try_recv().is_ok() {}
        match self.rx.recv() {
            Ok(line) => matches!(line.trim().to_lowercase().as_str(), "y" | "yes"),
            Err(_) => false,
        }
    }
}

/// One agent run of a task (typed or spoken).
struct TaskRun<'a> {
    dry_run: bool,
    task: &'a str,
    max_steps: Option<u32>,
    no_a11y: bool,
    /// Where to save the run as a skill, and the skill's name.
    save: Option<(&'a std::path::Path, String)>,
    /// Written to the audit log before the agent starts (e.g. the confirmed voice transcript).
    pre_audit: Option<glide_safety::AuditEntry>,
    /// Who answers risky-step questions; `None` = `TerminalConfirmer`.
    confirmer: Option<Box<dyn glide_safety::Confirmer>>,
}

/// The agent part of `glide do`: opens the backend (only now, after the
/// model is prepared), runs the agent, and saves the skill if asked.
async fn execute_task(
    t: TaskRun<'_>,
    cfg: &config::Config,
    prepared: config::PreparedModel,
) -> Result<i32> {
    use glide_capture::Capturer;
    use glide_engine::{Agent, AgentOptions, Outcome, StepRecord};
    use glide_input::{InputDriver, RecordingDriver};
    use glide_safety::{AuditLog, Policy, TerminalConfirmer};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let TaskRun {
        dry_run,
        task,
        max_steps,
        no_a11y,
        save,
        pre_audit,
        confirmer,
    } = t;
    let config::PreparedModel {
        resolved, provider, ..
    } = prepared;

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
    if let (Some(a), Some(entry)) = (audit.as_mut(), &pre_audit) {
        if let Err(e) = a.record(entry) {
            eprintln!("glide: WARNING: audit log write failed ({e})");
        }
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
    let mut confirmer: Box<dyn glide_safety::Confirmer> =
        confirmer.unwrap_or_else(|| Box::new(TerminalConfirmer));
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
        confirmer: confirmer.as_mut(),
        audit: audit.as_mut(),
        cancel,
        options: AgentOptions {
            max_steps: effective_max_steps(dry_run, max_steps, cfg.safety.max_steps),
            keep_shots: keep,
            wayland_session: is_wayland_session(),
            ..AgentOptions::default()
        },
        on_step: &mut on_step,
        a11y: a11y.as_deref(),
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
    if let Some((path, name)) = save {
        if matches!(outcome, Outcome::Done(_)) {
            let saved = glide_skills::skill_from_trace(&name, task, &records)
                .and_then(|skill| glide_skills::save(&skill, path).map(|()| skill));
            match saved {
                Ok(skill) => {
                    eprintln!("{}", saved_message(&skill, path));
                    let omitted = omitted_steps(&records);
                    if omitted > 0 {
                        eprintln!("glide: {omitted} steps omitted (declined/denied/errored)");
                    }
                    if dry_run {
                        eprintln!(
                            "glide: note: this was a dry run, so the saved steps were planned, not performed"
                        );
                    }
                }
                Err(e) => {
                    eprintln!(
                        "glide: task finished but the skill was not saved: {}",
                        glide_safety::sanitize(&e.to_string(), 500)
                    );
                    return Ok(3);
                }
            }
        } else {
            eprintln!("glide: not saving skill (task did not finish)");
        }
    }
    Ok(code)
}

/// Refuse early, before any model call or input, when the skill file could
/// not be written: its directory must exist and be writable, and an existing
/// file is only replaced with `--force`.
fn check_save_path(path: &std::path::Path, force: bool) -> Result<(), String> {
    check_output_path("--save", path, force)
}

/// [`check_save_path`] with the label errors start with (`--save`, `record`).
fn check_output_path(label: &str, path: &std::path::Path, force: bool) -> Result<(), String> {
    use std::path::Path;
    let shown = path.display();
    if path.file_name().is_none() {
        return Err(format!("{label} {shown}: not a file path"));
    }
    if path.is_dir() {
        return Err(format!("{label} {shown}: is a directory"));
    }
    if path.exists() && !force {
        return Err(format!(
            "{label} {shown}: file already exists (use --force to overwrite)"
        ));
    }
    let parent = match path.parent() {
        Some(p) if p != Path::new("") => p,
        _ => Path::new("."),
    };
    if !parent.is_dir() {
        return Err(format!(
            "{label} {shown}: directory {} does not exist",
            parent.display()
        ));
    }
    let probe = parent.join(format!(".glide-write-probe-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            Ok(())
        }
        Err(e) => Err(format!(
            "{label} {shown}: cannot write in {}: {e}",
            parent.display()
        )),
    }
}

/// Steps the run took that did not make it into the skill.
fn omitted_steps(records: &[glide_engine::StepRecord]) -> usize {
    use glide_core::Action;
    records
        .iter()
        .filter(|r| {
            !matches!(r.action, Action::Done { .. })
                && !((r.decision == glide_engine::DECISION_ALLOWED
                    || r.decision == glide_engine::DECISION_CONFIRMED)
                    && r.result == "ok")
        })
        .count()
}

/// The line printed after a skill is saved, naming the steps that hold typed text.
fn saved_message(skill: &glide_skills::Skill, path: &std::path::Path) -> String {
    let typed: Vec<String> = skill
        .steps
        .iter()
        .enumerate()
        .filter(|(_, s)| matches!(s.action, glide_core::Action::Type { .. }))
        .map(|(i, _)| (i + 1).to_string())
        .collect();
    let mut msg = format!(
        "glide: saved skill {} ({}; typed text is saved verbatim — review before sharing)",
        path.display(),
        steps_label(skill.steps.len())
    );
    if typed.is_empty() {
        msg.push_str("\nglide: no type steps");
    } else {
        msg.push_str(&format!(
            "\nglide: {} type step(s): {}",
            typed.len(),
            typed.join(", ")
        ));
    }
    msg
}

/// `glide record`: listen to the user's own mouse and keyboard until
/// Ctrl+Alt+End, then save the demonstration as a skill. Sends no input, so
/// `--dry-run` is refused (see `backend::record_gate`).
fn run_record(
    dry_run: bool,
    path: &std::path::Path,
    name: Option<&str>,
    force: bool,
) -> Result<()> {
    let kind = backend::detect();
    // All checks are made before any listener or capture starts.
    let wayland_display = cfg!(target_os = "linux")
        && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let over = std::env::var("GLIDE_BACKEND").ok();
    match backend::record_gate(dry_run, kind, wayland_display, over.as_deref()) {
        Err(msg) => {
            eprintln!("glide: {msg}");
            std::process::exit(2);
        }
        Ok(Some(warning)) => eprintln!("{warning}"),
        Ok(None) => {}
    }
    let name = skill_name(path, name);
    if name.trim().is_empty() || name.chars().count() > glide_skills::MAX_NAME_CHARS {
        bail!(
            "skill name must be 1-{} characters (use --name)",
            glide_skills::MAX_NAME_CHARS
        );
    }
    check_output_path("record", path, force).map_err(anyhow::Error::msg)?;
    let capturer = backend::open_capturer(kind)?;
    eprintln!("glide: WARNING: everything you type is saved in the skill file; don't type secrets");
    let stop = if cfg!(target_os = "macos") {
        "Ctrl+Option+fn+Right (Ctrl+Alt+End)"
    } else {
        "Ctrl+Alt+End"
    };
    eprintln!("glide: recording — do the task now, then press {stop} to finish");
    let events = glide_skills::record::listen::record(capturer.as_ref(), |ev| {
        eprintln!("  {}", record_line(ev));
    })?;
    let skill = glide_skills::skill_from_events(&name, "recorded with glide record", &events)?;
    glide_skills::save(&skill, path)?;
    eprintln!("{}", saved_message(&skill, path));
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
        RawEvent::Unsupported(why) => format!("refused: {why}"),
    }
}

/// Where the MCP `run_skill` tool may read skills: the glide skills
/// directory, then the working directory (never the filesystem root).
fn skill_roots(
    skills_dir: Option<std::path::PathBuf>,
    cwd: Option<std::path::PathBuf>,
) -> Vec<std::path::PathBuf> {
    let cwd = cwd.filter(|c| c.parent().is_some());
    skills_dir.into_iter().chain(cwd).collect()
}

struct SkillOpts<'a> {
    dry_run: bool,
    params: &'a [(String, String)],
    no_heal: bool,
    allow_fallback: bool,
    update: bool,
    provider: Option<config::Provider>,
    model: Option<String>,
    base_url: Option<String>,
    config: Option<&'a std::path::Path>,
    no_a11y: bool,
    offline: bool,
}

/// A capturer for runs whose steps never need the screen: it opens nothing.
struct NoScreen;

impl glide_capture::Capturer for NoScreen {
    fn capture_primary(&self) -> Result<glide_capture::Screen, glide_capture::CaptureError> {
        Err(glide_capture::CaptureError::Backend(
            "internal: this skill needs no screen".into(),
        ))
    }
}

/// "1 step" / "N steps".
fn steps_label(n: usize) -> String {
    format!("{n} step{}", if n == 1 { "" } else { "s" })
}

/// `--param` pairs as a map; a name given twice is an error.
fn param_map(
    params: &[(String, String)],
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut out = std::collections::BTreeMap::new();
    for (k, v) in params {
        if out.insert(k.clone(), v.clone()).is_some() {
            return Err(format!("--param {k} given more than once"));
        }
    }
    Ok(out)
}

/// One progress line per replayed step; the intent is untrusted.
fn replay_line(n: usize, step: &glide_skills::Step, outcome: &glide_skills::StepOutcome) -> String {
    use glide_skills::StepOutcome;
    let what = match outcome {
        StepOutcome::Executed => "ok".to_string(),
        StepOutcome::Healed { from, to } => format!(
            "ok, healed: target moved from ({}, {}) to ({}, {})",
            from[0], from[1], to[0], to[1]
        ),
        StepOutcome::Skipped(why) => format!("skipped: {}", glide_safety::sanitize(why, 300)),
        StepOutcome::Failed(why) => format!("FAILED: {}", glide_safety::sanitize(why, 300)),
    };
    format!(
        "[{n}] {}\n    -> {what}",
        glide_safety::sanitize(&step.intent, 300)
    )
}

/// Exit code of `glide run`: 0 if every step succeeded, 130 if cancelled, else 1.
fn run_exit_code(report: &glide_skills::ReplayReport, cancelled: bool) -> i32 {
    let skipped = report
        .steps
        .iter()
        .any(|(_, _, o, _)| matches!(o, glide_skills::StepOutcome::Skipped(_)));
    if report.succeeded() && !cancelled {
        0
    } else if cancelled || skipped {
        130
    } else {
        1
    }
}

/// `glide run`: replay a skill file.
async fn run_skill(path: &std::path::Path, o: SkillOpts<'_>) -> Result<i32> {
    use glide_capture::Capturer;
    use glide_input::{InputDriver, RecordingDriver};
    use glide_safety::{AuditLog, Policy, TerminalConfirmer};
    use glide_skills::{ReplayOptions, Replayer, Step, StepOutcome};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    if o.update && o.dry_run {
        bail!("--update can't be used with --dry-run (nothing was really performed)");
    }
    let template = glide_skills::load(path)?;
    let args = param_map(o.params).map_err(anyhow::Error::msg)?;
    let skill = template.bind(&args)?;
    let needs_screen = skill
        .steps
        .iter()
        .any(|s| glide_skills::needs_screen(&s.action));

    let mut cfg = config::load(o.config)?;
    apply_model_overrides(&mut cfg, o.provider, o.model, o.base_url);
    let offline = o.offline || cfg.model.preset == Some(config::Preset::Offline);
    let needs_model = !o.no_heal && needs_screen;
    // The model is only needed to heal a step with a screen target. Offline
    // mode is checked even when it isn't, and a violation is an error.
    let model = if offline {
        let prepared = prepare_and_report(&cfg.model, true)?;
        needs_model.then(|| {
            eprintln!(
                "glide: healing with {:?} / {} if a target is lost",
                prepared.resolved.provider, prepared.resolved.model
            );
            prepared.provider
        })
    } else if !needs_model {
        None
    } else {
        match prepare_and_report(&cfg.model, false) {
            Ok(prepared) => {
                eprintln!(
                    "glide: healing with {:?} / {} if a target is lost",
                    prepared.resolved.provider, prepared.resolved.model
                );
                Some(prepared.provider)
            }
            Err(e) => {
                eprintln!(
                    "glide: note: healing is off (no model: {})",
                    glide_safety::sanitize(&format!("{e:#}"), 300)
                );
                None
            }
        }
    };
    if o.update && model.is_none() && needs_screen {
        eprintln!(
            "glide: note: without a model nothing can be healed, so --update will change nothing"
        );
    }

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
    eprintln!(
        "glide: running skill {} ({}){}",
        glide_safety::sanitize(&skill.name, 100),
        steps_label(skill.steps.len()),
        if o.dry_run {
            " (dry run: no input sent)"
        } else {
            ""
        }
    );

    if o.dry_run {
        eprintln!(
            "glide: dry run: if a model is configured and a step needs healing, screenshots are still sent to the model; risky steps still ask for confirmation"
        );
    }

    // Backends open last, after every check above. A dry run of a skill
    // with no screen targets opens nothing at all.
    let (capturer, mut real_input): (Box<dyn Capturer>, Option<Box<dyn InputDriver>>) = if o.dry_run
    {
        let c: Box<dyn Capturer> = if needs_screen {
            backend::open_capturer(backend::detect())?
        } else {
            Box::new(NoScreen)
        };
        (c, None)
    } else {
        let (c, i) =
            backend::open_backend(backend::detect(), cfg.safety.remember_portal_permission)?;
        (c, Some(i))
    };
    // Only steps with points are checked against the element under them.
    let a11y = if needs_screen {
        open_a11y(o.no_a11y)
    } else {
        None
    };
    let mut dry_input = RecordingDriver::new();
    let input: &mut dyn InputDriver = match real_input.as_mut() {
        Some(i) => i.as_mut(),
        None => &mut dry_input,
    };
    let mut confirmer = TerminalConfirmer;
    let mut on_step = |n: usize, step: &Step, outcome: &StepOutcome| {
        eprintln!("{}", replay_line(n, step, outcome));
    };
    let result = Replayer {
        capturer: capturer.as_ref(),
        input,
        model: model.as_deref(),
        policy: &policy,
        confirmer: &mut confirmer,
        audit: audit.as_mut(),
        cancel: cancel.clone(),
        options: ReplayOptions {
            heal: model.is_some(),
            allow_fallback: o.allow_fallback,
            wayland_session: is_wayland_session(),
            ..ReplayOptions::default()
        },
        on_step: &mut on_step,
        a11y: a11y.as_deref(),
    }
    .run(&skill)
    .await;
    let report = result?;

    if o.dry_run {
        for a in &dry_input.performed {
            println!("{}", serde_json::to_string(a)?);
        }
    }
    let code = run_exit_code(&report, cancel.load(Ordering::SeqCst));
    match code {
        0 => eprintln!(
            "glide: skill finished ({})",
            steps_label(report.steps.len())
        ),
        130 => eprintln!("glide: cancelled"),
        _ => eprintln!("glide: skill failed"),
    }
    if o.update {
        if code != 0 {
            eprintln!(
                "glide: not updating {} (the run did not succeed)",
                path.display()
            );
        } else if report.healed_skill.is_none() {
            eprintln!("glide: nothing to update (no step was healed)");
        } else {
            // Apply onto the unbound template loaded at the start (not a
            // re-read of the file): only healed steps change, and no bound
            // parameter value is ever written back.
            let updated = report.apply_heals(&template)?;
            glide_skills::save(&updated, path)?;
            eprintln!("glide: updated {} with the healed steps", path.display());
        }
    }
    Ok(code)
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

    fn tmp_dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("glide-main-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn check_save_path_accepts_new_file_in_existing_dir() {
        let d = tmp_dir("ok");
        assert!(check_save_path(&d.join("a.yaml"), false).is_ok());
        // The probe is cleaned up.
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn check_save_path_refuses_missing_dir_and_dir_target() {
        let d = tmp_dir("bad");
        let e = check_save_path(&d.join("nope/a.yaml"), false).unwrap_err();
        assert!(e.contains("does not exist"), "{e}");
        let e = check_save_path(&d, false).unwrap_err();
        assert!(e.contains("directory"), "{e}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn check_save_path_refuses_existing_file_without_force() {
        let d = tmp_dir("exists");
        let f = d.join("a.yaml");
        std::fs::write(&f, "x").unwrap();
        let e = check_save_path(&f, false).unwrap_err();
        assert!(e.contains("--force"), "{e}");
        assert!(check_save_path(&f, true).is_ok());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn omitted_counts_dropped_steps() {
        let mk = |a: Action, d: &str, r: &str| StepRecord {
            step: 1,
            thought: String::new(),
            action: a,
            decision: d.into(),
            result: r.into(),
            resolved: None,
            targets: vec![],
            shot: None,
            shot_action: None,
        };
        let recs = vec![
            mk(Action::Wait { ms: 1 }, "allowed", "ok"),
            mk(Action::Wait { ms: 1 }, "declined by user", "not executed"),
            mk(Action::Wait { ms: 1 }, "allowed", "error: x"),
            mk(
                Action::Done {
                    summary: "s".into(),
                },
                "done",
                "ok",
            ),
        ];
        assert_eq!(omitted_steps(&recs), 2);
    }

    fn report(outcomes: Vec<glide_skills::StepOutcome>) -> glide_skills::ReplayReport {
        glide_skills::ReplayReport {
            steps: outcomes
                .into_iter()
                .enumerate()
                .map(|(i, o)| (i + 1, String::new(), o, String::new()))
                .collect(),
            healed_skill: None,
        }
    }

    #[test]
    fn skill_roots_skip_the_filesystem_root() {
        use std::path::PathBuf;
        let s = PathBuf::from("/home/u/.config/glide/skills");
        let c = PathBuf::from("/home/u/proj");
        assert_eq!(
            skill_roots(Some(s.clone()), Some(c.clone())),
            vec![s.clone(), c]
        );
        assert_eq!(
            skill_roots(Some(s.clone()), Some(PathBuf::from("/"))),
            vec![s]
        );
        assert!(skill_roots(None, None).is_empty());
    }

    #[test]
    fn run_exit_codes() {
        use glide_skills::StepOutcome::*;
        assert_eq!(run_exit_code(&report(vec![Executed, Executed]), false), 0);
        assert_eq!(
            run_exit_code(
                &report(vec![Healed {
                    from: [0, 0],
                    to: [1, 1]
                }]),
                false
            ),
            0
        );
        assert_eq!(
            run_exit_code(&report(vec![Executed, Failed("x".into())]), false),
            1
        );
        assert_eq!(run_exit_code(&report(vec![]), false), 1);
        assert_eq!(
            run_exit_code(&report(vec![Executed, Skipped("c".into())]), false),
            130
        );
        assert_eq!(run_exit_code(&report(vec![Executed]), true), 130);
    }

    #[test]
    fn param_map_refuses_duplicates() {
        let p = vec![("a".to_string(), "1".to_string()), ("b".into(), "2".into())];
        assert_eq!(param_map(&p).unwrap().len(), 2);
        let p = vec![("a".to_string(), "1".to_string()), ("a".into(), "2".into())];
        assert!(param_map(&p).unwrap_err().contains("more than once"));
    }

    #[test]
    fn replay_line_sanitizes_intent() {
        let step = glide_skills::Step {
            intent: "\x1b[2Jopen \u{202E}menu".into(),
            action: Action::Wait { ms: 1 },
            target: None,
        };
        let line = replay_line(
            3,
            &step,
            &glide_skills::StepOutcome::Failed("\x1b]0;x".into()),
        );
        assert!(!line.contains('\x1b'), "{line:?}");
        assert!(!line.contains('\u{202E}'), "{line:?}");
        assert!(line.starts_with("[3] "), "{line:?}");
        assert!(line.contains("FAILED"), "{line:?}");
    }

    #[test]
    fn skill_name_defaults_to_file_stem() {
        let p = std::path::Path::new("/tmp/open-calc.yaml");
        assert_eq!(skill_name(p, None), "open-calc");
        assert_eq!(skill_name(p, Some("x")), "x");
    }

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
        assert!(matches!(&c.command, Command::Do { opts, .. } if opts.no_a11y));
        let c = Cli::try_parse_from(["glide", "mcp"]).unwrap();
        assert!(matches!(c.command, Command::Mcp { no_a11y: false, .. }));
        let c = Cli::try_parse_from(["glide", "mcp", "--no-a11y"]).unwrap();
        assert!(matches!(c.command, Command::Mcp { no_a11y: true, .. }));
    }

    fn no_listen_args() -> ListenArgs<'static> {
        ListenArgs {
            voice_model: None,
            language: None,
            max_seconds: None,
            auto_stop: false,
            device: None,
        }
    }

    /// Runs `listen_flow` with counting fakes; the rejection must happen
    /// before the speech model is loaded or any audio source is built.
    async fn listen_rejected(opts: &cli::RunOpts, interactive: bool) -> String {
        use std::cell::Cell;
        let loads = Cell::new(0);
        let sources = Cell::new(0);
        let mut load_stt =
            |_: &voice_cmd::VoiceSettings| -> Result<Box<dyn glide_voice::Transcriber>> {
                loads.set(loads.get() + 1);
                bail!("model must not be loaded")
            };
        let mut make_source = |_: &voice_cmd::VoiceSettings| -> Box<dyn glide_voice::AudioSource> {
            sources.set(sources.get() + 1);
            unreachable!("audio source must not be built")
        };
        let r = listen_flow(
            true,
            opts,
            no_listen_args(),
            ListenDeps {
                interactive,
                load_stt: &mut load_stt,
                make_source: &mut make_source,
            },
        )
        .await;
        assert_eq!((loads.get(), sources.get()), (0, 0));
        format!("{:#}", r.expect_err("listen must be rejected"))
    }

    #[tokio::test]
    async fn listen_rejects_offline_violation_before_any_audio() {
        let d = tmp_dir("listen-offline");
        let cfg = d.join("c.toml");
        std::fs::write(&cfg, "").unwrap();
        let opts = cli::RunOpts {
            provider: Some(config::Provider::Openai),
            model: Some("x".into()),
            config: Some(cfg.clone()),
            offline: true,
            ..Default::default()
        };
        let e = listen_rejected(&opts, true).await;
        assert!(e.contains("offline mode"), "{e}");
        std::fs::write(
            &cfg,
            "[model]\npreset = \"offline\"\nbase_url = \"http://10.0.0.2:11434/v1\"\n",
        )
        .unwrap();
        let opts = cli::RunOpts {
            config: Some(cfg),
            ..Default::default()
        };
        let e = listen_rejected(&opts, true).await;
        assert!(e.contains("not local"), "{e}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[tokio::test]
    async fn listen_requires_terminal_before_anything() {
        let e = listen_rejected(&cli::RunOpts::default(), false).await;
        assert!(e.contains("interactive terminal"), "{e}");
    }

    #[test]
    fn listen_preflight_rejects_bad_voice_settings() {
        let d = tmp_dir("listen-voice");
        let cfg = d.join("c.toml");
        std::fs::write(&cfg, "[voice]\nmodel = \"base.en\"\nlanguage = \"de\"\n").unwrap();
        let opts = cli::RunOpts {
            config: Some(cfg),
            ..Default::default()
        };
        let e = match listen_preflight(&opts, &no_listen_args(), true) {
            Ok(_) => panic!("base.en + de must be rejected"),
            Err(e) => e,
        };
        assert!(e.to_string().contains("English-only"), "{e}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn mcp_warns_under_offline_preset() {
        let mut m = config::ModelConfig::default();
        assert!(mcp_offline_note(&m).is_none());
        m.preset = Some(config::Preset::Offline);
        let n = mcp_offline_note(&m).unwrap();
        assert!(n.contains("MCP client"), "{n}");
    }

    #[test]
    fn pre_audit_entry_text() {
        let e = pre_audit_entry("open the calculator", false);
        assert_eq!(e.thought, "[voice] task: open the calculator");
        assert_eq!((e.step, e.decision.as_str()), (0, "confirmed"));
        assert!(e.action.is_none());
        let e = pre_audit_entry("open \u{202E}firefox\x1b", true);
        assert_eq!(e.thought, "[voice] task (edited): open firefox");
    }

    #[test]
    fn channel_confirmer_drains_type_ahead() {
        use glide_safety::Confirmer;
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send("y".to_string()).unwrap();
        let mut c = ChannelConfirmer::new(rx);
        // A line typed before the question is discarded; then EOF means no.
        drop(tx);
        assert!(!c.confirm("delete everything?"));

        let (tx, rx) = std::sync::mpsc::channel();
        let mut c = ChannelConfirmer::new(rx);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            tx.send(" YES ".to_string()).unwrap();
        });
        assert!(c.confirm("q"));
    }

    #[test]
    fn listen_and_voice_parse() {
        use clap::Parser;
        let c = Cli::try_parse_from([
            "glide",
            "listen",
            "--offline",
            "--voice-model",
            "tiny",
            "--max-seconds",
            "9",
            "--auto-stop",
        ])
        .unwrap();
        assert!(matches!(
            &c.command,
            Command::Listen { opts, voice_model: Some(m), max_seconds: Some(9), auto_stop: true, .. }
                if opts.offline && m == "tiny"
        ));
        let c =
            Cli::try_parse_from(["glide", "voice", "download-model", "base", "--force"]).unwrap();
        assert!(matches!(
            &c.command,
            Command::Voice { cmd: cli::VoiceCmd::DownloadModel { name, force: true, .. } } if name == "base"
        ));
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
            shot: None,
            shot_action: None,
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
            shot: None,
            shot_action: None,
        };
        assert!(!step_line(&r).contains(&"x".repeat(301)));
    }
}
