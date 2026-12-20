# Quickstart: `glide do`

`glide do "<task>"` runs the agent loop: take a screenshot, ask the model for the next step, check it against the safety heuristic (asking you if it looks risky), perform it, repeat until the model says it's done or the step limit is hit.

## 1. Pick a model

The quickest way: run `glide setup`, which asks for the provider, model and (hidden) API key, tests them and saves them. Prefer a window? `glide gui` (see [Desktop app & setup](desktop-app.md)).

The default provider is Ollama, which keeps everything on your machine. It needs a vision model:

```bash
ollama pull qwen2.5vl:7b
glide do "open the calculator and compute 12*34"
```

Or use a cloud provider (see [Providers & config](providers.md)):

```bash
glide do "rename the files on the desktop to lowercase" --provider anthropic
```

With a cloud provider, every step's screenshot is sent to that provider.

## 2. Try a dry run first

```bash
glide --dry-run do "..."
```

This shows the first step the model would take. The screenshot is still taken and sent to the model, but nothing is clicked or typed.

## 3. Run it and watch

- When a step matches the risk heuristic (risky words such as *delete*, *send*, *purchase*; risky key combos like `alt+f4`; pressing Enter; typed text with a newline), Glide asks you in the terminal before doing it.
- **Ctrl+C** stops after the current step; press it twice to quit immediately.
- `--max-steps` limits the number of steps (default 30).
- The audit log path is printed at start. Every step is recorded there.

Keep your first runs short, watch them, and read [Safety & threat model](safety.md) before running Glide on screens that show untrusted content.

## Low-level commands

The same actions the agent uses are available directly:

```bash
glide shot -o screen.png --max-side 1280   # screenshot of the primary monitor
glide click 640 360 --double               # double-click at x=640, y=360
glide type "hello world"                   # type text
glide key ctrl+s                           # key combos: ctrl, shift, alt, cmd/meta, f1-f12, enter, ...
glide scroll -- -5                         # scroll up
glide --dry-run key cmd+shift+4            # print the action as JSON instead of running it
```

Every command is a typed `Action` with a stable JSON form, shared by `glide do`, `glide mcp` and recorded skills.
