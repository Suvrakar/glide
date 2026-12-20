<div align="center">

<img src="assets/banner.svg" alt="Glide: open-source AI desktop agent in Rust" width="100%">

# Glide: open-source AI desktop agent (computer-use) in Rust

**Let any AI model use your computer.** Glide looks at your screen, decides, and clicks and types for you.
It runs on Linux, Windows and macOS, works with cloud or **fully local** models, and (soon) learns a task once and replays it forever.

[![CI](https://github.com/Suvrakar/glide/actions/workflows/ci.yml/badge.svg)](https://github.com/Suvrakar/glide/actions/workflows/ci.yml)
[![License: MIT/Apache-2.0](https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-blue)](#license)
![Rust 1.94.1+](https://img.shields.io/badge/rust-1.94.1%2B-orange)
![Platforms](https://img.shields.io/badge/platforms-Linux%20%7C%20Windows%20%7C%20macOS-lightgrey)
[![GitHub stars](https://img.shields.io/github/stars/Suvrakar/glide?style=social)](https://github.com/Suvrakar/glide/stargazers)

**⭐ Star the repo to follow along. Glide is being built in the open, one release at a time.**

</div>

> [!IMPORTANT]
> **Status: v0.2 in development.** `glide do "..."` (the AI agent loop) works on Windows, macOS and Linux X11. Native Wayland support (via the desktop portal) is implemented but not yet verified on real hardware. GNOME is the first target, ahead of the v0.2.0 release. Items marked 🚧 are planned.

<p align="center"><img src="assets/terminal.svg" alt="Glide CLI output" width="85%"></p>

## Why Glide?

AI "computer-use" agents are powerful, but the current options are **closed, tied to one vendor, or slow and expensive**:
every click is another model call. Glide aims to fix that:

- 🧠 **Any model:** OpenAI-compatible APIs (OpenAI, DeepSeek, OpenRouter, vLLM, LM Studio), Anthropic Claude, Google Gemini, and **Ollama for 100% local and private** use. ✅ (main branch)
- 🔁 **Teach once, replay forever:** record a task one time and save it as a readable YAML *skill*. Replays run **with zero model calls**, so they're fast, free and repeatable. The model only steps in to repair a step that broke because the UI changed. ✅ implemented (main branch); real-hardware verification pending
- 🎯 **Clicks real buttons, not guessed pixels:** Glide reads the OS accessibility tree (AT-SPI on Linux, UI Automation on Windows), so the model can target actual UI elements and Glide checks what a click lands on, with screenshots as the fallback. 🚧 implemented, unverified on real desktops (element targeting off on Wayland; macOS not yet)
- 🔌 **MCP server:** let Claude Code, Codex, Cursor or any MCP client drive your desktop through Glide. ✅ (main branch), real-client verification pending
- 🛡️ **Safety guardrails:** Glide asks you (in the terminal for `glide do`, in a desktop dialog for `glide mcp`) before steps that match a risk heuristic (risky words like delete, send or purchase; risky key combos; Enter; typed newlines), and the model can't answer the confirmation for you. Plus Ctrl+C to stop, a step limit and an audit log. The heuristic is not a guarantee: see [How it stays safe](#how-it-stays-safe). ✅ (main branch) App allowlists and a global kill-switch hotkey are 🚧 v0.5.
- 🦀 **Native and small:** a single Rust binary, no Electron, no Chromium. ✅
- 🖥️ **Cross-platform:** Linux, Windows and macOS. ✅

<p align="center"><img src="assets/architecture.svg" alt="How Glide works: look, decide, check safety, act, verify" width="85%"></p>

## How it compares

| | **Glide** | Closed desktop agents (e.g. OpenAI Skydive) | Other open-source agents |
|---|---|---|---|
| Open source | ✅ MIT / Apache-2.0 | ❌ | ✅ |
| Bring any model, incl. local Ollama | ✅ | ❌ single vendor | varies |
| Record once, replay without the model | ✅ (main branch), verification pending | ❌ | rare |
| Accessibility-tree element targeting | 🚧 implemented (Linux X11, Windows), unverified on real desktops | varies | rare |
| MCP server | ✅ (main branch), real-client verification pending | ❌ | some |
| Fully offline: local model + local speech-to-text (whisper.cpp) | ✅ (main branch), real-hardware voice verification pending | ❌ | rare |
| Native binary, no Electron | ✅ | varies | varies |

*The comparison reflects our understanding as of December 2026. Corrections are welcome via issues.*

## Quick start: how to use Glide

**1. Install.** Until the first binary release is tagged, build from source ([full instructions](#from-source)):

```bash
# Debian/Ubuntu build deps (see "From source" for the full list)
sudo apt install -y pkg-config clang libxcb1-dev libxrandr-dev libdbus-1-dev libpipewire-0.3-dev \
  libwayland-dev libegl-dev libgbm-dev libxdo-dev libxi-dev libxtst-dev
cargo install --locked --git https://github.com/Suvrakar/glide glide-agent
glide --version
```

This installs both the command line and the desktop app: next, run `glide setup` (step 2), or open the app with `glide gui`.

**2. Pick an AI model: run `glide setup`.** It asks which provider to use, suggests a model, reads your API key **hidden**, tests it with one short request and saves it (owner-only). Glide sends a screenshot to a vision model every step, so speed depends on your hardware:

| Your computer | Pick in `glide setup` | Notes |
|---|---|---|
| No dedicated GPU (most office laptops) | **Gemini** (free tier) or **Claude** | Free Gemini key: <https://aistudio.google.com/apikey> |
| NVIDIA/AMD GPU with 8 GB+ VRAM, or Apple Silicon | **Ollama, 100% local and free** | First `ollama pull qwen2.5vl:7b` |
| Any OpenAI-compatible API (OpenAI, DeepSeek, OpenRouter, LM Studio) | **OpenAI-compatible** | Enter the base URL and a vision model |

Prefer clicking? `glide gui` opens the [desktop app](#desktop-app-glide-gui), whose Settings tab does the same. Flags (`--provider`, `--model`) and environment variables (`GLIDE_API_KEY`, `ANTHROPIC_API_KEY`, ...) still work and override the file.

> [!WARNING]
> Local vision models on a CPU-only machine are **very slow**: a single step can take several minutes or time out. If you have no GPU, use a cloud model, or try the smaller `--model qwen2.5vl:3b`.

**3. Check that Glide can see your screen.**

```bash
glide shot -o screen.png     # Wayland: approve the screen-share dialog
```

**4. Do a dry run first.** Glide shows what it *would* do, without clicking or typing anything:

```bash
glide --dry-run do "open the calculator"                          # local Ollama
glide --dry-run do "open the calculator" --provider anthropic     # Claude
```

**5. Let it act.** Watch the first runs. Risky steps (delete, send, pay, Enter, closing apps) stop and ask you `Allow? [y/N]`. Press **Ctrl+C** to stop, twice to quit immediately.

```bash
glide do "open the calculator and compute 12*34" --max-steps 10
```

Tip: keep the terminal that runs Glide small or on another workspace/monitor so the AI doesn't see it.

**6. Teach it once, replay it forever.** Save a successful run as a skill, then replay it without any AI calls:

```bash
glide do "export this invoice as PDF" --save invoice.yaml
glide run invoice.yaml
```

**Or use the app:** `glide gui` does all of the above in a window: type a task, watch each step with the screenshot the AI saw, and click Allow/Deny on risky steps. See [Desktop app](#desktop-app-glide-gui).

**More:** drive your desktop from Claude Code/Codex/Cursor ([MCP](#use-glide-from-claude-code-codex-or-cursor-mcp)), speak tasks ([Voice](#voice-local-speech-to-text)), or guarantee nothing leaves your machine ([Offline mode](#offline-mode)).

**Troubleshooting**

| Problem | Fix |
|---|---|
| A step never finishes / times out | The model is too slow for your hardware: use a cloud model or `qwen2.5vl:3b` (see step 2) |
| `no API key` | Set `GLIDE_API_KEY` (or `ANTHROPIC_API_KEY` / `OPENAI_API_KEY` / `GEMINI_API_KEY`) |
| Screenshot fails on Linux | Wayland: approve the dialog. X11: run inside an X11 session, or force a backend with `GLIDE_BACKEND=x11` / `portal` |
| Clicks land in the wrong place | Report it with your OS, display scaling and `glide shot` output; try `--no-a11y` |
| Risky steps are denied without asking (MCP) | Install `zenity` (Linux) so Glide can show its confirmation dialog |

## First-time setup (`glide setup`)

```bash
glide setup                      # writes GLIDE_CONFIG or ~/.config/glide/config.toml
glide setup --config ./my.toml   # another file
```

1. Choose a provider: Google Gemini (free tier), xAI Grok, Anthropic Claude, OpenAI or any OpenAI-compatible API, or local Ollama.
2. Accept the suggested model (`gemini-3-flash-preview`, `grok-4`, `claude-opus-5-5`, `gpt-4.1-mini`, `qwen2.5vl:7b`) or type another; OpenAI-compatible APIs ask for the base URL. For Ollama on a machine without a GPU, use `qwen2.5vl:3b` or a cloud model.
3. Paste the API key. It is not echoed and never printed. Enter keeps the key already saved for that provider; for Claude, Enter means "use `ant auth login` / `ANTHROPIC_API_KEY`".
4. Glide sends **one short text-only request** (no screenshot) to check the model and key. If it fails, you are asked whether to save anyway.
5. Only `[model]` and that provider's entry in `[keys]` change; comments and other sections are kept. The file is written with mode 0600 (owner-only). Keys are saved **per provider** (`[keys] gemini / xai / anthropic / openai`), so switching provider keeps them, and each key is only ever sent to its own provider. A key for another URL (e.g. DeepSeek) is kept in `[model] api_key` and dropped when you switch provider or URL; `preset = "offline"` is removed when you pick a cloud provider.

`glide setup` needs an interactive terminal. `GLIDE_API_KEY` in your environment still overrides the saved key (setup tells you).

## Desktop app (`glide gui`)

<p align="center"><img src="assets/glide-gui.png" alt="The Glide desktop app: type a task, dry run, Go" width="85%"></p>

```bash
glide gui
```

A small window (egui, OpenGL) with three tabs:

- **Do a task:** type the task, see the provider/model from your config, choose **Dry run** (on by default when the app opens: nothing is clicked or typed, but screenshots still go to the model) and the step limit (**Limit steps**; otherwise dry runs do 1 step and real runs use Settings → Max steps), then **Go**. With a voice build, the 🎤 button next to the task box records you and puts the local transcript into the box (see [Voice](#voice-local-speech-to-text)); it never starts a run by itself. **Stop** ends the run after the current step (like Ctrl+C). Each step shows the model's thought (sanitized), the action and the decision/result, next to the latest screenshot the AI saw with its click target marked in red.
- **Risky steps are confirmed in the app.** The window comes back and shows the reason and the action first and the model's own words last, labelled untrusted. **Deny is the default:** Enter and Escape deny, keyboard keys can never press Allow, and Allow only counts a mouse click (and only after the question has been visible for 0.6 s). There is no "allow all". Stop or closing the window while a question is open denies it.
- **Skills:** lists `*.yaml` skills from `~/.config/glide/skills` (your config directory) and `./skills/examples`; pick one, fill in its parameters and **Go** (with its own Dry run switch). Replays use the same policy, confirmations and audit log as `glide run`.
- **Settings:** a list of providers (Google Gemini, xAI Grok, Anthropic Claude, OpenAI, Local Ollama), each with a masked key field (leave empty to keep the saved one; **Remove** deletes it), a **Test** button (one short text request to that provider only) and a link to get a key; pick **Use this provider** and set its model (and base URL for OpenAI-compatible / Ollama). Keys are stored per provider in `[keys]`, so switching keeps them. Also accessibility tree on/off (`[gui] a11y`) and max steps (`[safety] max_steps`). **Save** uses the same owner-only writer as `glide setup`.

Every run is written to the audit log, as with `glide do`.

**The app stays out of the AI's way.**

- **Locked during runs:** while a run is going, every control except **Stop** is disabled (tabs, task box, Skills, Settings), so even if the AI sees or clicks Glide's window nothing happens.
- **Windows, macOS, X11:** before the first screenshot Glide minimizes its window and waits until the system reports it minimized; if it is still visible after 1 s, the run stops ("Glide couldn't hide its window; stopping so the AI doesn't act on it"). For a risky step the window is restored (without taking keyboard focus) and flashes in the taskbar; after your answer it minimizes again before the step runs.
- **Wayland** (detected from `WAYLAND_DISPLAY` or `XDG_SESSION_TYPE=wayland`): apps can't tell whether they are minimized, so Glide does **not** minimize there and relies on the lock. When a risky step waits, the taskbar/dock asks for attention and a desktop notification says "Glide needs your approval".
- **Keyboard focus after you answer:** clicking Allow or Deny moves keyboard focus. The step you allowed runs as shown; after that, Glide refuses key presses and typing that aren't aimed at a point and tells the model "Focus may have changed; click the field or window you want first.", until it clicks something.
- The task also tells the model "The Glide window is not part of the task." In a dry run the window stays visible (the model may see it).
- `glide gui` takes no `--provider`/`--model` flags: it always uses your config (edit it in Settings). Closing the window stops a run and waits up to 5 s for the current step to finish.
- **Windows:** `glide` is a console program, so starting `glide gui` from Explorer or a shortcut also opens a console window; keep it open while the app runs.

The app is part of the default build (`cargo feature gui`); `cargo install glide-agent --no-default-features` leaves it out. It loads OpenGL/EGL, Wayland/X11 and xkbcommon at run time, which every Linux desktop has.

## Install

> [!NOTE]
> Prebuilt binaries are published with tagged releases. **No release with binaries has been tagged yet**, so until the next tagged release the one-liners below will fail to download; use [from source](#from-source) for now.

**Linux (x86_64) and macOS (Apple Silicon and Intel):**

```bash
curl -fsSL https://raw.githubusercontent.com/Suvrakar/glide/main/install.sh | sh
```

**Windows (PowerShell):**

```powershell
irm https://raw.githubusercontent.com/Suvrakar/glide/main/install.ps1 | iex
```

The scripts download the archive for your platform from the latest GitHub release, check it against the release's `SHA256SUMS`, and install `glide` to `~/.local/bin` (`$GLIDE_INSTALL_DIR` to override) or `%LOCALAPPDATA%\glide\bin` on Windows (added to your user PATH). They never use sudo or admin rights. Add `--dry-run` to `install.sh` (`sh -s -- --dry-run` when piping) to see what it would download.

The Linux binary is built on Ubuntu 24.04 and needs glibc 2.39+ plus the shared libraries `libxdo3 libpipewire-0.3-0t64 libgbm1 libwayland-client0 libxcb1` (Debian/Ubuntu package names); the desktop app (`glide gui`) also loads `libegl1` and `libxkbcommon0` (plus `libxkbcommon-x11-0` on X11) at run time. On other distributions, build from source.

### From source

Requires **Rust 1.94.1+**.

**Linux build dependencies (Debian/Ubuntu):**

```bash
sudo apt-get install -y pkg-config libxcb1-dev libxrandr-dev libdbus-1-dev libpipewire-0.3-dev libwayland-dev libegl-dev libgbm-dev libxdo-dev libxi-dev libxtst-dev clang
```

```bash
cargo install --locked --git https://github.com/Suvrakar/glide glide-agent
```

> [!NOTE]
> **Linux:** X11, plus Wayland via the xdg-desktop-portal (implemented, verification pending; GNOME first). Set `GLIDE_BACKEND=x11` to force the X11 path, or `GLIDE_BACKEND=portal` to force the portal. See [Wayland](#wayland) for what you are approving.

**Docs:** <https://suvrakar.github.io/glide/> (after first deploy). The sources are in [`docs/book`](docs/book).

### Wayland

On Wayland, Glide goes through your desktop's portal dialogs:

- `glide shot` and `glide --dry-run do` ask for **screen capture only** (a plain screen-share dialog). This is never remembered and never grants mouse or keyboard control.
- Real input (`glide click`, `glide type`, `glide do`, `glide mcp`, ...) asks for **screen capture + remote control**. By default the approval is remembered: the portal returns a restore token, which Glide saves (owner-only, mode 0600) to `~/.local/share/glide/portal-restore-token` (`$XDG_DATA_HOME/glide/portal-restore-token` if that is set). Later runs present it and skip the dialog.
- **The token is a credential.** Any program running as your user that can read it can ask the portal for remote control of your desktop without a dialog (from the same app context). Your desktop still shows its screen-sharing indicator while a session is live.
- **Revoke:** delete `~/.local/share/glide/portal-restore-token` (and log out to end any session still running). Glide then asks again next time. The desktop may keep its own record of the grant, which deleting the file does not clear, so if the token may have been copied, treat it as still usable.
- **Opt out:** set `remember_portal_permission = false` under `[safety]` in the config file. Glide then asks every time, never saves a token, and deletes an existing one.
- **Known limitation (verification pending):** text is typed as keysyms, so characters that are not in your active keyboard layout may be dropped on Wayland.

## Usage (v0.1)

```bash
glide shot -o screen.png --max-side 1280   # screenshot of the primary monitor
glide click 640 360 --double               # double-click at x=640, y=360
glide type "hello world"                   # type text
glide key ctrl+s                           # key combos: ctrl, shift, alt, cmd/meta, f1-f12, enter, ...
glide scroll -- -5                         # scroll up
glide --dry-run key cmd+shift+4            # print the action as JSON instead of running it
```

Every command is a typed `Action` with a stable JSON form. The AI agent loop (`glide do`) uses the same format, and so do skills.

## Let the AI drive (`glide do`)

```bash
# 100% local with Ollama (default): needs a vision model
ollama pull qwen2.5vl:7b
glide do "open the calculator and compute 12*34"

# Claude (default model claude-opus-5-5); sign in with `ant auth login` or set ANTHROPIC_API_KEY
glide do "rename the files on the desktop to lowercase" --provider anthropic

# OpenAI (OPENAI_API_KEY is only sent to api.openai.com)
OPENAI_API_KEY=... glide do "..." --provider openai --model <vision-model>

# Any other OpenAI-compatible API: DeepSeek, OpenRouter, vLLM, LM Studio (use any placeholder key for local servers)
GLIDE_API_KEY=... glide do "..." --provider openai --base-url https://api.deepseek.com/v1 --model <model>

# Gemini (GEMINI_API_KEY is only sent to the default Gemini endpoint)
GEMINI_API_KEY=... glide do "..." --provider gemini --model gemini-3-flash-preview

# xAI Grok (OpenAI-compatible; XAI_API_KEY is only sent to api.x.ai)
XAI_API_KEY=... glide do "..." --provider openai --base-url https://api.x.ai/v1 --model grok-4

# Show the first step it would take (screenshot is still sent to the model; nothing is clicked)
glide --dry-run do "..."
```

Gemini points most accurately in its native coordinates (0–1000, normalized to the screenshot), so Glide asks Gemini for those and converts them to pixels automatically; other providers are asked for pixels. Nothing to configure.

| Provider | Config | Default model | Key (saved in `[keys]`) | Env var (own host only) |
|---|---|---|---|---|
| Google Gemini | `provider = "gemini"` | `gemini-3-flash-preview` | `gemini` ([get one](https://aistudio.google.com/apikey)) | `GEMINI_API_KEY` |
| xAI Grok | `provider = "openai"`, `base_url = "https://api.x.ai/v1"` | `grok-4` | `xai` | `XAI_API_KEY` |
| Anthropic Claude | `provider = "anthropic"` | `claude-opus-5-5` | `anthropic` | `ANTHROPIC_API_KEY` / `ant auth login` |
| OpenAI | `provider = "openai"` | `gpt-4.1-mini` | `openai` | `OPENAI_API_KEY` |
| Local Ollama | `provider = "ollama"` | `qwen2.5vl:7b` | none | none |

`GLIDE_API_KEY` is a key for whichever provider you chose. Precedence: `GLIDE_API_KEY` > `[model] api_key` > the `[keys]` entry for the provider's own endpoint > the provider's own variable. A `[keys]` entry or provider variable is only sent to that provider's own host (the xAI key never goes to api.openai.com, and vice versa).

With a cloud provider, each step's screenshot is sent to that provider. Use Ollama to keep everything local.

### How it stays safe

- Glide asks **you** (in the terminal for `glide do`; in a desktop dialog for `glide mcp`) before any step that matches its risk heuristic: risky words (*delete, send, purchase*, ...) in the model's description of the step, in typed text or in element names; risky key combos like `alt+f4`; pressing Enter; and typed text containing a newline. The model can't answer the confirmation for you.
- **Ctrl+C** stops after the current step; press it twice to quit immediately.
- Every step is written to an audit log (path printed at start; Glide warns if it can't create one).
- The step limit defaults to 30 (`--max-steps`).
- When the accessibility tree is available, a click is also checked against **the element it lands on** (and up to two enclosing controls, e.g. the menu item around an icon): a click on a button named "Delete account" asks you even if the model described it as "click the blue button", and the confirmation shows that element's name, as reported by the app.

> [!WARNING]
> The risk heuristic is not a guarantee. Text on the screen (a web page, an email, a chat) can try to steer the model, and a harmful step that doesn't match the heuristic runs without asking. Watch the first runs, keep `--max-steps` low, use `--dry-run`, and don't run it on screens showing untrusted content with sensitive apps open.

Optional config file at `~/.config/glide/config.toml` (Linux; `~/Library/Application Support/dev.glide.glide/` on macOS, `%APPDATA%\glide\glide\config\` on Windows), or any path via `GLIDE_CONFIG=/path/to/config.toml` (`glide do --help` shows the flags):
```toml
[model]
provider = "anthropic"   # ollama | openai | anthropic | gemini
# model = "claude-opus-5-5"
# base_url = "..."
# preset = "offline"     # local Ollama only, nothing leaves this machine (see "Offline mode")

[keys]                   # one key per provider (glide setup / Settings write these; file is 0600)
# gemini = "..."
# xai = "..."
# anthropic = "..."
# openai = "..."

[safety]
max_steps = 30
# remember_portal_permission = true   # Wayland: false = ask for remote control every run, delete the saved token
# confirm_words = ["delete", "send", "purchase"]   # REPLACES the built-in list; keep the defaults you want

[voice]                  # `glide listen` (see "Voice")
# model = "base"         # tiny | base | small | tiny.en | base.en | small.en
# language = "auto"      # or a code such as en, de
# max_seconds = 30       # 1-300
# auto_stop = false      # also stop after 1.5 s of silence
# device = "USB"         # part of the microphone's name (glide voice devices)

[gui]                    # `glide gui` (see "Desktop app")
# a11y = true            # read the accessibility tree during app runs
```

### Accessibility tree (element targeting)

Each step, `glide do` reads the interactive elements of the focused window (buttons, links, fields, menu items, ...) and gives the model a short list with their names and positions. The model can then click an element by role and name instead of guessing pixels, and Glide checks every click against the element under it (see above). If the tree is unavailable, Glide uses screenshots only. Disable it with `--no-a11y`.

**On Wayland, element targeting is disabled until it has been verified:** apps there often report window-relative positions and the portal's input space isn't screen pixels, so a click on an element's reported center could land somewhere else. The tree is still used to check what a click lands on (only ever adding confirmations), and the confirmation then says the position may be inaccurate.

| OS | Backend | Status |
|---|---|---|
| Linux | AT-SPI over D-Bus | 🚧 implemented, unverified on real desktops. X11 only for element targets (see above). GTK/Qt/LibreOffice/Firefox expose it; Chrome and Electron apps need `--force-renderer-accessibility`. |
| Windows | UI Automation | 🚧 implemented, unverified on real desktops (compiled in CI) |
| macOS | AXUIElement | 🚧 not yet: no safe Rust binding exposes element positions; Glide uses screenshots only |

Element names come from the apps, so Glide treats them like screen text: they're cleaned, shortened and marked as data, never instructions.

## Skills: teach once, replay forever

A skill is a task saved as a small YAML file. Replaying it sends no screenshots to a model and makes no model calls; the model is only asked when a step's target can't be found on screen.

**Teach it** in one of two ways:

```bash
# 1. Let the AI do it once and save the run (works everywhere, including Wayland)
glide do "open a new note and type Shopping list" --save note.yaml

# 2. Do it yourself while Glide watches (X11, Windows, macOS; not Wayland).
#    Press Ctrl+Alt+End to finish (on a Mac keyboard: Ctrl+Option+fn+Right).
glide record note.yaml
```

Then open the file and turn literals into parameters, e.g. replace `text: "Shopping list"` with `text: "{{title}}"` and declare `title` under `params:` (with an optional `default`).

**Run it:**

```bash
glide run note.yaml --param title="Groceries"
glide --dry-run run skills/examples/new-text-note.yaml   # print the planned actions, send no input
```

Each click/scroll/drag step stores a small grayscale crop of its target. On replay Glide finds that crop on the current screen, so the step still works when a window moved. If the target is gone or ambiguous:

- by default the model **heals** the step (same provider options as `glide do`: `--provider`, `--model`, `--base-url`, `--config`). Every healed step is printed; nothing changes silently. If no model can be set up, healing is off and Glide says so;
- `--no-heal` never calls a model: a step whose target is lost fails;
- `--allow-fallback` uses the recorded point for a lost target, but only with `--no-heal` or when no model is available (use with care: the screen may have changed). Without it, `--no-heal` fails lost targets. If healing was tried and failed, the step fails even with `--allow-fallback`. A fallback point outside the screen fails the step;
- `--update` writes the healed targets back into the file, only after the whole run succeeded. Your `{{params}}` stay as they are; the values you passed are never written back.
- `--dry-run` sends no input, but if a model is configured and a step needs healing, screenshots are still sent to the model, and risky steps still ask for confirmation.

Exit codes: 0 when every step succeeded, 1 on failure, 130 when cancelled with Ctrl+C.

Examples you can try are in [`skills/examples`](skills/examples) (key, type and wait steps only, so they work on any screen). Claude Code, Codex and Cursor can run skills too, through the MCP `run_skill` tool.

Safety:
- A skill file is **untrusted input**, like a model's reply: every step goes through the same checks, risky steps still ask you, and there is no flag to skip confirmations. Only run skills you have read.
- Recordings and saved runs keep **typed text verbatim**. Don't type passwords while teaching, and review a file before sharing it. Saved skill files are owner-only.
- Where the accessibility tree is available, every replayed click/scroll/drag is also checked against the element under it, like `glide do` and MCP clicks (this only ever adds confirmations; `--no-a11y` turns it off). Skills store points only: when `glide do --save` clicked an element by name, the skill keeps the point it resolved to.
- Every replayed step is written to the audit log, tagged `[skill]` (`[mcp] skill step` when run through MCP `run_skill`).

Status: ✅ implemented (main branch); real-hardware verification pending.

## Use Glide from Claude Code, Codex or Cursor (MCP)

`glide mcp` runs an MCP server on stdio that exposes `screenshot`, `click`, `type_text`, `key`, `scroll`, `drag`, `wait`, `run_skill` and `a11y_tree` (the focused window's controls with their centers in screenshot pixels, where the accessibility tree is available; on Wayland it warns that positions may be inaccurate; `--no-a11y` turns it off).

Claude Code:

```bash
claude mcp add glide -- glide mcp
```

Cursor and other clients that use the `mcpServers` JSON format:

```json
{"mcpServers": {"glide": {"command": "glide", "args": ["mcp"]}}}
```

Codex (`~/.codex/config.toml`):

```toml
[mcp_servers.glide]
command = "glide"
args = ["mcp"]
tool_timeout_sec = 300   # leave time to answer confirmation dialogs
```

Safety:
- Risky steps show a desktop dialog that only you can answer; it shows the exact action first and the client's description last, in «quotes». An unanswered dialog closes after 120 s and the step is denied. Actions too long to show in full (e.g. long `type_text`) are denied; split them into smaller steps. On Linux, install zenity for confirmations: `sudo apt install zenity`. Without it, risky steps are denied (kdialog is not used because it can't default to No).
- The `intent` text comes from the MCP client and is self-reported. Glide's risk heuristic looks at it, so a malicious or careless client can describe a risky step innocently, and steps that don't match the heuristic run without a dialog (up to the action cap). Only connect clients you trust, and keep `--max-actions` low.
- When the accessibility tree is available, click/scroll/drag points are checked against the element under them, so a click on "Delete account" asks you whatever the client's `intent` says; the dialog names that element before the client's description.
- After 3 declined or denied steps in a row, Glide refuses every further action until you restart `glide mcp`. There are also at most 50 confirmation dialogs per session.
- If the client cancels a call (MCP `notifications/cancelled`) before Glide starts it, the call returns "cancelled by client" and the step is skipped: no dialog, no input. A step already showing its dialog or being performed is not interrupted. When the client disconnects, `glide mcp` exits and any still-queued steps are never run.
- There is a per-session action cap (`--max-actions`, default 200).
- Every action is written to the audit log (path printed on stderr at start; Glide warns if it can't create one).
- `glide --dry-run mcp` records inputs without performing them (screenshots are still real; on Wayland this shows a screen-share prompt). Confirmation dialogs are still shown in a dry run.
- `--max-side` sets the default screenshot size when the client doesn't choose one.
- `run_skill` only reads skill files (`.yaml`/`.yml`) inside the glide skills directory (`~/.config/glide/skills` on Linux) or the directory `glide mcp` was started in; `..` and symlinks that lead outside are refused. Over MCP there is no healing (the client is already a model): a step whose target isn't found fails. Each step counts toward `--max-actions` and gets the same dialogs, element-under-point check, decline lockout and audit log as a single tool call. Path confinement is defense-in-depth, not a sandbox: if the server's working directory is `$HOME`, every `.yaml` file in your home directory is readable as a skill. Skill steps run over MCP are audited as `[mcp] skill step: ...`, and their dialogs read "skill step (from skill file)" rather than "requested by MCP client".

## Voice (local speech-to-text)

Talk to Glide instead of typing. Speech is transcribed **on your machine** with [whisper.cpp](https://github.com/ggml-org/whisper.cpp); audio is never saved or sent anywhere.

Voice is an opt-in build feature, because whisper.cpp is C++:

```bash
cargo install glide-agent --features voice
```

Build dependencies: cmake, a C++ compiler and libclang; on Linux also `libasound2-dev` (`sudo apt install cmake libasound2-dev clang`). CI builds and tests the voice feature on Linux; macOS and Windows should build but aren't tested in CI until v1.0. Without the feature, `glide listen` explains how to reinstall.

Download a model once (the only Glide command that downloads; the file is checked against a pinned SHA-256):

```bash
glide voice download-model base
glide voice list          # what's installed (and any leftover .part file from an interrupted download)
```

With `[model] preset = "offline"` in your config, `download-model` refuses unless you add `--allow-online`.

| Model | Download | Notes |
|---|---|---|
| `tiny` | 32 MB | fastest, least accurate |
| `base` (default) | 60 MB | good default on a laptop CPU |
| `small` | 190 MB | more accurate, slower |

`tiny.en`, `base.en` and `small.en` are English-only and slightly more accurate for English.

Use it:

```bash
glide listen              # Enter, speak, Enter; then review
glide --dry-run listen    # see the first step without any input
glide voice transcribe note.wav
glide voice devices       # pick a microphone with --device <part of its name>
```

**In the desktop app:** click 🎤 next to the task box, speak, click again (it also stops at `max_seconds`, or on silence with `auto_stop`). The text is transcribed locally and put into the task box (appended on a new line if you already typed something), so you can edit it and press **Go** yourself: voice never starts a run. **Cancel** discards the recording. Settings shows the voice model and whether it's installed. Without the `voice` feature the button is greyed out.

Glide shows what it heard and asks `Run this task? [y]es / [e]dit / [N]o`. Nothing runs unless you answer `y`; `e` lets you type the task yourself (it's shown again as `Task: "..."` and asked again). On Linux and macOS, anything typed before a question appears is discarded (on Windows, finish or clear any half-typed line first), and there is no `--yes`. The task then runs exactly like `glide do`: same confirmations, step limit and audit log, which records the confirmed text (`[voice] task: ...`).

Microphone permissions: macOS asks the first time (for your terminal app). Windows: Settings → Privacy & security → Microphone → "Let desktop apps access your microphone". Linux: PipeWire and PulseAudio work through their ALSA plugins.

Privacy: the microphone opens only after you press Enter (or click 🎤 in the app), and `● recording` is shown while it's open. Audio stays in memory, is dropped right after transcription, and is never written to disk or sent anywhere. Only the confirmed task text is audited.

## Offline mode

```bash
glide do --offline "open the calculator"
glide listen --offline
```

or in `config.toml`:

```toml
[model]
preset = "offline"
```

What offline mode guarantees:
- The only model allowed is Ollama at a loopback address (`localhost`, `127.0.0.0/8`, `[::1]`). A cloud provider or any other address (a LAN IP, `0.0.0.0`, `localhost.evil.com`, `http://localhost@evil.com`) is an error. Glide never silently rewrites your settings.
- The model's HTTP client ignores `HTTP_PROXY`/`HTTPS_PROXY`/`ALL_PROXY`, never follows redirects, and resolves `localhost` to 127.0.0.1 and ::1 without a DNS lookup.
- Speech-to-text is local, and `glide listen --offline` never downloads: a missing model is an error telling you to run `glide voice download-model base` while online.
- All of this is checked before any screen-capture backend, portal dialog or microphone is opened. `glide run --offline` applies the same rules to healing.

What it doesn't cover: `glide mcp` (the MCP client receives the screenshots and chooses its own model; Glide prints a note when the preset is set); other software on your machine; the one-time `glide voice download-model`, which is explicitly online; an Ollama you've configured to forward requests to the cloud. Ollama on another machine on your LAN isn't "offline"; use an SSH tunnel (`ssh -L 11434:localhost:11434 host`) so it's reachable on localhost.

Setup: install [Ollama](https://ollama.com) and `ollama pull qwen2.5vl:7b`.

### Recommended local vision models (Ollama)

Grounding quality (how accurately a model points at things on screen) varies a lot, so try a `--dry-run` first. All of these use the OpenAI-compatible endpoint `http://localhost:11434/v1`.

| Model | Size (q4) | RAM/VRAM guide | Notes |
|---|---|---|---|
| `qwen2.5vl:7b` (default) | ~6 GB | 8 GB+ GPU or 16 GB RAM | Trained for absolute pixel grounding; best default |
| `qwen2.5vl:3b` | ~3 GB | 8 GB RAM | Low-end machines; weaker on dense UIs |
| `qwen3-vl:8b` (if in your Ollama version) | ~6 GB | as 7b | Newer Qwen VL; verify grounding with `--dry-run` |
| `gemma3:12b` / `gemma3:4b` | ~8 / ~3 GB | 16 / 8 GB | Good reading of screen text, looser click coordinates |
| `llama3.2-vision:11b` | ~8 GB | 16 GB | Works; coordinate accuracy lower than Qwen-VL |

Tip: these sizes assume a GPU. On a CPU-only laptop a 7B vision model can take **several minutes per step** (measured: over 10 minutes on an integrated-graphics AMD laptop), which exceeds Glide's 300 s per-request timeout. Use `qwen2.5vl:3b`, or a cloud model, on machines without a dedicated GPU.

## Roadmap

| Version | Feature | Status |
|---|---|---|
| v0.1 | Screen capture, mouse and keyboard, CLI, CI on 3 OSes | ✅ released |
| v0.2 | 🧠 **AI agent loop** (`glide do "..."`), any model, safety confirmations, native Wayland | 🚧 agent loop done; native Wayland implemented, verification pending |
| v0.3 | 🔌 MCP server for Claude Code, Codex and Cursor | ✅ implemented (main branch); verification on real clients pending |
| v0.4 | 🔁 **Skills**: record a task once, replay it without the model, self-repair | ✅ implemented (main branch); real-hardware verification pending |
| v0.5 | 🎯 Accessibility-tree targeting, desktop app | 🚧 a11y targeting implemented for Linux X11/Windows, unverified on real desktops; desktop app (`glide gui`) and `glide setup` implemented, real-hardware verification pending; Wayland/macOS a11y pending |
| v0.6 | 🎙️ Voice commands and a fully offline mode | ✅ implemented (main branch); real-hardware voice verification pending |
| v1.0 | 📦 Installers, docs site, community skill library | 🚧 release workflow, installers and docs site in place (no binaries until the next tagged release); skill library planned |

## Contributing

Contributions are very welcome, especially platform testing (Windows, macOS, Wayland), model providers and example skills.
See [CONTRIBUTING.md](CONTRIBUTING.md) and the [Code of Conduct](CODE_OF_CONDUCT.md); report security issues privately as described in [SECURITY.md](SECURITY.md). The full design is in [`docs/superpowers/specs`](docs/superpowers/specs).

If Glide looks useful, **please ⭐ star the repo**. It helps more people find the project.

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.

<sub>Keywords: AI agent, computer use, desktop automation, autonomous agent, LLM agent, AI assistant, RPA, Rust, MCP,
Model Context Protocol, Ollama, local LLM, DeepSeek, Claude, GPT, Gemini, open-source Skydive alternative.</sub>
