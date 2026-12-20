# Providers & config

## Providers

```bash
# 100% local with Ollama (default): needs a vision model
ollama pull qwen2.5vl:7b
glide do "open the calculator and compute 12*34"

# Claude (default model claude-opus-5-5); sign in with `ant auth login` or set ANTHROPIC_API_KEY
glide do "..." --provider anthropic

# OpenAI (OPENAI_API_KEY is only sent to api.openai.com)
OPENAI_API_KEY=... glide do "..." --provider openai --model <vision-model>

# Any other OpenAI-compatible API: DeepSeek, OpenRouter, vLLM, LM Studio
# (use any placeholder key for local servers)
GLIDE_API_KEY=... glide do "..." --provider openai --base-url https://api.deepseek.com/v1 --model <model>

# Gemini (GEMINI_API_KEY is only sent to the default Gemini endpoint)
GEMINI_API_KEY=... glide do "..." --provider gemini --model <gemini-model>
```

Gemini points most accurately in its native coordinates (0–1000, normalized to the screenshot), so Glide asks Gemini for those and converts them to pixels automatically; other providers are asked for pixels. Nothing to configure.

### API keys

`GLIDE_API_KEY` is a key for whichever provider you chose. Precedence:

1. `GLIDE_API_KEY`
2. `api_key` in the config file
3. the provider's own variable (`OPENAI_API_KEY`, `GEMINI_API_KEY`, `ANTHROPIC_API_KEY`)

`OPENAI_API_KEY` and `GEMINI_API_KEY` are only sent to their providers' default endpoints, so pointing `--base-url` at another server does not leak them. Use `GLIDE_API_KEY` for other servers.

### Privacy

With a cloud provider, each step's screenshot is sent to that provider. Use Ollama to keep everything local.

## Config file

Optional, at `~/.config/glide/config.toml` on Linux, `~/Library/Application Support/dev.glide.glide/config.toml` on macOS and `%APPDATA%\glide\glide\config\config.toml` on Windows. Command-line flags override it; `glide do --help` lists them.

```toml
[model]
provider = "anthropic"   # ollama | openai | anthropic | gemini
# model = "claude-opus-5-5"
# base_url = "..."
# api_key = "..."

[safety]
max_steps = 30
# remember_portal_permission = true   # Wayland: false = ask for remote control every run, delete the saved token
# confirm_words = ["delete", "send", "purchase"]   # REPLACES the built-in list; keep the defaults you want

[gui]
# a11y = true            # desktop app: read the accessibility tree during runs
```

The easiest way to write `[model]` is `glide setup` (or the Settings tab of `glide gui`): it tests the key with one short text request and saves the file owner-only (0600), keeping your comments and other sections. See [Desktop app & setup](desktop-app.md).

## Environment variables

| Variable | Meaning |
|---|---|
| `GLIDE_API_KEY` | API key for the selected provider (highest precedence) |
| `OPENAI_API_KEY`, `GEMINI_API_KEY`, `ANTHROPIC_API_KEY` | provider keys |
| `GLIDE_BACKEND` | Linux only: `x11` or `portal` to force a capture/input backend (see [Wayland](wayland.md)) |
