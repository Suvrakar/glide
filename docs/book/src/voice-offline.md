# Voice & offline mode

## Voice (local speech-to-text)

`glide listen` lets you speak a task instead of typing it. Speech is transcribed **on your machine** with [whisper.cpp](https://github.com/ggml-org/whisper.cpp); audio is never saved or sent anywhere.

Voice is an opt-in build feature, because whisper.cpp is C++:

```bash
cargo install glide-agent --features voice
```

You need cmake, a C++ compiler and libclang; on Linux also `libasound2-dev` (`sudo apt install cmake libasound2-dev clang`). CI builds and tests voice on Linux; macOS and Windows should build but aren't tested in CI yet. Without the feature, `glide listen` tells you how to reinstall.

Download a speech model once. This is the only Glide command that downloads, and the file is checked against a pinned SHA-256:

```bash
glide voice download-model base
glide voice list          # installed / not installed / corrupt, plus leftover .part files
```

| Model | Download | Notes |
|---|---|---|
| `tiny` | 32 MB | fastest, least accurate |
| `base` (default) | 60 MB | good default on a laptop CPU |
| `small` | 190 MB | more accurate, slower |

`tiny.en`, `base.en` and `small.en` are English-only and slightly more accurate for English. Models are verified again every time they're loaded.

Use it:

```bash
glide listen              # Enter, speak, Enter; then review
glide --dry-run listen    # plan the first step without sending input
glide voice transcribe note.wav
glide voice devices       # then: glide listen --device <part of the name>
```

Other flags: `--voice-model`, `--language en` (or `auto`), `--max-seconds 1-300`, `--auto-stop` (also stop after 1.5 s of silence), plus every `glide do` model flag (`--provider`, `--model`, `--base-url`, `--max-steps`, `--offline`, …). The `[voice]` config section sets defaults.

### In the desktop app (🎤)

In `glide gui` (a voice build), the **Do a task** tab has a 🎤 button next to the task box:

1. Click 🎤: the microphone opens and "● Recording… click to stop" is shown.
2. Click again to stop (or it stops at `[voice] max_seconds`, default 30 s, or on silence with `auto_stop = true`). **Cancel** discards the recording.
3. "Transcribing…": whisper runs locally with the `[voice]` model; the audio is dropped right after.
4. The cleaned transcript is put **into the task box** (replacing it if empty, otherwise on a new line). Nothing runs: read or edit it, then press **Go** as usual. All the usual confirmations apply.

If the model isn't installed the app says "Voice model not installed: run `glide voice download-model base` (or open Settings)"; the Settings tab shows the model and whether it's installed. The app never downloads anything. The button is disabled while a run is active, and greyed out (with a tooltip) in builds without `--features voice`.

### What happens to what you say

1. The microphone opens only after you press Enter; `● recording` is shown while it's open.
2. The audio is transcribed locally, then dropped. It's never written to disk.
3. Glide shows `Heard: "..."` and asks `Run this task? [y]es / [e]dit / [N]o`. Only `y` runs it. `e` lets you type the task (shown again as `Task: "..."` and asked again). Pressing Enter, anything else, or end of input means no.
4. On Linux and macOS, anything typed before a question appears is discarded (on Windows, finish or clear any half-typed line first), so type-ahead can't answer it. There is no `--yes`, and `glide listen` refuses to run without an interactive terminal.
5. The task then runs exactly like `glide do`: same risky-step confirmations, step limit and audit log. The audit log records only the confirmed text (`[voice] task: ...`).

A transcript is untrusted input, just like a typed task: speech can be misheard, and audio playing nearby can be picked up. Read it before you answer `y`.

Microphone permissions: macOS asks the first time (for your terminal app). Windows: Settings → Privacy & security → Microphone → "Let desktop apps access your microphone". Linux: PipeWire and PulseAudio work through their ALSA plugins.

## Offline mode

```bash
glide do --offline "open the calculator"
glide listen --offline
glide run skill.yaml --offline
```

or in `config.toml`:

```toml
[model]
preset = "offline"
```

Offline mode guarantees:

- The only model allowed is Ollama at a loopback address (`localhost`, `127.0.0.0/8`, `[::1]`). A cloud provider or any other address (a LAN IP, `0.0.0.0`, `localhost.evil.com`, `http://localhost@evil.com`) is an error; your settings are never silently rewritten.
- The model's HTTP client ignores `HTTP_PROXY`/`HTTPS_PROXY`/`ALL_PROXY`, never follows redirects, and resolves `localhost` to 127.0.0.1 and ::1 without a DNS lookup.
- Speech-to-text is local. `glide listen --offline` never downloads: a missing model is an error telling you to run `glide voice download-model base` while online. With the preset set, `glide voice download-model` itself refuses unless you pass `--allow-online`.
- All checks happen before any screen-capture backend, portal dialog or microphone is opened.

It doesn't cover:

- `glide mcp`: the MCP client receives the screenshots and picks its own model. Glide prints a note when the preset is set.
- Other software on your machine, or an Ollama you've configured to forward requests to the cloud.
- An Ollama on another machine on your LAN; use an SSH tunnel (`ssh -L 11434:localhost:11434 host`) so it's reachable on localhost.

Setup: install [Ollama](https://ollama.com) and run `ollama pull qwen2.5vl:7b`. See the README for a table of recommended local vision models; try a `--dry-run` first, because how accurately a model points at things on screen varies a lot.
