# Skills: teach once, replay forever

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

Examples you can try are in [`skills/examples`](https://github.com/Suvrakar/glide/tree/main/skills/examples) (key, type and wait steps only, so they work on any screen). Claude Code, Codex and Cursor can run skills too, through the MCP `run_skill` tool (see [MCP](mcp.md)).

Safety:
- A skill file is **untrusted input**, like a model's reply: every step goes through the same checks, risky steps still ask you, and there is no flag to skip confirmations. Only run skills you have read.
- Recordings and saved runs keep **typed text verbatim**. Don't type passwords while teaching, and review a file before sharing it. Saved skill files are owner-only.
- Where the accessibility tree is available, every replayed click/scroll/drag is also checked against the element under it, like `glide do` and MCP clicks (this only ever adds confirmations; `--no-a11y` turns it off). Skills store points only: when `glide do --save` clicked an element by name, the skill keeps the point it resolved to.
- Every replayed step is written to the audit log, tagged `[skill]` (`[mcp] skill step` when run through MCP `run_skill`).

> **Status:** implemented on the main branch; real-hardware verification is pending. Please report what works and what doesn't.

See [Safety & threat model](safety.md) for how skill files are treated as untrusted input.
