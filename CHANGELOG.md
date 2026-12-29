# Changelog

## Unreleased
- `glide setup`: first-time wizard. Pick Gemini (free tier), xAI Grok, Claude, OpenAI or another OpenAI-compatible API, or local Ollama; accept the default model (`gemini-3-flash-preview`, `grok-4`, `claude-opus-5-5`, `gpt-4.1-mini`, `qwen2.5vl:7b`) or type one; the key is read hidden, tested with one short text-only request and saved in that provider's `[keys]` entry (a key for another URL, e.g. DeepSeek, goes to `[model] api_key` and is dropped when the provider or URL changes). Comments and other sections are kept, file mode 0600. Refuses without a terminal.
- `glide gui`: desktop app (new crate `glide-gui`, egui/eframe 0.35 with the OpenGL renderer; default feature `gui`). Do a task with a live step list and the screenshot the AI saw with its target marked; Dry run on by default; Stop. Risky steps are confirmed in the app (trusted reason and action first, model text last; Deny is the default: Enter/Escape deny, keys can't press Allow, Allow needs a mouse click after 0.6 s; Stop or closing the window denies). Skills tab (lists `<config dir>/skills` and `./skills/examples`, parameter form, replay with the same confirmations). Settings tab (Test + Save through the `glide setup` writer). Runs are audited like `glide do`. While a run is active everything but Stop is locked. On Windows/macOS/X11 the window minimizes before the screen is used (the run stops if it is still visible after 1 s) and is restored without taking focus for questions; on Wayland it doesn't minimize and a desktop notification asks for approval. After a question is answered, key presses and typing without a point target are refused ("Focus may have changed; click the field or window you want first.") until a click. The model is told "The Glide window is not part of the task." Closing the window stops the run and waits up to 5 s for the current step.
- `glide gui`: 🎤 voice input next to the task box (builds with `--features voice`; new `glide-gui` feature `voice`, enabled by `glide-agent/voice`). Click to record (the microphone opens only then), click again to stop (or `[voice] max_seconds` / `auto_stop`); the transcript is made locally with whisper and put into the task box (replaced if empty, otherwise appended on a new line). It never starts a run: you review it and press Go. Recording and transcription run on a background thread; Cancel discards the audio; audio stays in memory and is dropped after transcription. Errors (no microphone, model not installed, no audio, heard nothing) are shown inline. Disabled during runs; greyed out with a tooltip in builds without voice. Settings shows the voice model and whether it's installed (the app never downloads).
- Fix (`glide gui`, Wayland): real runs no longer stop at once with "Glide couldn't hide its window". Whether to minimize is now decided from the session (`WAYLAND_DISPLAY` / `XDG_SESSION_TYPE`), not from winit, which reports "not minimized" on GNOME Wayland; there the UI lock and the approval notification protect the run, as documented. Windows, macOS and X11 still minimize and stop if the window doesn't hide within 1 s.
- `glide gui` Task tab: the step limit is explicit ("Limit steps" + number, default 15; otherwise "Dry runs do 1 step" or "Up to N steps (Settings → Max steps)"), a hint under Go explains which steps ask for Allow / Deny, and a finished run with no question says "No step needed your approval."
- API keys per provider: new `[keys]` table (`gemini`, `xai`, `anthropic`, `openai`), so switching provider keeps your keys. Resolution: `GLIDE_API_KEY` > `[model] api_key` > the `[keys]` entry for the provider's own endpoint > the provider's env var; `[keys]` entries and `XAI_API_KEY` (new) are only sent to their own host (the xAI key never to api.openai.com and vice versa). `glide setup` and the app's Settings write keys there (an old `[model] api_key` for a provider's own endpoint moves to that provider's entry, even when you switch provider; other URLs such as DeepSeek still use `[model] api_key`). Settings shows every provider as a row with a masked key, a per-provider Test, a key link and "Use this provider". New xAI Grok preset (OpenAI-compatible, `https://api.x.ai/v1`, default `grok-4`); new defaults `gemini-3-flash-preview` (Gemini) and `gpt-4.1-mini` (OpenAI). `glide setup`'s list is now 1 Gemini, 2 Grok, 3 Claude, 4 OpenAI-compatible, 5 Ollama.
- New config section `[gui]` with `a11y` (default true).
- `glide --dry-run setup` is refused.
- Fix (Wayland): a stale saved portal restore token (GNOME: "Portal request didn't succeed with no information") no longer breaks every run. Glide deletes the token, prints `glide: saved Wayland permission was stale; asking again` (also shown in the app) and retries once without it, only when the portal rejected the session start; no retry when no token was used, the dialog was cancelled, or D-Bus/the session worker failed.
- Fix: Gemini clicks were offset; Glide now uses Gemini's native 0–1000 coordinates (prompt, element list and history in 0–1000; replies converted to screenshot pixels right after parsing, in `glide do` and skill healing).
- Fix: the model could see the terminal running Glide and try to answer its `Allow? [y/N]` prompts. The system prompt now tells it to leave Glide's own terminal alone; typing exactly `y`/`yes` (any case, with or without Enter) needs confirmation ("typed text looks like an answer to a [y/N] prompt"); and an action proposed for the third time within 6 steps while the screen has not changed (32x18 grayscale fingerprint) is not executed, except scrolling, waiting and navigation keys (the model is told to try something else or reply done). README tip: keep Glide's terminal out of the AI's view.

## Unreleased (v0.6: Voice + Offline)
- `glide listen`: push-to-talk (Enter, speak, Enter), transcribed locally with whisper.cpp, always shown, and run as a `glide do` task only after an explicit `y` (`e` edits and asks again; type-ahead is discarded; no `--yes`). Flags: `--voice-model`, `--language`, `--max-seconds`, `--auto-stop`, `--device`, plus every `glide do` model flag. The audit log records the confirmed transcript.
- `glide voice list | download-model <name> [--force] | transcribe <wav> | devices`. Models (tiny/base/small and `.en` variants, q5_1) are pinned to a fixed Hugging Face commit and SHA-256; `download-model` is the only command that downloads, and models are re-verified before every load.
- Voice is an opt-in build feature: `cargo install glide-agent --features voice` (needs cmake, a C++ compiler; libasound2-dev on Linux). New crate `glide-voice` (pure-Rust core; `mic` = cpal, `whisper` = whisper-rs).
- `--offline` (`glide do`, `glide listen`, `glide run`) and `[model] preset = "offline"`: only a loopback Ollama is allowed, checked before any backend, portal or microphone opens.
- Offline hardening of the Ollama client: proxies ignored, redirects refused, `localhost` pinned to 127.0.0.1 and ::1.
- New `[voice]` config section.
- Every run path, including `glide run` healing, builds its model through one `prepare_model` step.

## Unreleased (v0.5: accessibility, partial)
- Accessibility-tree grounding (`glide-a11y`: AT-SPI on Linux, UI Automation on Windows; unverified on real desktops): `glide do` lists the focused window's controls and the model can click an element by role and name; every click/scroll/drag is checked against the element under it (stricter only). Element targets are disabled on Wayland. `--no-a11y` turns it off. The audit log records the resolved action and the touched elements.
- MCP: new `a11y_tree` tool; point actions are checked against the element under them.
- Skills get the same element-under-point check in `glide run` and MCP `run_skill`; `glide run --no-a11y`. Skill files hold points only (element targets are rejected), and `glide do --save` saves an element click as the point it resolved to.

## Unreleased (v0.4: Skills)
- Status: implemented; real-hardware verification pending.
- Skills: a task saved as a single YAML file (`version: 1`, `params`, `steps`) with inline grayscale target crops, replayed with zero model calls.
- `glide do "<task>" --save skill.yaml`: save a successful run as a skill (`--name`, `--force`; exit 3 if the task finished but the skill wasn't saved).
- `glide record skill.yaml`: teach by doing the task yourself (X11, Windows, macOS; refused on Wayland). Ctrl+Alt+End finishes.
- `glide run skill.yaml [--param k=v]...`: replay with template matching; a lost target is healed by the model (printed, never silent), or fails with `--no-heal`, or, with `--no-heal` (or when no model is available), uses the recorded point only if `--allow-fallback` is given. A recorded or shifted point outside the screen fails the step. `--update` writes healed steps back after a successful run, keeping params. `--dry-run` prints the planned actions. Exit codes 0 / 1 / 130.
- A click or scroll step with a point but no stored target is treated like a lost target (heal, fallback or fail), never clicked blindly.
- Replay captures the screen only for steps that have a screen point; key, type and wait steps never capture.
- MCP: new `run_skill { path, params }` tool. Paths are confined to the glide skills directory or the server's working directory; no healing; every step counts toward the action cap and uses the same dialogs, lockout and audit log.
- Example skills in `skills/examples`, validated in CI.
- Safety: skill files are untrusted; every replayed step goes through validation, policy, confirmation and the audit log. There is no way to skip confirmations.

## Unreleased (v0.2)
- `glide do "<task>"`: AI agent loop with screenshot → decide → safety check → act.
- Providers: Ollama (default, local), OpenAI-compatible (OpenAI, DeepSeek, OpenRouter, vLLM, LM Studio), Claude (official SDK, `claude-opus-5-5`), Gemini.
- Safety: local confirmation for risky steps, Ctrl+C stop, JSONL audit log, step limit.
- Screenshot coordinates are mapped to real screen coordinates, multi-monitor origin aware (HiDPI-aware on macOS; Windows uses a per-monitor DPI manifest).
- **Breaking:** action JSON keys are strings (`"combo": ["ctrl","s"]` or `"ctrl+s"`); click `button`/`count` are optional.
- Native Wayland via xdg-desktop-portal (ScreenCast + RemoteDesktop): one consent, remembered. Auto-selected on Wayland; override with `GLIDE_BACKEND=x11|portal`.
- MSRV is now Rust 1.94.1.
- Release workflow (Linux x86_64, Windows x86_64, macOS arm64/x86_64 binaries + `SHA256SUMS` on `v*` tags), `install.sh` / `install.ps1` one-line installers with checksum verification, mdBook docs site (`docs/book`, deployed to GitHub Pages), issue/PR templates, `SECURITY.md` and `CODE_OF_CONDUCT.md`.
- `glide mcp`: MCP stdio server (screenshot, click, type, key, scroll, drag, wait) for Claude Code, Codex and Cursor, with the same policy, desktop-dialog confirmation, action cap and audit log as `glide do`.

## 0.1.0 — 2026-12-18
- Workspace with `glide-core`, `glide-capture`, `glide-input`, `glide-agent`.
- `glide shot | click | type | key | scroll`, with `--dry-run`.
- CI on Linux, Windows, macOS.
