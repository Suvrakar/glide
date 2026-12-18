<div align="center">

# Glide

**Open-source desktop agent. Any model. Teach once, replay forever.**

Linux · Windows · macOS · Rust · No Electron · MIT/Apache-2.0

</div>

> ⚠️ Early development (v0.1). Today Glide offers screen capture and input
> primitives. The AI agent loop arrives in v0.2. See the [roadmap](#roadmap).

## Install (from source)

Requires Rust 1.89 or newer (MSRV).

**Linux build dependencies:**

```bash
sudo apt-get install -y pkg-config libxcb1-dev libxrandr-dev libdbus-1-dev libpipewire-0.3-dev libwayland-dev libegl-dev libgbm-dev libxdo-dev clang
```

```bash
cargo install --locked --git https://github.com/suvrakar/glide glide-agent
```

Linux: v0.1 requires an X11 session. Native Wayland (GNOME/KDE default) capture and input are planned before v0.2.

## Usage

```bash
glide shot -o screen.png --max-side 1280   # screenshot
glide click 640 360 --double               # double-click
glide type "hello world"
glide key ctrl+s
glide scroll -- -5                         # scroll up
glide --dry-run key cmd+shift+4            # print the action as JSON, don't run it
```

## Roadmap

| Version | Feature |
|---|---|
| v0.1 ✅ | Capture + input primitives, CLI |
| v0.2 | AI agent loop: OpenAI-compatible, Anthropic, Gemini, Ollama; safety confirmations |
| v0.3 | MCP server for Claude Code / Codex / Cursor |
| v0.4 | **Skills**: record a task once, replay it without the model |
| v0.5 | Accessibility-tree grounding, native overlay UI |
| v0.6 | Voice + fully offline mode |
| v1.0 | Installers, docs site, community skills |

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
