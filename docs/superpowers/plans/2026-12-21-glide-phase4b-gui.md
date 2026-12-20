# Glide Phase 4b: Desktop App (`glide gui`) + `glide setup` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make Glide usable without a terminal:
1. `glide setup`: an interactive first-time wizard that picks a provider and model, reads the API key **hidden**, tests it with one tiny text-only request, and writes `[model]` to the config file (mode 0600, other sections and comments kept).
2. `glide gui`: a small desktop app (egui/eframe) to do a task, watch the steps live (with the screenshot the AI saw and the target point marked), confirm risky steps in the app, replay skills and edit settings.

**Branch:** `phase4b-gui`, from `main`. Another branch (`fix-gemini-coords`) is changing `glide-engine` (`agent.rs`, `protocol.rs`) and `glide-models`, so this plan changes **nothing** in those crates: everything the GUI needs (`StepRecord::shot` / `shot_action` with `keep_shots`, the `Confirmer` trait, `on_step`, the cancel flag) already exists.

## Architecture

```
glide (binary, crate glide-agent)
 ├─ setup.rs       glide setup: wizard + pure TOML merge + private (0600) write + KeyTester trait
 ├─ gui_host.rs    [feature gui] implements glide_gui::Host with config/backend/prepare_model
 └─ cli.rs         `glide setup [--config]`, `glide gui` (feature gui)

glide-gui (new library crate, no dependency on the binary)
 ├─ host.rs        Host trait (what the app needs from the binary), ProviderKind, Settings, RunKit
 ├─ confirm.rs     GuiConfirmer (Confirmer impl) + ConfirmRequest + question parsing
 ├─ run.rs         RunEvent, RunState state machine, worker threads (agent / skill), StepView
 ├─ skills.rs      skill discovery + parameter form
 ├─ settings.rs    settings form + validation
 ├─ app.rs         eframe::App (rendering only)
 └─ lib.rs         pub fn run(host) -> opens the window
```

- The binary injects a `Host` (`Arc<dyn Host>`) so `glide-gui` never depends on `glide-agent` (no cycle) and the run logic is testable with fakes (`FakeCapturer`, `RecordingDriver`, a scripted model).
- **Threads:** the UI thread runs eframe. Each run gets a worker thread with its own current-thread tokio runtime. The worker opens the backend through `Host::open_run` (on the worker thread: capturers need not be `Send`), runs `Agent`/`Replayer`, and sends `RunEvent`s over `std::sync::mpsc`, waking the UI with a `notify` callback (`egui::Context::request_repaint`).
- **Stop** sets the run's `Arc<AtomicBool>` cancel flag (the same flag Ctrl+C sets in `glide do`).
- **Audit log:** `Host::open_run` opens `AuditLog` exactly like `glide do` / `glide run`.

### Confirmations (`GuiConfirmer`)
- `confirm(question)` creates a one-shot `sync_channel(1)`, sends `RunEvent::Confirm(ConfirmRequest { question, reply })` and blocks the agent thread, polling every 50 ms.
- Returns `false` (Deny) when: the UI dropped the request (Stop, window closed, any error), the cancel flag is set (Stop while confirming), or the event channel is gone. Only an explicit `true` from the UI allows.
- The UI shows a modal: trusted part first (policy reason, `action:`, `element under point` lines), the model's text (`model says:`) last, in a separate muted box labelled "model text (untrusted)". All lines go through `glide_safety::sanitize`.
- **Deny is the default:** Enter, Escape and Space are consumed every frame while the modal is open and answer Deny. Allow only counts a **primary pointer click** (`Response::clicked_by(PointerButton::Primary)`, never keyboard/AccessKit activation) and is disabled for the first 600 ms (no click-through from a double-click). No "allow all", no auto-allow. AccessKit is not compiled in (no external AT-SPI "press" action on Allow).

### Self-visibility
- Non-dry runs: after the backend is opened, the worker sends `RunEvent::Hide` and waits a settle delay (600 ms) before the first screenshot; the UI sends `ViewportCommand::Minimized(true)`.
- A confirmation sends `Minimized(false)` + `Focus`; after the answer the UI minimizes again and `GuiConfirmer` waits the settle delay before returning (so neither the action nor the next screenshot sees Glide).
- At the end (`Finished`) the window is restored and focused.
- The task sent to the model gets `\n(The Glide window is not part of the task.)` appended (in `glide-gui`, not in the engine).
- Caveat (documented): on Wayland, minimizing depends on the compositor (GNOME honours `xdg_toplevel.set_minimized`; restoring/focusing a minimized window programmatically may not work, in which case the user clicks Glide in the dock; the confirmation also stays pending until answered).

### Settings & config
- New optional config section `[gui] a11y = true` (accessibility tree on/off for the app). Max steps reuse `[safety] max_steps`.
- `setup::merge_config(existing_text, &ConfigUpdate) -> Result<String>` uses `toml_edit` (already in `Cargo.lock`) so comments and other sections survive. `[model]` keys are replaced; `api_key` is `Keep | Set | Clear`, and `Keep` becomes `Clear` if the provider or base URL changed (a key is never sent to a different provider). `preset` is removed when the provider isn't Ollama.
- `setup::write_private(path, text)`: create parent dirs, write a sibling temp file created with mode 0600 (Unix), `fsync`, rename over the target, then `chmod 0600` again. Same writer for `glide setup` and GUI Settings → Save.

### `glide setup`
- Refuses unless stdin and stdout are terminals.
- Provider menu: 1 Gemini (free tier), 2 Claude, 3 OpenAI-compatible, 4 local Ollama. Default model: `gemini-2.5-flash`, `claude-opus-5-5`, user-entered (OpenAI), `qwen2.5vl:7b` (+ note: `qwen2.5vl:3b` or a cloud model on CPU-only machines). OpenAI asks for a base URL (default `https://api.openai.com/v1`), Ollama offers `http://localhost:11434/v1`.
- Key: `rpassword::prompt_password` (hidden). Empty = keep the saved key (same provider/URL only) or none (Ollama; Claude falls back to `ant auth login` / `ANTHROPIC_API_KEY`).
- Test: `KeyTester` trait. Real impl builds the provider via `config::prepare_model_with(.., env = none)` (so the entered key, not `GLIDE_API_KEY`, is tested) and sends one text-only request (`"Reply with the single word OK."`). Failure → error (sanitized, never containing the key) and "Save anyway? [y/N]".
- Never prints the key; warns if `GLIDE_API_KEY` is set (it overrides the file).

## Dependencies (MSRV 1.94.1)

| Crate | Version | rust-version | Why |
|---|---|---|---|
| `eframe` | 0.35 (`default-features = false`, `glow`, `default_fonts`, `wayland`, `x11`) | 1.92 | 0.36+ need 1.95. glow (OpenGL) instead of wgpu: far fewer crates. No accesskit, no persistence. |
| `winit` | (eframe's) features `wayland-dlopen`, `wayland-csd-adwaita` | | dlopen: no libwayland link at build time; CSD: title bar on GNOME. |
| `rpassword` | 7.5 | 1.85 | hidden key entry |
| `toml_edit` | 0.25 | (already in lockfile) | comment-preserving config edits |
| `egui_kittest` (dev, if it builds light) | 0.35 | 1.92 | headless UI test of the confirm modal |

No tray icon, no gtk. Linux build deps: none beyond the existing list (wayland/x11/EGL/xkbcommon are loaded at runtime); verify in CI.

## Tasks

### Task 1: plan (this file)
- [ ] Commit.

### Task 2: setup core (binary, `setup.rs`)
- [ ] Tests first: `merge_config` keeps other sections and comments; replaces `[model]` keys; `KeyChange::Keep` → kept only for same provider+base_url; `Clear` removes; preset dropped for non-Ollama; writes `[gui] a11y` and `[safety] max_steps`; invalid existing TOML is an error (never overwritten); `write_private` creates dirs and yields mode 0600 (Unix) and replaces content; `default_model` per provider.
- [ ] Implement `ProviderChoice`, `ConfigUpdate`, `KeyChange`, `merge_config`, `write_private`, `KeyTester`, `RealTester`.
- [ ] `GuiConfig` (`[gui] a11y`) in `config.rs`.

### Task 3: `glide setup` wizard
- [ ] Tests: wizard flow with scripted line input + fake key reader + fake tester (writes expected file; test failure → ask; never echoes key; non-TTY refused).
- [ ] `cli.rs` `Setup { --config }`; `main.rs` dispatch; `rpassword` dep.

### Task 4: `glide-gui` crate skeleton + Host + confirmer
- [ ] Crate with eframe 0.35 (glow). `host.rs` types. `confirm.rs` tests: allow/deny pass-through, dropped request → deny, cancel while waiting → deny, closed channel → deny, settle delay after answer when hiding; `ConfirmPrompt::parse` splits trusted vs model text and sanitizes.

### Task 5: run worker + state machine
- [ ] Tests: `RunState` transitions (Idle→Running→Confirming→Running→Finished; Stop → Stopping; events after Finished ignored; can't start while running); `effective_max_steps`; `task_with_note`; `StepView::from_record` (sanitized text, point from `shot_action`); worker end-to-end with fake host (FakeCapturer + RecordingDriver + scripted model): steps stream, Done outcome, Hide sent only for non-dry runs, confirmation round-trip, Stop.

### Task 6: skills discovery + params form + skill worker
- [ ] Tests: discovery of `*.yaml|*.yml` in the skills dir and `./skills/examples` (sorted, unreadable/invalid files listed with an error, missing dirs fine, dedup); params form defaults; `build_args` rejects missing required params; skill worker with fakes.

### Task 7: settings form
- [ ] Tests: validation (OpenAI needs model + base URL; URL must be http(s); max steps 1-200; Gemini/OpenAI need a key unless one is saved); to `ConfigUpdate` conversion; key never in `Debug`.

### Task 8: app rendering + `glide gui`
- [ ] `app.rs` (Do / Skills / Settings tabs, confirm modal, thumbnail with marker, minimize/restore), `lib.rs::run`.
- [ ] Binary: feature `gui` (default on), `gui_host.rs`, `Command::Gui`.
- [ ] Optional `egui_kittest` test: modal Enter → Deny.

### Task 9: CI + docs
- [ ] CI/release apt list (if needed), README sections, Quick start steps 1-2, book page `desktop-app.md`, CHANGELOG, spec status.

## Verification (every task)
`cargo test --workspace`, `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo +1.94.1 check --workspace --locked`. Never launch the GUI, never run `glide do/run/shot/record/listen`, never make real model calls.
