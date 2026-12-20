# Glide Phase 3: Skills (teach once, replay forever) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A task is learned once, saved as a readable YAML skill, and replayed with **zero model calls**. The model is called only to *heal* a step whose target can't be found.

There are two ways to teach:
1. `glide do "<task>" --save skill.yaml`: the AI does the task once and the successful run becomes a skill.
2. `glide record skill.yaml`: you demonstrate the task yourself (X11, Windows and macOS; not Wayland in v0.4).

You replay with `glide run skill.yaml --param name=value`. MCP clients get a `run_skill` tool.

**Architecture:** a new crate `glide-skills` with five modules:
- **Format:** `Skill { name, description, params, steps }`, where each `Step` has `intent`, `action` and an optional `target` (stored template crop plus fallback point). It's serialized as YAML with `serde_norway`; serde_yaml is deprecated and serde_norway is its maintained fork. `{{param}}` templating applies in typed text.
- **Locator:** pure-Rust template matching (grayscale normalized cross-correlation, coarse-to-fine) finds a step's stored crop in the current screenshot.
- **Replayer:** for each step: capture → locate → (heal via model if needed) → the same `Policy` / `Confirmer` / `ShotMap` / input / audit path as `glide do`.
- **Builders:** turn a `glide do` trace or a raw recording into a `Skill`.
- **Recorder:** uses `rdev` global input hooks, Linux X11, Windows and macOS. The `rdev` dependency is behind a cargo feature `record`, which is on by default.

**Tech Stack:** serde_norway, base64, image (already in workspace), rdev 0.5 (optional), and the existing Glide crates.

## Global Constraints

- MSRV 1.94.1. License `MIT OR Apache-2.0`. New crates inherit `[workspace.package]`. No new `unsafe`.
- **Safety parity:** every replayed step goes through `Action::validate`, then `Policy::classify(intent, action)`, then confirmation on `Confirm`, then coordinate mapping, then input, then an audit entry. The step intent is the "thought".
  - A skill file is **untrusted input**. A skill is treated like a model: risky steps still need confirmation.
  - `--yes` does NOT exist. There is no way to skip confirmations.
- **Healing never runs silently:** a healed step prints what changed. `--update` rewrites the file only after the run finishes successfully.
- **No model calls during replay** unless a step needs healing. `--no-heal` fails the step instead.
- Template crops are stored inline as base64 PNG: grayscale, at most 64x64, cropped from the *shot-space* image (long side 1280). This keeps skills a single portable file.
- Locator match threshold: NCC ≥ 0.80. Ambiguity rule: if the best and second-best peaks are both ≥ 0.80 and more than 8 px apart in shot space, the match is ambiguous, so the step goes to healing (or fails with `--no-heal`).
- Tests use FakeCapturer (extend it to accept arbitrary frames), RecordingDriver, ScriptedConfirmer and scripted models. Never run real input, the portal, real dialogs, real models, or ignored tests in automation. `rdev` listening is never run in tests.
- Recording on Wayland: `glide record` prints a clear error ("recording needs X11, Windows or macOS; use `glide do --save` on Wayland").

---

### Task 1: Skill format, params, YAML I/O

**Files:**
- Create: `crates/glide-skills/{Cargo.toml,src/lib.rs,src/format.rs}`
- Modify: root `Cargo.toml` (add `glide-skills` and `serde_norway = "0.9"` to `[workspace.dependencies]`)

**Interfaces:**
```rust
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Skill {
    pub name: String,
    #[serde(default)] pub description: String,
    #[serde(default)] pub params: BTreeMap<String, ParamSpec>,
    pub steps: Vec<Step>,
    #[serde(default = "version_1")] pub version: u32,   // must be 1
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParamSpec { #[serde(default)] pub description: String, #[serde(default)] pub default: Option<String> }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub intent: String,
    pub action: glide_core::Action,           // same wire format as everywhere else
    #[serde(default, skip_serializing_if = "Option::is_none")] pub target: Option<StepTarget>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepTarget {
    /// base64 PNG, grayscale, <= 64x64, cropped from the shot-space image.
    pub template: String,
    /// Where the action's point lies inside the template (pixels).
    pub anchor: [u32; 2],
    /// Shot-space point used when the template can't be found and healing is off/fails.
    pub fallback_point: [i32; 2],
    /// Shot-space size the skill was recorded at (for scaling fallback_point).
    pub shot_size: [u32; 2],
}
pub fn load(path: &Path) -> Result<Skill, SkillError>;                       // parse + validate
pub fn save(skill: &Skill, path: &Path) -> Result<(), SkillError>;           // atomic write (tmp + rename)
pub fn parse(yaml: &str) -> Result<Skill, SkillError>;
pub fn to_yaml(skill: &Skill) -> Result<String, SkillError>;
impl Skill {
    pub fn validate(&self) -> Result<(), SkillError>;   // version==1, >=1 step, <=500 steps, every action validates
                                                        // after binding defaults, name non-empty, every {{x}} used is a declared param
    pub fn bind(&self, args: &BTreeMap<String, String>) -> Result<Skill, SkillError>; // substitute {{name}} in Type.text and intents;
                                                        // missing (no arg, no default) -> error; unknown arg -> error
}
pub enum SkillError { Io(String), Yaml(String), Invalid(String), MissingParam(String), UnknownParam(String) }
```
- Templating: `{{name}}` with optional whitespace (`{{ name }}`). Names are `[a-z0-9_]+`. No other syntax. The literal `{{` can't be escaped in v0.4; document it.
- Templating applies only to `intent` and `Action::Type.text`. Other actions can't be parameterized.
- `bind` re-runs `validate` on the result (e.g. a 2000-char cap after substitution).

- [ ] **Step 1:** Write the failing tests:
  - round-trip a skill with params and a target through `to_yaml` and `parse`;
  - the example YAML in this plan's appendix parses;
  - `bind` substitutes params and their defaults;
  - a missing param gives an error, and so does an unknown arg;
  - an undeclared `{{x}}` fails validate;
  - version 2 fails;
  - 0 steps fails;
  - an invalid action (wait 20000) fails;
  - `save` then `load` works, and leaves no `.tmp` file behind.
- [ ] **Step 2:** Implement, then run test, fmt, clippy and the MSRV check. Commit `feat(skills): YAML skill format with params`.

---

### Task 2: Template locator (pure Rust)

**Files:**
- Create: `crates/glide-skills/src/locate.rs`
- Modify: `crates/glide-capture/src/fake.rs` (add `FakeCapturer::from_frame(Frame)` and `FakeCapturer::sequence(Vec<Frame>)`, which returns the frames in order and repeats the last one)

**Interfaces:**
```rust
pub struct Gray { pub w: u32, pub h: u32, pub px: Vec<u8> }
impl Gray { pub fn from_rgba(frame: &glide_capture::Frame) -> Gray; pub fn crop(&self, x: i32, y: i32, w: u32, h: u32) -> Gray /* clamped to bounds */; }
pub fn encode_template(g: &Gray) -> String;              // base64 PNG (grayscale)
pub fn decode_template(s: &str) -> Result<Gray, SkillError>;
/// Crop a template of up to 64x64 centred on `p` (shot space). Returns template + anchor.
pub fn make_target(shot: &Gray, p: glide_core::Point) -> StepTarget;
pub enum Located { Found { point: glide_core::Point, score: f32 }, Ambiguous { best: f32, second: f32 }, NotFound { best: f32 } }
/// Find the template in `shot` (shot space); returns the action point (match top-left + anchor).
pub fn locate(shot: &Gray, target: &StepTarget) -> Located;
```
- **Algorithm:** zero-mean normalized cross-correlation.
  - Coarse pass: downscale both images by 4 (box filter) and search every position.
  - Keep the top 5 candidates that are at least 2 coarse px apart.
  - Refine each one in full resolution within ±6 px.
  - The best refined score gives Found or NotFound. The second-best refined peak more than 8 px away gives Ambiguous.
- A flat template (variance below 1e-3) is NotFound. It's meaningless to match.
- Performance target: 1280x720 with a 64x64 template in under 150 ms in release builds. The test only asserts correctness. Add a `#[ignore]` bench-ish test that prints the timing.

- [ ] **Step 1:** Write the failing tests. Use synthetic frames with deterministic pseudo-random noise, plus drawn rectangles and a "button" pattern:
  - a template cut from the frame is found at its exact spot (±1 px);
  - it's found after the whole frame is shifted by (+37, -12);
  - a template from a different image is NotFound;
  - a pattern duplicated at two places is Ambiguous;
  - a flat-colour template is NotFound;
  - `make_target` near the edge is clamped and the anchor is correct;
  - encode then decode round-trips.
- [ ] **Step 2:** Implement, run checks, commit `feat(skills): template locator (coarse-to-fine NCC)`.

---

### Task 3: Replayer with healing

**Files:**
- Create: `crates/glide-skills/src/replay.rs`
- Modify: `crates/glide-skills/Cargo.toml` (deps: glide-engine, glide-models, glide-safety, glide-input, glide-capture, tokio)

**Interfaces:**
```rust
pub struct ReplayOptions { pub max_side: u32 /*1280*/, pub heal: bool /*true*/, pub step_delay_ms: u64 /*300*/ }
pub enum StepOutcome { Executed, Healed { from: [i32;2], to: [i32;2] }, Skipped(String), Failed(String) }
pub struct ReplayReport { pub steps: Vec<(usize, String /*intent*/, StepOutcome, String /*decision*/)>, pub healed_skill: Option<Skill> }
pub struct Replayer<'a> {
    pub capturer: &'a dyn Capturer, pub input: &'a mut dyn InputDriver,
    pub model: Option<&'a dyn ModelProvider>,      // None => healing unavailable
    pub policy: &'a Policy, pub confirmer: &'a mut dyn Confirmer,
    pub audit: Option<&'a mut AuditLog>, pub cancel: Arc<AtomicBool>, pub options: ReplayOptions,
    pub on_step: &'a mut dyn FnMut(usize, &Step, &StepOutcome),
}
impl Replayer<'_> { pub async fn run(&mut self, skill: &Skill) -> Result<ReplayReport, ReplayError>; }
```
- **Per step:**
  1. Check cancel.
  2. Capture, downscale to `max_side`, build the `ShotMap` (use `input.input_space()` when Some, as the engine does).
  3. If the action has a point target and the step has a `target`, run `locate`:
     - **Found:** replace the action's point with the found point.
     - **Ambiguous or NotFound:** if `heal` and `model` are set, heal; otherwise use the scaled `fallback_point` ONLY if `heal` is false AND the user passed `--allow-fallback`. Otherwise the step fails and the run stops.
  4. If there's no target (Type/Key/Wait/Scroll without a point), use the action as-is.
- **Healing:** ask the model with the existing `system_prompt(shot_w, shot_h)`, plus a user message: `Replay a recorded step. Intent: "<intent>". The original action was <action json>. Return the equivalent action for the current screen (same type), or done if the target is absent.` Attach the screenshot.
  - Parse with `parse_reply`. Accept the result only if it has the same action variant as the original. Otherwise the step fails.
  - On success, record `Healed{from,to}`. When `--update` is used, regenerate the step's target from the current screen at the new point.
- **Then:** `classify(intent, action)`, confirm on `Confirm`, execute with `map_action`, audit (thought = `"[skill] " + intent`), sleep `step_delay_ms`.
- A declined or denied step stops the run with `Failed`. Skills are sequential; continuing after a refusal is unsafe.
- `Action::Done` in a skill ends the run successfully.
- `healed_skill` is `Some(updated skill)` when at least one step was healed and every step succeeded.

- [ ] **Step 1:** Write the failing tests:
  - replay against a shifted frame clicks the shifted spot (mapped to screen coordinates);
  - Type with a bound param types the right text;
  - a NotFound target with no model fails, and nothing is clicked;
  - a NotFound target with a scripted model heals: it clicks the model's point, the outcome is Healed, and `healed_skill` has the new target;
  - healing that returns a different action type fails;
  - a risky intent ("delete the file") with a confirmer that says No fails, and nothing is executed;
  - cancel before step 2 stops after step 1;
  - an Ambiguous match goes to healing;
  - the audit thought starts with "[skill]".
- [ ] **Step 2:** Implement, run checks, commit `feat(skills): replay engine with template targeting and model healing`.

---

### Task 4: Teach by doing: `glide do --save`

**Files:**
- Create: `crates/glide-skills/src/build.rs`
- Modify: `crates/glide-engine/src/agent.rs` (`StepRecord` gains `pub shot: Option<Arc<Frame>>`, the downscaled shot the decision was made on. It's recorded only when `AgentOptions.keep_shots` is true, default false.)
- Modify: `crates/glide/src/cli.rs` and `main.rs` (`glide do ... --save <path> [--name <name>]`)

**Interfaces:**
- `pub fn skill_from_trace(name: &str, task: &str, records: &[StepRecord]) -> Result<Skill, SkillError>`:
  - keeps only steps with decision `allowed` or `confirmed` and result `ok`;
  - drops `Done` (ending is implicit), but keeps `Wait`;
  - for point actions, builds a `target` with `make_target` from the record's shot;
  - the description is the task;
  - it has no params. The user edits the YAML to add `{{param}}`; document it.
- `glide do --save` sets `keep_shots: true`. The skill is written only if the outcome is `Done`. On other outcomes it prints `glide: not saving skill (task did not finish)`.

- [ ] **Step 1:** Write the failing tests:
  - a trace of [click (allowed, ok), type (confirmed, ok), click (declined), done] gives 2 steps, the first one with a target;
  - a trace with no executed steps gives an error;
  - a CLI test: `glide do --help` lists `--save`.
- [ ] **Step 2:** Implement, run checks, commit `feat(skills): save a successful glide do run as a skill`.

---

### Task 5: Teach by demonstrating: `glide record`

**Files:**
- Create: `crates/glide-skills/src/record.rs` (feature `record`, which pulls in `rdev = "0.5"`)
- Modify: CLI (`glide record <path> [--name <name>]`)

**Interfaces:**
- A pure builder, always compiled and tested: `pub enum RawEvent { Click { x: i32, y: i32, button: MouseButton }, KeyDown(Key), KeyUp(Key), Text(char), Scroll { dx: i32, dy: i32, x: i32, y: i32 } }` and `pub fn skill_from_events(name: &str, events: &[(RawEvent, Option<Arc<Frame>> /*shot before*/, ShotMapInverse)], ...) -> Result<Skill, SkillError>`. It:
  - coalesces consecutive Text chars into one Type;
  - turns modifier-down plus key into Key combos;
  - turns double clicks within 400 ms at the same spot into count 2;
  - maps screen coordinates back to shot space using the inverse of `ShotMap` (add `ShotMap::to_shot(Point) -> Point` to glide-engine, tested as the inverse of `to_screen` within ±1 px);
  - ends recording on the stop hotkey **Ctrl+Alt+End**, which is not recorded.
- The `rdev` listener runs on its own thread and sends events over a channel. Before each click, the recorder captures a screenshot with the active capturer, so the template is taken from the screen as it looked *before* the click.
- On Wayland (portal backend), `glide record` exits with the message from Global Constraints.
- Typed passwords: print a warning at start ("everything you type is saved in the skill file; don't type secrets").

- [ ] **Step 1:** Write the failing tests (pure builder only):
  - coalescing;
  - a combo;
  - a double click;
  - the stop hotkey is not recorded;
  - `to_shot` inverts `to_screen`.
- [ ] **Step 2:** Implement the builder, the listener (not run in tests) and the CLI. Run checks and the MSRV check. CI must build on all 3 OSes: check the rdev build deps on Linux (libxtst-dev, libx11-dev) and add them to the CI apt line and README if needed. Commit `feat(skills): glide record (X11/Windows/macOS)`.

---

### Task 6: `glide run`, MCP `run_skill`, examples and docs

**Files:**
- Modify: CLI (`glide run <skill.yaml> [--param k=v]... [--no-heal] [--allow-fallback] [--update] [--provider/--model/... same as do for healing]`), `crates/glide-mcp/src/server.rs` (a `run_skill` tool), README, CHANGELOG
- Create: `skills/README.md`, `skills/examples/*.yaml` (2–3 hand-written examples, no templates: Key/Type/Wait only, so they're portable, e.g. "new-text-file" and "screenshot-to-clipboard"), and `skills/` validation test

**Interfaces and behavior:**
- **`glide run`:**
  - loads, binds params, then validates;
  - builds the backend like `glide do`;
  - the model is built only if healing is enabled and a provider is resolvable. If none is resolvable, healing is off, with a note;
  - the terminal confirmer is `TerminalConfirmer`;
  - prints each step's outcome;
  - `--update` writes `healed_skill` back atomically;
  - exit codes: 0 if every step succeeded, 1 on failure, 130 if cancelled;
  - `--dry-run` uses RecordingDriver and prints the planned actions.
- **MCP `run_skill { path, params }`:**
  - runs in the desktop worker with `DialogConfirmer`;
  - healing is off over MCP in v0.4, because the MCP client *is* a model;
  - each step counts toward the action cap;
  - the path must be inside `<config dir>/glide/skills/` or the cwd, with no `..` traversal. Canonicalize it and check the prefix;
  - it returns a text report.
- **`skills/` validation test:** every `skills/examples/*.yaml` loads and validates. This runs in CI.
- **README:** a "Skills: teach once, replay forever" section (how to teach in both ways, run, params, healing, `--update`, safety: skill files are untrusted and risky steps still ask, recordings capture typed text). Status: ✅ (main branch), real-hardware verification pending. CHANGELOG entry.

- [ ] **Step 1:** Write the failing tests:
  - `glide run --help` lists `--param`;
  - `glide --dry-run run skills/examples/<file>.yaml` with `GLIDE_BACKEND=x11` prints the planned actions and exits 0. Only use examples without point targets, so no capture is needed. Make sure capture is skipped when no step has a target;
  - `run_skill` rejects a path outside the allowed directories;
  - the examples validate.
- [ ] **Step 2:** Implement, run checks, commit `feat(cli,mcp): glide run, run_skill tool, example skills, docs`.

---

## Appendix: example skill
```yaml
version: 1
name: new-text-note
description: Open a new note in the focused text editor and type a title
params:
  title: { description: "Note title", default: "Untitled" }
steps:
  - intent: "Create a new document"
    action: { type: key, combo: "ctrl+n" }
  - intent: "Wait for the new document"
    action: { type: wait, ms: 500 }
  - intent: "Type the title"
    action: { type: type, text: "{{title}}" }
```
