# Glide

**Let any AI model use your computer.** Glide is an open-source desktop agent ("computer use") written in Rust. It looks at your screen, asks a model what to do next, checks the step against a safety heuristic, and clicks and types for you.

- **Any model:** OpenAI-compatible APIs (OpenAI, DeepSeek, OpenRouter, vLLM, LM Studio), Anthropic Claude, Google Gemini, and Ollama for fully local use.
- **MCP server:** let Claude Code, Codex, Cursor or any MCP client drive your desktop through Glide (`glide mcp`).
- **Safety guardrails:** confirmations for risky steps that the model can't answer for you, Ctrl+C to stop, a step limit and an audit log. The heuristic is not a guarantee; read [Safety & threat model](safety.md).
- **Native and small:** a single Rust binary, no Electron, no Chromium.
- **Cross-platform:** Linux (X11 and, via the desktop portal, Wayland), Windows and macOS.

## Status

Glide is being built in the open. `glide do "..."` works on Windows, macOS and Linux X11. Native Wayland support (via the xdg-desktop-portal) is implemented but not yet verified on real hardware. The MCP server is implemented; verification on real clients is pending. Recording and replaying tasks as [skills](skills.md) is implemented (real-hardware verification pending), and accessibility-tree targeting is implemented for Linux X11 and Windows but unverified on real desktops.

| Version | Feature | Status |
|---|---|---|
| v0.1 | Screen capture, mouse and keyboard, CLI, CI on 3 OSes | released |
| v0.2 | AI agent loop (`glide do`), any model, safety confirmations, native Wayland | agent loop done; Wayland verification pending |
| v0.3 | MCP server for Claude Code, Codex and Cursor | implemented; real-client verification pending |
| v0.4 | Skills: record once, replay without the model, self-repair | implemented; real-hardware verification pending |
| v0.5 | Accessibility-tree targeting, native overlay UI | a11y targeting implemented for Linux X11/Windows, unverified; Wayland, macOS and overlay UI pending |
| v0.6 | Voice commands and a fully offline mode | planned |
| v1.0 | Installers, docs site, community skill library | installers and docs in progress |

Glide is dual-licensed under [MIT](https://github.com/Suvrakar/glide/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/Suvrakar/glide/blob/main/LICENSE-APACHE). Source: <https://github.com/Suvrakar/glide>.
