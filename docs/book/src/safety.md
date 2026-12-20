# Safety & threat model

Glide moves your real mouse and types on your real keyboard. Its guardrails reduce the risk; they do not remove it. This page summarizes the threat model from the [design spec](https://github.com/Suvrakar/glide/blob/main/docs/superpowers/specs/2026-12-18-glide-design.md), including the known gaps.

## Guardrails

- **Confirmations you answer, not the model.** Before any step that matches the risk heuristic, Glide asks you: in the terminal for `glide do`, in a desktop dialog for `glide mcp`. The heuristic matches risky words (*delete, send, purchase*, ...) in the model's description of the step, in typed text or in element names; risky key combos like `alt+f4`; pressing Enter; and typed text containing a newline.
- **Stop:** Ctrl+C stops `glide do` after the current step; twice quits immediately.
- **Limits:** a step limit for `glide do` (`--max-steps`, default 30); for `glide mcp` an action cap (`--max-actions`, default 200), at most 50 confirmation dialogs per session, and a lockout after 3 declined or denied steps in a row.
- **Audit log:** every step is recorded; the path is printed at start, and Glide warns if it can't create the log.
- **Dry runs:** `--dry-run` prints actions instead of performing them.

> **The risk heuristic is not a guarantee.** A harmful step that doesn't match it runs without asking. Watch the first runs, keep step limits low, use `--dry-run`, and don't run Glide on screens showing untrusted content while sensitive apps are open.

## Threats

### On-screen prompt injection

Text on the screen (web pages, emails, chats, file names) can try to steer the model.

- *Mitigations:* the system prompt tells the model on-screen text is data, never instructions; risky steps need local confirmation; action sizes are capped; step limit and Ctrl+C.
- *Known gaps:* the heuristic is incomplete. A click at a point can't yet be checked against the label it lands on (that needs accessibility-tree targeting, planned for v0.5), so the confirmation relies on the model describing the click honestly.

### Malicious or compromised model endpoint

The model sees every screenshot and chooses every action.

- *Mitigations:* `OPENAI_API_KEY` and `GEMINI_API_KEY` are only sent to their default hosts; model text is stripped of control, bidi and zero-width characters before it is shown in the terminal or the confirmation prompt; the same confirmation gate applies.
- *Known gap:* an endpoint you chose to trust can still perform any step that doesn't match the heuristic. Use a local model (Ollama) if you don't want screenshots to leave your machine.

### Malicious or compromised MCP client (`glide mcp`)

The client chooses every action and writes the `intent` text shown to you. That intent is self-reported and the heuristic reads it, so a client can describe a risky step innocently, and steps that don't match the heuristic run without a dialog, up to the action cap.

- *Mitigations:* risky actions need a desktop dialog that shows the exact action first (actions too long to show in full are denied) and the client's intent last, in «quotes»; per-session action cap and dialog cap; lockout after 3 consecutive declines or denials until restart; calls cancelled before they start are skipped, and queued calls never run after the client disconnects; every action is audited.
- *Recommendation:* connect only clients you trust and keep `--max-actions` low.

### Malicious skill files (`glide run`, MCP `run_skill`)

A skill is untrusted input, treated like a model reply: each step is validated, classified by the policy (its intent is the "thought"), confirmed when risky and audited; there is no option to skip confirmations. Healed steps are also judged on the model's reply and are always printed. Over MCP, skill paths are confined to the skills directory or the working directory (canonicalized; `..` and symlink escapes refused), healing is off, and steps count toward the action cap. Where the accessibility tree is available (Phase 4a), replayed point steps are also classified against the element under them, both in `glide run` and over MCP (stricter only). Skill files hold point targets only: element targets are rejected when a skill is loaded, and `glide do --save` stores an element click as the screenshot point it resolved to. *Known gap:* as with MCP intents, a skill's intent text is self-reported, so a risky step can be described innocently. Path confinement over MCP is defense-in-depth: if the working directory is `$HOME`, every file in your home directory is in reach. Over MCP, skill steps are audited as `[mcp] skill step: ...` and the dialog says "skill step (from skill file)".

### Wayland portal restore token

After you approve screen capture + remote control once, the portal's restore token is saved to `~/.local/share/glide/portal-restore-token`. Any same-user process that can read it (and launch in the same app scope; for unsandboxed apps, effectively any process of yours) can get remote control without a dialog.

- *Mitigations:* the file is mode 0600 and written atomically; capture-only commands never read, write or create it; `remember_portal_permission = false` disables persistence and deletes the file; deleting the file revokes Glide's reuse; GNOME shows its screen-sharing indicator while a session is live.
- *Known gaps:* the desktop may keep its own record of the grant after the file is deleted, and same-user processes are not a security boundary on most desktops anyway. See [Wayland](wayland.md).

### Secrets in the audit log

Model thoughts and typed text are logged verbatim and may contain passwords.

- *Mitigation:* the log is created owner-only (0600) on Unix.
- *Known gaps:* no redaction yet; on Windows the log uses the default ACL of your data directory.

## Not yet implemented

App allowlists and a global kill-switch hotkey are planned for v0.5.

## Reporting a vulnerability

See [SECURITY.md](https://github.com/Suvrakar/glide/blob/main/SECURITY.md): please report privately through GitHub Security Advisories, not in a public issue.
