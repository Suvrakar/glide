# MCP: Claude Code, Codex, Cursor

`glide mcp` runs an [MCP](https://modelcontextprotocol.io) server on stdio that exposes `screenshot`, `click`, `type_text`, `key`, `scroll`, `drag`, `wait`, `run_skill` (replay a saved [skill](skills.md)) and `a11y_tree` (the focused window's controls, where the accessibility tree is available; `--no-a11y` turns it off). Any MCP client can then drive your desktop through Glide.

> Verification on real clients is still pending. Please report what works and what doesn't.

## Setup

**Claude Code:**

```bash
claude mcp add glide -- glide mcp
```

**Cursor** and other clients that use the `mcpServers` JSON format:

```json
{"mcpServers": {"glide": {"command": "glide", "args": ["mcp"]}}}
```

**Codex** (`~/.codex/config.toml`):

```toml
[mcp_servers.glide]
command = "glide"
args = ["mcp"]
tool_timeout_sec = 300   # leave time to answer confirmation dialogs
```

On Linux, install zenity for confirmation dialogs: `sudo apt install zenity`. Without it, risky steps are denied (kdialog is not used because it can't default to No).

## Safety

- Risky steps show a desktop dialog that only you can answer. It shows the exact action first and the client's description last, in «quotes». An unanswered dialog closes after 120 s and the step is denied. Actions too long to show in full (e.g. a long `type_text`) are denied; split them into smaller steps.
- The `intent` text comes from the MCP client and is self-reported. Glide's risk heuristic looks at it, so a malicious or careless client can describe a risky step innocently, and steps that don't match the heuristic run without a dialog (up to the action cap). Only connect clients you trust, and keep `--max-actions` low.
- After 3 declined or denied steps in a row, Glide refuses every further action until you restart `glide mcp`. There are also at most 50 confirmation dialogs per session.
- If the client cancels a call (MCP `notifications/cancelled`) before Glide starts it, the call returns "cancelled by client" and the step is skipped: no dialog, no input. A step already showing its dialog or being performed is not interrupted. When the client disconnects, `glide mcp` exits and any still-queued steps are never run.
- There is a per-session action cap (`--max-actions`, default 200).
- Every action is written to the audit log (path printed on stderr at start; Glide warns if it can't create one).
- `run_skill` only reads skill files (`.yaml`/`.yml`) inside the glide skills directory (`~/.config/glide/skills` on Linux) or the directory `glide mcp` was started in; `..` and symlinks that lead outside are refused. Over MCP there is no healing: a step whose target isn't found fails. Each step counts toward `--max-actions` and gets the same dialogs, element-under-point check, decline lockout and audit log as a single tool call. Path confinement is defense-in-depth, not a sandbox: if the server's working directory is `$HOME`, every `.yaml` file in your home directory is readable as a skill. Skill steps run over MCP are audited as `[mcp] skill step: ...`, and their dialogs read "skill step (from skill file)" rather than "requested by MCP client".

## Options

- `glide --dry-run mcp` records inputs without performing them. Screenshots are still real (on Wayland this shows a screen-share prompt), and confirmation dialogs are still shown.
- `--max-side` sets the default screenshot size when the client doesn't choose one.
- `--max-actions` sets the per-session action cap.

See [Safety & threat model](safety.md) for the full picture.
