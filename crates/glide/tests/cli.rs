use assert_cmd::Command;
use predicates::prelude::*;

fn glide() -> Command {
    Command::cargo_bin("glide").unwrap()
}

#[test]
fn dry_run_click_prints_action_json() {
    glide()
        .args(["--dry-run", "click", "10", "20", "--double"])
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""type":"click""#))
        .stdout(predicate::str::contains(r#""x":10"#))
        .stdout(predicate::str::contains(r#""count":2"#));
}

#[test]
fn dry_run_right_click() {
    glide()
        .args(["--dry-run", "click", "1", "2", "--right"])
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""button":"right""#));
}

#[test]
fn dry_run_key_parses_combo() {
    glide()
        .args(["--dry-run", "key", "ctrl+s"])
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""combo":["ctrl","s"]"#));
}

#[test]
fn bad_key_combo_fails_with_message() {
    glide()
        .args(["--dry-run", "key", "ctrl+hyper"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("unknown key"));
}

#[test]
fn dry_run_type_and_scroll() {
    glide()
        .args(["--dry-run", "type", "hello"])
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""text":"hello""#));
    glide()
        .args(["--dry-run", "scroll", "--", "-3"])
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""dy":-3"#));
}

#[test]
fn dry_run_shot_does_not_capture() {
    let dir = std::env::temp_dir().join(format!("glide-shot-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    glide()
        .current_dir(&dir)
        .args(["--dry-run", "shot", "-o", "x.png"])
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""type":"shot""#))
        .stdout(predicate::str::contains(r#""output":"x.png""#));
    let created = dir.join("x.png").exists();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!created, "dry-run must not write x.png");
}

#[test]
fn do_help_lists_provider_options() {
    glide()
        .args(["do", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--provider"))
        .stdout(predicate::str::contains("ollama"))
        .stdout(predicate::str::contains("anthropic"));
}

#[test]
fn do_with_missing_required_model_fails_cleanly() {
    let cfg = std::env::temp_dir().join(format!("glide-empty-cfg-{}.toml", std::process::id()));
    std::fs::write(&cfg, "").unwrap();
    glide()
        .args(["--dry-run", "do", "x", "--provider", "openai", "--config"])
        .arg(&cfg)
        .env_remove("GLIDE_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .assert()
        .failure()
        .stderr(predicate::str::contains("--model"));
    let _ = std::fs::remove_file(&cfg);
}

#[test]
fn missing_key_points_to_glide_setup() {
    // No key anywhere: the error must tell a new user how to add one, and fail
    // before any screen capture or network call.
    let cfg = std::env::temp_dir().join(format!("glide-nokey-cfg-{}.toml", std::process::id()));
    std::fs::write(&cfg, "").unwrap();
    glide()
        .args([
            "--dry-run",
            "do",
            "x",
            "--provider",
            "gemini",
            "--model",
            "m",
            "--config",
        ])
        .arg(&cfg)
        .env_remove("GLIDE_API_KEY")
        .env_remove("GEMINI_API_KEY")
        .assert()
        .failure()
        .stderr(predicate::str::contains("glide setup"))
        .stderr(predicate::str::contains("aistudio.google.com"));
    let _ = std::fs::remove_file(&cfg);
}

#[test]
fn mcp_help_lists_max_actions() {
    glide()
        .args(["mcp", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--max-actions"))
        .stdout(predicate::str::contains("--no-a11y"));
}

#[test]
fn do_help_lists_no_a11y() {
    glide()
        .args(["do", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--no-a11y"));
}

/// `glide mcp` must write nothing but JSON-RPC frames to stdout, and must
/// exit once the client closes stdin. Runs headless: DISPLAY/WAYLAND_DISPLAY
/// are removed so the desktop worker fails to open (tools/list never needs it).
#[test]
fn mcp_stdout_is_protocol_only_and_lists_tools() {
    let tmp = std::env::temp_dir().join(format!("glide-mcp-cli-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let input = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
    ]
    .join("\n")
        + "\n";
    let out = glide()
        .args(["--dry-run", "mcp", "--no-a11y"])
        .env("GLIDE_BACKEND", "x11")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("XDG_CONFIG_HOME", tmp.join("config"))
        .env("XDG_DATA_HOME", tmp.join("data"))
        .env("HOME", &tmp)
        .env("APPDATA", tmp.join("appdata"))
        .env("LOCALAPPDATA", tmp.join("localappdata"))
        .write_stdin(input)
        .timeout(std::time::Duration::from_secs(20))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&tmp);
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "status {:?}\n{stderr}", out.status);
    let mut tools = None;
    for line in stdout.lines().filter(|l| !l.trim().is_empty()) {
        let v: serde_json::Value = serde_json::from_str(line)
            .unwrap_or_else(|e| panic!("non-JSON stdout line {line:?}: {e}\n{stderr}"));
        if v["id"] == 2 {
            tools = v["result"]["tools"].as_array().map(|a| a.len());
        }
    }
    assert_eq!(tools, Some(9), "stdout:\n{stdout}\nstderr:\n{stderr}");
}

#[test]
fn do_help_lists_save() {
    glide()
        .args(["do", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--save"))
        .stdout(predicate::str::contains("--name"));
}

#[test]
fn do_help_documents_force_and_exit_code() {
    glide()
        .args(["do", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--force"))
        .stdout(predicate::str::contains("verbatim"))
        .stdout(predicate::str::contains("3"));
}

#[test]
fn run_help_lists_param() {
    glide()
        .args(["run", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--param"))
        .stdout(predicate::str::contains("--no-heal"))
        .stdout(predicate::str::contains("--allow-fallback"))
        .stdout(predicate::str::contains("--update"))
        .stdout(predicate::str::contains("--no-a11y"));
}

/// A portable example (key/type/wait only) needs no screen: the dry run
/// opens no capture or input backend and prints the planned actions.
#[test]
fn dry_run_example_skill_prints_planned_actions() {
    let tmp = std::env::temp_dir().join(format!("glide-run-cli-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let skill = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../skills/examples/new-text-note.yaml");
    glide()
        .args(["--dry-run", "run"])
        .arg(&skill)
        .args(["--param", "title=Groceries"])
        .env("GLIDE_BACKEND", "x11")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("XDG_CONFIG_HOME", tmp.join("config"))
        .env("XDG_DATA_HOME", tmp.join("data"))
        .env("HOME", &tmp)
        .env("APPDATA", tmp.join("appdata"))
        .env("LOCALAPPDATA", tmp.join("localappdata"))
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""combo":["ctrl","n"]"#))
        .stdout(predicate::str::contains(r#""text":"Groceries""#));
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn run_rejects_unknown_param() {
    let tmp = std::env::temp_dir().join(format!("glide-run-bad-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let skill = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../skills/examples/new-text-note.yaml");
    glide()
        .args(["--dry-run", "run"])
        .arg(&skill)
        .args(["--param", "nope=1"])
        .env("GLIDE_BACKEND", "x11")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("XDG_CONFIG_HOME", tmp.join("config"))
        .env("XDG_DATA_HOME", tmp.join("data"))
        .env("HOME", &tmp)
        .env("APPDATA", tmp.join("appdata"))
        .env("LOCALAPPDATA", tmp.join("localappdata"))
        .assert()
        .code(1)
        .stderr(predicate::str::contains("nope"));
    let _ = std::fs::remove_dir_all(&tmp);
}

/// Runs `glide` with config and data dirs in a fresh temp dir, so the
/// developer's real config can't interfere.
fn isolated(tag: &str) -> (Command, std::path::PathBuf) {
    let tmp = std::env::temp_dir().join(format!("glide-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let mut c = glide();
    c.env("XDG_CONFIG_HOME", tmp.join("config"))
        .env("XDG_DATA_HOME", tmp.join("data"))
        .env("HOME", &tmp)
        .env("GLIDE_BACKEND", "x11")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("GLIDE_API_KEY");
    (c, tmp)
}

#[test]
fn do_offline_rejects_openai() {
    let (mut c, tmp) = isolated("off-openai");
    c.args([
        "do",
        "--offline",
        "--provider",
        "openai",
        "--model",
        "x",
        "t",
    ])
    .assert()
    .code(1)
    .stderr(predicate::str::contains("offline mode"))
    .stderr(predicate::str::contains("provider = \"ollama\""));
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn do_offline_rejects_remote_base_url() {
    let (mut c, tmp) = isolated("off-remote");
    c.args([
        "do",
        "--offline",
        "--provider",
        "ollama",
        "--base-url",
        "http://example.com:11434/v1",
        "t",
    ])
    .assert()
    .code(1)
    .stderr(predicate::str::contains("not local"));
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn do_offline_preset_in_config_is_enforced() {
    let (mut c, tmp) = isolated("off-preset");
    let cfg = tmp.join("glide.toml");
    std::fs::write(
        &cfg,
        "[model]\npreset = \"offline\"\nprovider = \"anthropic\"\n",
    )
    .unwrap();
    c.args(["do", "t", "--config"])
        .arg(&cfg)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("offline mode needs provider"));
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn do_help_lists_offline() {
    glide()
        .args(["do", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--offline"))
        .stdout(predicate::str::contains("nothing leaves this machine"));
}

#[test]
fn run_offline_rejects_cloud_provider() {
    let (mut c, tmp) = isolated("run-off");
    let skill = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../skills/examples/new-text-note.yaml");
    c.args(["--dry-run", "run"])
        .arg(&skill)
        .args([
            "--param",
            "title=x",
            "--offline",
            "--provider",
            "openai",
            "--model",
            "x",
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("offline mode"));
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn listen_help_lists_flags() {
    glide()
        .args(["listen", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--offline"))
        .stdout(predicate::str::contains("--voice-model"))
        .stdout(predicate::str::contains("--max-seconds"))
        .stdout(predicate::str::contains("--auto-stop"));
}

#[test]
fn voice_list_shows_models() {
    let (mut c, tmp) = isolated("voice-list");
    c.args(["voice", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("base"))
        .stdout(predicate::str::contains("not installed"));
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn download_unknown_model_fails() {
    let (mut c, tmp) = isolated("voice-dl");
    c.args(["voice", "download-model", "huge"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("tiny, base, small"));
    let _ = std::fs::remove_dir_all(&tmp);
}

#[cfg(not(feature = "voice"))]
#[test]
fn listen_without_feature_explains() {
    let (mut c, tmp) = isolated("listen-nofeat");
    c.arg("listen")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("--features voice"));
    let _ = std::fs::remove_dir_all(&tmp);
}

#[cfg(not(feature = "voice"))]
#[test]
fn voice_transcribe_and_devices_without_feature_explain() {
    for args in [
        &["voice", "devices"][..],
        &["voice", "transcribe", "x.wav"][..],
    ] {
        let (mut c, tmp) = isolated("voice-nofeat");
        c.args(args)
            .assert()
            .code(1)
            .stderr(predicate::str::contains("--features voice"));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

/// The TTY check runs first, so the microphone is never opened (stdin is a pipe here).
#[cfg(feature = "voice")]
#[test]
fn listen_requires_tty() {
    let (mut c, tmp) = isolated("listen-tty");
    c.arg("listen")
        .write_stdin("")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("interactive terminal"));
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn download_refused_under_offline_preset_before_network() {
    let (mut c, tmp) = isolated("voice-dl-offline");
    std::fs::create_dir_all(tmp.join("config/glide")).unwrap();
    let cfg = tmp.join("config/glide/config.toml");
    std::fs::write(&cfg, "[model]\npreset = \"offline\"\n").unwrap();
    // GLIDE_CONFIG works on every OS (macOS/Windows ignore XDG_CONFIG_HOME).
    c.env("GLIDE_CONFIG", &cfg)
        .args(["voice", "download-model", "base"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("--allow-online"));
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn setup_refuses_without_a_terminal() {
    let dir = std::env::temp_dir().join(format!("glide-setup-notty-{}", std::process::id()));
    let cfg = dir.join("config.toml");
    glide()
        .args(["setup", "--config"])
        .arg(&cfg)
        .write_stdin("1\n\nkey\n")
        .assert()
        .failure()
        .stderr(predicate::str::contains("needs an interactive terminal"));
    assert!(!cfg.exists());
}

#[test]
fn dry_run_setup_is_refused() {
    let dir = std::env::temp_dir().join(format!("glide-setup-dry-{}", std::process::id()));
    let cfg = dir.join("config.toml");
    glide()
        .args(["--dry-run", "setup", "--config"])
        .arg(&cfg)
        .assert()
        .failure()
        .stderr(predicate::str::contains("--dry-run"));
    assert!(!cfg.exists());
}
