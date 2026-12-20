# Changelog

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
