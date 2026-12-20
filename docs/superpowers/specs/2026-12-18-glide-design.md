# Glide — Design Spec

**Date:** 2026-12-18
**Status:** Approved
**License:** MIT OR Apache-2.0

## 1. Summary

Glide is an open-source, cross-platform (Linux, Windows, macOS) desktop agent written in Rust. Given a natural-language command, it observes the screen, decides on actions with any AI model (cloud or local), and drives the mouse and keyboard to complete the task.

Naming: the GitHub repo, binary, and brand are **Glide** (`glide` CLI). The crate name `glide` is taken on crates.io, so the published crate is **`glide-agent`**; internal crates use the `glide-*` prefix.

## 2. Differentiators

1. **Teach once, replay forever (Skills).** A user demonstrates a task once; Glide saves it as a human-readable YAML skill. Replays execute deterministically with zero model calls. The model is invoked only to *heal* a step whose target can no longer be found.
2. **Accessibility-tree grounding.** Glide reads the OS accessibility tree to target real UI elements (by role/name/path) instead of only guessing pixel coordinates from screenshots. Vision is the fallback, not the only mode.
3. **Fully offline mode.** Works end-to-end with Ollama (vision model) and local whisper.cpp speech-to-text. Nothing leaves the machine.
4. **Model-agnostic.** OpenAI-compatible APIs (OpenAI, DeepSeek, OpenRouter, vLLM, LM Studio), Anthropic, Gemini, Ollama.
5. **MCP-first.** Ships a stdio MCP server so Claude Code, Codex, Cursor, etc. can drive the desktop through Glide.
6. **Native and small.** No Electron/Chromium. Native egui overlay.

## 3. Architecture

Cargo workspace; each crate has one responsibility and a narrow public API.

| Crate | Responsibility | Key deps |
|---|---|---|
| `glide-core` | Shared types: `Action`, `Observation`, `Rect`, `Point`, `ElementRef`, errors | `serde`, `thiserror` |
| `glide-capture` | Screen/window capture → `Frame` (RGBA + metadata), PNG/JPEG encoding, downscaling | `xcap`, `image` |
| `glide-input` | Mouse move/click/drag/scroll, key press/combos, text typing | `enigo` |
| `glide-a11y` | Accessibility tree snapshot → `ElementTree`; element lookup by role/name/path | AT-SPI (`zbus` 6 directly; the `atspi` crate is on zbus 5), UIA (`uiautomation`), AX (not yet: no safe binding with element bounds) |
| `glide-models` | `trait ModelProvider` + implementations: openai-compat, anthropic, gemini, ollama | `reqwest`, `tokio` |
| `glide-agent` | Observe → plan → act → verify loop; prompt building; action parsing | above crates |
| `glide-skills` | Record demonstrations, YAML skill format, deterministic replay, self-healing | `serde_norway`, `rdev` (input hooks) |
| `glide-safety` | Policy engine (allow/deny/confirm), app allowlist, local Confirm UI hook, audit log (JSONL), kill switch | — |
| `glide-mcp` | stdio MCP server exposing tools: `screenshot`, `click`, `type_text`, `key`, `scroll`, `drag`, `wait`, `run_skill`, `a11y_tree` (planned: `do_task`) | `rmcp` |
| `glide-voice` | Push-to-talk capture + local STT | `cpal`, `whisper-rs` |
| `glide` (bin, crate `glide-agent`) | CLI (`clap`) and egui overlay app | `clap`, `eframe` |

### Core types (glide-core)

```rust
pub enum Action {
    Click { target: Target, button: MouseButton, count: u8 },
    Type { text: String },
    Key { combo: Vec<Key> },          // e.g. [Ctrl, S]
    Scroll { target: Option<Target>, dx: i32, dy: i32 },
    Drag { from: Target, to: Target },
    Wait { ms: u64 },
    Done { summary: String },
}
pub enum Target {
    Point(Point),                      // absolute screen pixels
    Element(ElementRef),               // a11y role + name + path
}
pub enum Risk { Safe, Confirm, Deny }
```

## 4. Data Flow

**Agent task (`glide do "..."`):**
1. `agent` captures a `Frame` (capture) and an `ElementTree` (a11y, if available).
2. Builds a prompt: task, history, downscaled screenshot, compact element list.
3. `ModelProvider::next_action` returns a JSON action → parsed into `Action`.
4. `safety` classifies the action → `Safe` executes; `Confirm` blocks on the local Confirm UI (the model or an MCP client cannot answer it); `Deny` covers invalid actions (bad click count, oversized wait/text/scroll, unknown keys). In practice these are rejected earlier, at parse time: the model is re-asked once with the error, and the run stops if the second reply is invalid too.
5. `input` executes; result and a new observation are appended to history.
6. Loop until `Done`, max-steps reached, timeout, or kill switch.
7. Every step is written to the audit log.

**Skill replay (`glide run skill.yaml`):** *(implemented in Phase 3 without a11y target matching; real-hardware verification pending. Since the Phase 4a merge, replayed point steps get the element-under-point policy check where the accessibility tree is available, but targets are still located by template only.)*
1. For each step, resolve the target: a11y element match first (Phase 4), then stored-image template match, then stored coordinates (only with `--allow-fallback`). A point step with no stored target counts as lost.
2. If resolution fails, call the model with the step intent + current screen to heal the step; optionally write the healed step back (`--update`).
3. Execute through the same `safety` → `input` path.

**Skill format (YAML):**
```yaml
name: export-invoice
description: Export current invoice as PDF
params: { filename: string }
steps:
  - intent: "Open File menu"
    action: click
    target: { role: menu, name: "File", fallback_point: [24, 12] }
  - intent: "Type filename"
    action: type
    text: "{{filename}}"
```

### Threat model (v0.2)

- **On-screen prompt injection.** Text on the screen (web pages, emails, chats, file names) can try to steer the model. Mitigations: the system prompt says on-screen text is data, never instructions; steps matching the risk heuristic (risky words in the thought, typed text or element names; risky key combos; Enter; typed newlines) need local confirmation; action sizes are capped; a step limit and Ctrl+C. Since Phase 4a, when the accessibility tree is available (AT-SPI on Linux, UI Automation on Windows), element targets are resolved from that step's snapshot and every click/scroll/drag point is matched to the element under it; the policy classifies the thought plus that element's full sanitized name (up to 1 KB) and up to two interactive ancestors' names *as the tree reports them* (not as the model names them), and the confirmation shows them labelled "as reported by the app". Element targets are disabled on Wayland and whenever the input driver has its own coordinate space (the portal) until verified: there the element list is not shown and element targets are rejected, while the element-under-point check stays (it can only add confirmations) with a "position may be inaccurate" caveat. The audit log records the resolved input-space action and the touched elements. Element names are untrusted app text: sanitized, truncated and labelled as data in prompts. Known gaps: the heuristic is not complete; where there is no accessibility tree (macOS for now, apps that expose none, canvas/game/remote-desktop UIs, a snapshot that failed, timed out or was truncated) a point click is still checked only against the model's description; an app can give an element a misleading name; on Wayland some toolkits report window-relative positions and the portal input space is not the global screen, so the element looked up under a point may be wrong there (this can only add or mislabel a confirmation, never remove one).
- **Malicious or compromised model endpoint.** It sees every screenshot and controls every action. Mitigations: provider env keys (`OPENAI_API_KEY`, `GEMINI_API_KEY`) are only sent to their default hosts; model text is stripped of control, bidi and zero-width characters before it is shown in the terminal or confirm prompt; the same confirmation gate applies. Known gap: an endpoint you chose to trust can still drive any step that doesn't match the heuristic.
- **Malicious or compromised MCP client** (`glide mcp`). The client chooses every action and writes the `intent` shown to the human; that intent is self-reported, and the risk heuristic reads it, so a client can describe a risky step innocently. Where the accessibility tree is available, point actions are also classified against the name of the element under them (fresh snapshot per action), which the client does not control; the same gaps as above apply. Actions that don't match the heuristic run without a dialog, up to the action cap. Mitigations: risky actions need a desktop dialog that shows the exact action first (actions too long to show in full are denied) and the client's intent last, quoted; a per-session action cap (`--max-actions`) and dialog cap (50); after 3 consecutive declines/denials all further actions are refused until restart; calls cancelled before the worker starts them are skipped and queued calls never run after the client disconnects; every action is audited. Recommendation: connect only trusted clients and keep `--max-actions` low.
- **Wayland portal restore token.** After the user approves screen capture + remote control once, the portal's restore token is saved to `<data dir>/glide/portal-restore-token` (`~/.local/share/glide/` on Linux). It grants remote control without a dialog to any same-user process that can read it and launch in the same app scope (for unsandboxed apps, effectively any process of that user). Mitigations: the file is 0600 and written atomically; capture-only commands (`glide shot`, dry runs) use a plain ScreenCast session that never reads, writes or creates a token; `[safety] remember_portal_permission = false` disables persistence and deletes the file; deleting the file revokes Glide's reuse (documented in the README); GNOME shows its screen-sharing indicator while a session is live. Known gaps: the desktop may keep its own record of the grant after the file is deleted, and same-user processes are not a security boundary on most desktops anyway.
- **Malicious skill files** (`glide run`, MCP `run_skill`). A skill is untrusted input, treated like a model reply: each step is validated, classified by the policy (its intent is the "thought"), confirmed when risky and audited; there is no option to skip confirmations. Healed steps are also judged on the model's reply and are always printed. Over MCP, skill paths are confined to the skills directory or the working directory (canonicalized; `..` and symlink escapes refused), healing is off, and steps count toward the action cap. Where the accessibility tree is available (Phase 4a), replayed point steps are also classified against the element under them, both in `glide run` and over MCP (stricter only). Skill files hold point targets only: element targets are rejected when a skill is loaded, and `glide do --save` stores an element click as the screenshot point it resolved to. Known gap: as with MCP intents, a skill's intent text is self-reported, so a risky step can be described innocently.
- **Voice transcripts** (`glide listen`). Speech can be misheard, or injected by audio playing nearby (a video, a call, another person). Mitigations: the transcript is treated as untrusted input like a typed task: whisper's non-speech tags, control, bidi and zero-width characters are removed and it is capped at 500 characters; it is always shown and runs only after an explicit `y` (an edited task is shown and confirmed again); lines typed before each prompt appeared are drained (and on Unix, unread terminal input is flushed); there is no `--yes` and no non-interactive mode; the task then gets the unchanged agent safety path (policy, local confirmation, step limit, audit), and the audit log records the confirmed text. Audio stays in memory and is never written or sent. Model files are pinned by URL (fixed Hugging Face commit) and SHA-256, downloaded only by `glide voice download-model` (HTTPS-only, redirects too), and verified again before every load; whisper.cpp only parses the exact verified bytes. Known gap: the user may confirm without reading.
- **Desktop app** (`glide gui`, Phase 4b). Risky steps are answered in an in-app modal (`GuiConfirmer`) that blocks the agent thread; only a primary-button pointer click on Allow (enabled after 0.6 s) allows. Enter/Escape deny, Enter/Escape/Space/Tab key events are dropped while the modal is open, AccessKit is not compiled in (no external "press" action), and Stop, closing the window, a dropped request or a late question all deny. The trusted part (policy reason, action, element under the point) is shown first and model/skill text last, labelled untrusted, all sanitized. Model and app-reported element names are both shown in the untrusted box. While a run is active every control except Stop is disabled, so the model seeing or clicking Glide's window has no effect. Where the platform reports minimized state (Windows, macOS, X11) the run waits until the window is minimized before using the screen (before the first screenshot and after each answer) and stops if it isn't minimized within 1 s; questions restore it without taking focus. On Wayland Glide doesn't minimize (no reliable state) and uses the lock plus a fixed-text desktop notification. After an answer, the allowed step runs; then target-less key/type actions are refused with feedback until a point action runs (focus may have moved). The task text says the Glide window is not part of the task. Known gaps: on Wayland the window stays visible to the model (locked); a dry run keeps the window visible; the allowed step itself is sent to whatever has focus after the answer; the API key typed in Settings lives in process memory until saved.
- **Offline mode** (`--offline`, `[model] preset = "offline"`). Guarantees: provider must be Ollama and the base URL a loopback host (`localhost`, `127.0.0.0/8`, `::1`, parsed with a real URL parser so userinfo and look-alike hosts are rejected); violations are errors, never rewritten; the model client ignores proxy environment variables, refuses redirects and pins `localhost` to 127.0.0.1 and ::1 without DNS; speech-to-text is local and nothing is downloaded; all checks run before any capture backend, portal dialog or microphone opens. Limits: it can't vouch for other software on the machine, for an Ollama configured to forward to the cloud, or for the explicitly online `glide voice download-model`.
- **Secrets in the audit log.** Thoughts and typed text are logged verbatim and may contain passwords. Mitigation: the log is created owner-only (0600) on Unix. Known gaps: no redaction, and Windows uses the default ACL of the user's data directory.

## 5. Error Handling

- Every action has a timeout and a bounded retry (default 1 retry).
- Model output that fails to parse gets one corrective reprompt, then the task aborts with a clear error.
- Global kill-switch hotkey (default `Ctrl+Alt+Esc`) stops all activity immediately.
- Max steps per task (default 50) and max cost/tokens per task (configurable).
- Errors are typed per crate (`thiserror`) and surfaced to the CLI with actionable messages.
- The audit log (`~/.local/share/glide/audit/*.jsonl` or the platform equivalent) records every observation summary, action, decision, and result.

## 6. Configuration

`~/.config/glide/config.toml` (platform equivalent via `directories`):
```toml
[model]
provider = "ollama"        # openai | anthropic | gemini | ollama
model = "qwen2.5-vl:7b"
base_url = "http://localhost:11434"
# api_key = "..."         # key precedence: GLIDE_API_KEY > api_key > provider env var;
#                          # OPENAI_API_KEY / GEMINI_API_KEY are only sent to their default endpoints
# preset = "offline"       # local loopback Ollama only; no proxies, no redirects (Phase 5)

[safety]
confirm_words = ["delete", "send", "purchase", "submit"]   # replaces the built-in list
allowed_apps = []          # empty = all
max_steps = 50

[voice]                    # glide listen (Phase 5)
model = "base"             # tiny | base | small | tiny.en | base.en | small.en
language = "auto"          # or a code such as en, de
max_seconds = 30           # 1-300
auto_stop = false          # also stop after 1.5 s of silence
# device = "USB"           # part of the microphone name

[gui]                      # glide gui (Phase 4b)
a11y = true
```

`glide setup` and the app's Settings write `[model]` (plus `[safety] max_steps` and `[gui] a11y` from the app) with `toml_edit`, keeping comments and other sections, owner-only (0600).

## 7. Testing

- Unit tests per crate.
- `glide-agent` tests against a `FakeDesktop` (in-memory capture/input/a11y) and a `ScriptedProvider` (recorded model responses) for deterministic loop tests.
- Skill replay tests use the fake desktop with moved/renamed elements to exercise healing.
- Platform-specific crates have integration tests gated behind `--features integration`, run in CI where a display is available (Xvfb on Linux).
- CI: GitHub Actions matrix (ubuntu, windows, macos): `fmt`, `clippy -D warnings`, `test`.

## 8. Phases & Releases

| Phase | Scope | Release |
|---|---|---|
| 0 Foundation | Workspace, CI, `glide-core`, `glide-capture`, `glide-input`, CLI `glide shot/click/type/key` | v0.1 |
| 1 Agent | `glide-models` (4 providers), `glide-agent` loop, `glide-safety`, config, `glide do` | v0.2 |
| 2 MCP | `glide-mcp` stdio server, docs for Claude Code/Codex/Cursor | v0.3 (first public launch) |
| 3 Skills | `glide record`, `glide run`, self-healing replay | v0.4 (Show HN launch) |
| 4 A11y + UI | `glide-a11y` on 3 OSes, egui overlay, Confirm dialog, hotkeys | v0.5 (4a a11y: implemented, unverified; 4b desktop app `glide gui` + `glide setup` with in-app Confirm dialog: implemented, real-hardware verification pending; overlay/hotkeys not planned for now) |
| 5 Voice + Offline | `glide-voice`, offline preset | v0.6 ✅ done (real-hardware voice verification pending) |
| 6 Polish | Install scripts, `cargo-dist` releases, docs site, community skills repo | v1.0 |

Each phase gets its own implementation plan in `docs/superpowers/plans/`.

## 9. Growth Requirements (part of the definition of done)

- README hero: a 10-second GIF (record once → replay).
- An honest comparison table vs Skydive and DeskDive.
- One-line installers and prebuilt binaries from v0.3.
- `skills/` folder of community examples; CONTRIBUTING.md; good-first-issue labels.

## 10. Non-Goals (v1)

- Mobile platforms.
- Hosted/cloud service or accounts.
- Browser-DOM automation (other tools cover this; Glide is desktop-wide).
