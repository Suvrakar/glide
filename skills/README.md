# Glide skills

A skill is a task saved as one YAML file that `glide run` replays without a model.
See the [README](../README.md#skills-teach-once-replay-forever) for how to teach and run skills.

## Examples

The files in [`examples/`](examples) are written by hand and use only `key`, `type` and
`wait` steps, so they work on any screen size and need no screenshots:

| File | What it does | Params |
|---|---|---|
| [`new-text-note.yaml`](examples/new-text-note.yaml) | Ctrl+N in the focused editor, then types a title | `title` (default `Untitled`) |
| [`find-in-page.yaml`](examples/find-in-page.yaml) | Opens the find bar (Ctrl+F) and types a search | `query` (required) |
| [`copy-all-text.yaml`](examples/copy-all-text.yaml) | Selects all text in the focused field and copies it | none |

```bash
glide --dry-run run skills/examples/new-text-note.yaml --param title="Groceries"   # show the actions
glide run skills/examples/find-in-page.yaml --param query="glide"
```

Shortcuts are the Linux/Windows ones (Ctrl). On macOS change `ctrl` to `cmd`.

## Format

```yaml
version: 1
name: new-text-note                 # 1-100 characters
description: What the skill does    # optional
params:                             # optional; used as {{name}} in intents and typed text
  title: { description: "Note title", default: "Untitled" }
steps:
  - intent: "Create a new document"           # shown in confirmations and the audit log
    action: { type: key, combo: "ctrl+n" }
  - intent: "Wait for the new document"
    action: { type: wait, ms: 500 }
  - intent: "Type the title"
    action: { type: type, text: "{{title}}" }
```

Actions use the same JSON/YAML form as `glide --dry-run`: `click`, `type`, `key`, `scroll`,
`drag`, `wait`. Steps recorded with `glide record` or `glide do --save` also carry a
`target` (a small inline grayscale PNG of what was clicked) so replay can find it again
after the window moves. Don't write targets by hand.

## Contributing a skill

- Keep it portable: prefer keyboard shortcuts to clicks, and use params for anything personal.
- Never include passwords, tokens or personal data. Typed text is stored verbatim.
- Name the file after the skill (`name: foo` in `foo.yaml`). `cargo test` checks every
  example loads, validates and uses only key, type and wait steps.
- A skill file is untrusted input: risky steps (Enter, "send", "delete", ...) still ask
  for confirmation when replayed.
