# Desktop app & setup

## `glide setup`

```bash
glide setup                      # writes GLIDE_CONFIG or <config dir>/glide/config.toml
glide setup --config ./my.toml
```

The wizard asks for:

1. **Provider:** Google Gemini (free tier; get a key at <https://aistudio.google.com/apikey>), xAI Grok, Anthropic Claude, OpenAI or any OpenAI-compatible API, or local Ollama.
2. **Model:** defaults are `gemini-3-flash-preview`, `grok-4`, `claude-opus-5-5`, `gpt-4.1-mini` and `qwen2.5vl:7b`; OpenAI-compatible APIs ask for a base URL. Without a GPU, use `qwen2.5vl:3b` or a cloud model.
3. **API key**, read without echo and never printed. Enter keeps the key already saved for that provider (for Claude, Enter falls back to `ant auth login` / `ANTHROPIC_API_KEY`).

It then sends one short **text-only** request (no screenshot) to check the model and key. On failure it asks whether to save anyway.

Only `[model]` and that provider's `[keys]` entry change; comments and other sections are kept and the file is written owner-only (mode 0600 on Unix, atomic replace). Keys are stored per provider in `[keys]` (`gemini`, `xai`, `anthropic`, `openai`), so switching provider keeps them, and each is only sent to its own provider's endpoint. A key for another URL (e.g. DeepSeek) lives in `[model] api_key` and is removed if you switch provider or base URL, so it is never sent to a different service. `preset = "offline"` is removed when you choose a cloud provider. `glide setup` refuses to run without an interactive terminal. `GLIDE_API_KEY` in the environment still overrides the saved key.

## `glide gui`

```bash
glide gui
```

### Do a task

Type the task, check the provider/model line, and press **Go**. **Dry run** is on when the app opens: nothing is clicked or typed, but screenshots still go to the model (and unless you tick **Limit steps** and pick a number, default 15, a dry run takes 1 step, like `glide --dry-run do`, and a real run uses Settings → Max steps; the text next to the box says which). Untick it for a real run. A hint under **Go** explains that risky steps stop and ask with Allow / Deny while safe steps run without asking; when a run ends without any question, the summary says "No step needed your approval." **Stop** ends the run after the current step.

**🎤 Voice input** (builds with `--features voice`): click 🎤 next to the task box to start recording (the microphone opens only now; "● Recording… click to stop" is shown), click again to stop (it also stops at `[voice] max_seconds`, default 30 s, or on silence with `auto_stop`). "Transcribing…" runs whisper locally; the cleaned text is then put into the task box, replacing it if empty or appended on a new line. It never runs anything: review or edit the text and press **Go**. **Cancel** discards the audio; audio stays in memory and is dropped right after transcription. Errors (no microphone, model not installed, no audio, heard nothing) are shown under the box. The button is disabled during runs, and greyed out with a tooltip in builds without voice. See [Voice](voice-offline.md).

Each step shows the model's thought, the action (JSON) and the decision and result; all model text is sanitized. Next to the list is the latest screenshot the AI decided a click on, with the target point marked in red. This works on Wayland too (it is drawn in the app, not on the screen).

### Confirming risky steps

Risky steps (sending, deleting, paying, Enter, closing apps, ...) pause the run and bring the window back:

- the reason and the action come first; text written by the model or the skill file, and element names reported by the app, come last, in a box marked untrusted;
- **Deny is the default.** Enter and Escape deny. Keyboard keys never press Allow; Allow needs a mouse click, and is disabled for the first 0.6 s so a stray double-click can't hit it;
- there is no "allow all" and nothing is ever allowed automatically;
- pressing **Stop**, closing the window, or the run ending while a question is open counts as Deny.

### Skills

The Skills tab lists `*.yaml` / `*.yml` files in `<config dir>/glide/skills` (e.g. `~/.config/glide/skills`) and `./skills/examples`. Pick one, fill in its parameters (empty = the parameter's default) and press **Go**. Replays use the existing replayer: the same policy, confirmations (in the app), healing with your configured model, and audit log as `glide run`.

### Settings

A list of providers (Google Gemini, xAI Grok, Anthropic Claude, OpenAI, Local Ollama). Each row has a masked key field (leave empty to keep the saved key; **Remove** clears it), a **Test** button that sends one short text request to that provider only, with that provider's key and default model (or your model for the chosen one), and a link to get a key. The radio button picks the provider runs use; below the list are its model and, for OpenAI-compatible and Ollama, the base URL. Also accessibility tree on/off (`[gui] a11y`) and max steps (`[safety] max_steps`). **Save** uses the same writer as `glide setup` (0600, comments kept). Below the form, **Voice input** shows the `[voice]` model and whether it's installed, with the command to install it (`glide voice download-model base`); the app itself never downloads.

### Glide stays out of its own way

- **Locked during runs.** While a run is active, everything except **Stop** is disabled (tabs, task box, Skills, Settings). If the AI ever sees or clicks Glide's window, nothing happens.
- **Windows, macOS, X11.** Before the first screenshot, Glide minimizes its window and waits until the system reports it minimized. If it is still visible after 1 s, the run stops with "Glide couldn't hide its window; stopping so the AI doesn't act on it". For a risky step the window is restored without taking keyboard focus and asks for attention in the taskbar; after your answer it minimizes again (and waits for that) before the step runs or the next screenshot is taken. It is restored when the run ends.
- **Wayland** (`WAYLAND_DISPLAY` set or `XDG_SESSION_TYPE=wayland`). Apps can't learn whether they are minimized, so Glide doesn't minimize at all and relies on the lock. When a question is waiting, the dock asks for attention and a desktop notification ("Glide needs your approval", fixed text, never model text) is sent over D-Bus; if notifications aren't available nothing else changes.
- **Keyboard focus after an answer.** Clicking Allow or Deny moves focus. The step you allowed runs as shown. After that, key presses and typing with no point target are refused and the model is told "Focus may have changed; click the field or window you want first." until a click (or another action aimed at a point) runs. After a Deny this applies straight away.
- The task sent to the model also says *"The Glide window is not part of the task."* In a dry run the window is not minimized, so the model may see it.
- `glide gui` ignores the command-line model flags: runs always use the config file (Settings tab). Closing the window stops the run and waits up to 5 s for the current step to finish, so held keys and buttons are released.
- **Windows:** starting `glide gui` from Explorer or a shortcut also opens a console window (glide is a console program); leave it open while the app runs.

### Audit log

Every run started from the app is recorded in the same audit log as `glide do` (the path is shown above the steps).

### Building

The app is in the default build (`cargo install glide-agent`; leave it out with `--no-default-features`). It uses egui/eframe 0.35 with the OpenGL (glow) renderer and needs no extra build packages beyond the list in [Install](install.md). At run time it loads EGL/OpenGL, Wayland or X11 and xkbcommon, which every Linux desktop has. There is no tray icon and no GTK dependency.
