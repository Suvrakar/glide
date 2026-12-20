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
fn mcp_help_lists_max_actions() {
    glide()
        .args(["mcp", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--max-actions"));
}
