# Glide Phase 1: AI Agent Loop Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `glide do "<task>"` drives the desktop with any vision model (Ollama, OpenAI-compatible, Claude, Gemini). Each step is observe → decide → safety check → act. Risky actions need a local confirmation, and every step goes to an audit log.

**Architecture:**
- Phase 0's crates get a model-friendly wire format: string keys, defaulted click fields and validation.
- They also get screen geometry, so a coordinate in a downscaled screenshot maps back to real screen pixels.
- New crates:
  - `glide-models`: one async `ModelProvider` trait with three HTTP providers, plus the official Anthropic SDK for Claude.
  - `glide-safety`: policy, confirmation and the audit log.
  - `glide-engine`: the prompt, reply parsing and the agent loop.
- The loop is provider-neutral. The model gets a screenshot and returns `{"thought": ..., "action": <Action JSON>}`.
- The `glide` binary wires config, CLI flags, a Ctrl+C kill switch and the loop together.

**Tech Stack:**
- Async: tokio, async-trait.
- HTTP: reqwest 0.13 (OpenAI-compatible and Gemini), `anthropic` 0.2, the official Claude SDK.
- Encoding and config: base64, toml, directories, ctrlc.
- Testing: wiremock, which provides HTTP mock servers.

Spec: `docs/superpowers/specs/2026-12-18-glide-design.md`. This plan also closes the Phase 0 final-review deferrals: wire format, coordinate mapping, FakeCapturer, and Wait in the executor.

## Global Constraints

- License `MIT OR Apache-2.0` on every crate. Every new crate inherits `[workspace.package]` fields.
- **MSRV becomes 1.94.1**, because the `anthropic` 0.2 crate requires it. Update `rust-version`, the CI `msrv` job (`cargo +1.94.1 check --workspace --locked`) and the README.
- Crate naming: the spec calls the loop crate `glide-agent`, but that name already belongs to the binary package. The loop crate is therefore **`glide-engine`**.
- The Claude provider uses the official `anthropic` crate. Don't write raw HTTP for it.
  - Default model: `claude-opus-5-5`.
  - Adaptive thinking, effort `medium` set explicitly, and `max_tokens` 16000.
  - Server-side refusal fallbacks are on: beta `server-side-fallback-2026-07-01` with `fallbacks: "default"`.
- Screenshots sent to models are downscaled so the long side is at most **1280 px**. The model returns pixel coordinates in that image, and Glide maps them back to screen coordinates.
- Model reply protocol: one JSON object `{"thought": string, "action": Action}`.
- Real-desktop or real-network tests are `#[ignore]`. Never run them in automation, because they move the user's mouse or spend API credit.
- Platform code stays in the `glide-capture` and `glide-input` backends.
- No new `unsafe`.

---

## File Structure

```
crates/glide-core/src/
  key.rs            # MODIFY: string serde for Key, Key::name(), combo (de)serializer
  action.rs         # MODIFY: click defaults, Action::validate()
  error.rs          # MODIFY: CoreError::InvalidAction
crates/glide-capture/src/
  lib.rs            # MODIFY: Screen struct; Capturer returns Screen
  xcap_backend.rs   # MODIFY: fill origin + scale_factor
  fake.rs           # CREATE: FakeCapturer
crates/glide-models/            # CREATE crate
  src/lib.rs        # ModelRequest/Message/Part/Role, ModelProvider trait, ModelError
  src/openai.rs     # OpenAiCompat provider (OpenAI, DeepSeek, OpenRouter, Ollama, vLLM, LM Studio)
  src/gemini.rs     # Gemini provider
  src/anthropic.rs  # Claude provider via official SDK
crates/glide-safety/            # CREATE crate
  src/lib.rs        # re-exports
  src/policy.rs     # Risk, Policy::classify
  src/confirm.rs    # Confirmer trait, TerminalConfirmer, ScriptedConfirmer
  src/audit.rs      # AuditLog JSONL
crates/glide-engine/            # CREATE crate
  src/lib.rs        # re-exports
  src/coords.rs     # ShotMap: screenshot px -> screen px; map_action
  src/protocol.rs   # system prompt, AgentStep, parse_reply
  src/agent.rs      # Agent loop, Outcome, StepRecord, EngineError
  tests/loop.rs     # loop tests with fakes
crates/glide/src/
  main.rs           # MODIFY: tokio main, `do` subcommand dispatch
  cli.rs            # MODIFY: Do subcommand
  config.rs         # CREATE: Config file + provider construction
```

---

### Task 1: Model-friendly wire format in `glide-core`

**Files:**
- Modify: `crates/glide-core/src/key.rs`, `crates/glide-core/src/action.rs`, `crates/glide-core/src/error.rs`
- Modify: `crates/glide/tests/cli.rs` (the key-combo expectation)

**Interfaces:**
- Consumes: the existing `Key`, `parse_combo` and `Action`.
- Produces:
  - `Key::name(&self) -> String`: canonical names `ctrl shift alt meta enter tab escape backspace delete space up down left right home end pageup pagedown f1..f12`, or the char itself.
  - `Key` serializes as that string and deserializes with the same parser as `parse_combo` (aliases accepted, F1-F12 validated).
  - `Action::Key { combo }` serializes as an array of strings (`["ctrl","s"]`). It deserializes from either an array of strings or a single string `"ctrl+s"`.
  - `Action::Click` has `button` default `left` and `count` default `1` when the field is missing.
  - `Action::validate(&self) -> Result<(), CoreError>`. It rejects:
    - a click `count` outside 1..=3;
    - `Wait.ms > 10_000`;
    - an empty `Key.combo`;
    - an empty `Type.text`.
  - `CoreError::InvalidAction(String)`.

- [ ] **Step 1: Write failing tests**

Replace the `#[cfg(test)] mod tests` at the bottom of `crates/glide-core/src/action.rs` with:
```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::CoreError;
    use serde_json::json;

    #[test]
    fn click_serializes_with_type_and_kind_tags() {
        let a = Action::Click {
            target: Target::Point(Point { x: 5, y: 7 }),
            button: MouseButton::Left,
            count: 1,
        };
        assert_eq!(
            serde_json::to_value(&a).unwrap(),
            json!({"type":"click","target":{"kind":"point","x":5,"y":7},"button":"left","count":1})
        );
    }

    #[test]
    fn click_defaults_button_and_count() {
        let a: Action =
            serde_json::from_value(json!({"type":"click","target":{"kind":"point","x":1,"y":2}})).unwrap();
        assert_eq!(
            a,
            Action::Click { target: Target::Point(Point { x: 1, y: 2 }), button: MouseButton::Left, count: 1 }
        );
    }

    #[test]
    fn key_combo_is_array_of_strings() {
        let a = Action::Key { combo: vec![Key::Ctrl, Key::Char('s'), Key::F(5), Key::PageDown] };
        assert_eq!(serde_json::to_value(&a).unwrap(), json!({"type":"key","combo":["ctrl","s","f5","pagedown"]}));
    }

    #[test]
    fn key_combo_accepts_plus_string_and_aliases() {
        let a: Action = serde_json::from_value(json!({"type":"key","combo":"cmd+Shift+S"})).unwrap();
        assert_eq!(a, Action::Key { combo: vec![Key::Meta, Key::Shift, Key::Char('s')] });
        let b: Action = serde_json::from_value(json!({"type":"key","combo":["control","return"]})).unwrap();
        assert_eq!(b, Action::Key { combo: vec![Key::Ctrl, Key::Enter] });
    }

    #[test]
    fn key_combo_rejects_unknown_and_out_of_range() {
        assert!(serde_json::from_value::<Action>(json!({"type":"key","combo":["f13"]})).is_err());
        assert!(serde_json::from_value::<Action>(json!({"type":"key","combo":"ctrl+hyper"})).is_err());
    }

    #[test]
    fn all_variants_round_trip() {
        let actions = vec![
            Action::Type { text: "hi".into() },
            Action::Key { combo: vec![Key::Ctrl, Key::Char('s'), Key::F(5)] },
            Action::Scroll { target: None, dx: 0, dy: -3 },
            Action::Drag {
                from: Target::Point(Point { x: 0, y: 0 }),
                to: Target::Element(ElementRef { role: "button".into(), name: "OK".into(), path: vec![0, 2] }),
            },
            Action::Wait { ms: 250 },
            Action::Done { summary: "ok".into() },
        ];
        for a in actions {
            let s = serde_json::to_string(&a).unwrap();
            let back: Action = serde_json::from_str(&s).unwrap();
            assert_eq!(a, back, "round trip failed for {s}");
        }
    }

    #[test]
    fn validate_rejects_bad_actions() {
        let click = |count| Action::Click { target: Target::Point(Point { x: 0, y: 0 }), button: MouseButton::Left, count };
        assert!(click(1).validate().is_ok());
        assert!(click(3).validate().is_ok());
        assert!(matches!(click(0).validate(), Err(CoreError::InvalidAction(_))));
        assert!(matches!(click(4).validate(), Err(CoreError::InvalidAction(_))));
        assert!(Action::Wait { ms: 10_000 }.validate().is_ok());
        assert!(Action::Wait { ms: 10_001 }.validate().is_err());
        assert!(Action::Key { combo: vec![] }.validate().is_err());
        assert!(Action::Type { text: String::new() }.validate().is_err());
        assert!(Action::Done { summary: String::new() }.validate().is_ok());
    }
}
```

Add to the test module in `crates/glide-core/src/key.rs`:
```rust
    #[test]
    fn key_names_round_trip_through_parser() {
        let keys = [
            Key::Ctrl, Key::Shift, Key::Alt, Key::Meta, Key::Enter, Key::Tab, Key::Escape,
            Key::Backspace, Key::Delete, Key::Space, Key::Up, Key::Down, Key::Left, Key::Right,
            Key::Home, Key::End, Key::PageUp, Key::PageDown, Key::F(1), Key::F(12), Key::Char('a'), Key::Char('7'),
        ];
        for k in keys {
            assert_eq!(parse_combo(&k.name()).unwrap(), vec![k], "name {}", k.name());
        }
    }
```

In `crates/glide/tests/cli.rs`, change the expectation in `dry_run_key_parses_combo` to:
```rust
        .stdout(predicate::str::contains(r#""combo":["ctrl","s"]"#));
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test -p glide-core`
Expected: compile errors, because `Key::name`, `validate` and `CoreError::InvalidAction` don't exist yet.

- [ ] **Step 3: Implement**

In `crates/glide-core/src/error.rs`, add a variant:
```rust
    #[error("invalid action: {0}")]
    InvalidAction(String),
```

In `crates/glide-core/src/key.rs`:
- Remove the `Serialize, Deserialize` derives and the `#[serde(...)]` attribute from `Key`, keeping `Debug, Clone, Copy, PartialEq, Eq`.
- Make `parse_key` `pub(crate)`.
- Add:
```rust
impl Key {
    /// Canonical, model-friendly name; `parse_combo(&k.name())` returns `[k]`.
    pub fn name(&self) -> String {
        match self {
            Key::Ctrl => "ctrl".into(),
            Key::Shift => "shift".into(),
            Key::Alt => "alt".into(),
            Key::Meta => "meta".into(),
            Key::Enter => "enter".into(),
            Key::Tab => "tab".into(),
            Key::Escape => "escape".into(),
            Key::Backspace => "backspace".into(),
            Key::Delete => "delete".into(),
            Key::Space => "space".into(),
            Key::Up => "up".into(),
            Key::Down => "down".into(),
            Key::Left => "left".into(),
            Key::Right => "right".into(),
            Key::Home => "home".into(),
            Key::End => "end".into(),
            Key::PageUp => "pageup".into(),
            Key::PageDown => "pagedown".into(),
            Key::F(n) => format!("f{n}"),
            Key::Char(c) => c.to_string(),
        }
    }
}

impl Serialize for Key {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.name())
    }
}

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        parse_key(s.trim()).map_err(serde::de::Error::custom)
    }
}

/// Serde helpers for `Action::Key.combo`: an array of key names, or one `"ctrl+s"` string.
pub(crate) mod combo_serde {
    use super::{parse_combo, Key};
    use serde::{Deserialize, Deserializer};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        One(String),
        Many(Vec<Key>),
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Key>, D::Error> {
        match Raw::deserialize(d)? {
            Raw::One(s) => parse_combo(&s).map_err(serde::de::Error::custom),
            Raw::Many(v) => Ok(v),
        }
    }
}
```
Note: with `#[serde(untagged)]`, an invalid key inside an array (`["f13"]`) fails both arms, so the overall deserialization errors. That is the behavior we want.

In `crates/glide-core/src/action.rs`, change the `Click` and `Key` variants and add `validate`:
```rust
    Click {
        target: Target,
        #[serde(default)]
        button: MouseButton,
        #[serde(default = "one")]
        count: u8,
    },
    Type { text: String },
    Key {
        #[serde(deserialize_with = "crate::key::combo_serde::deserialize")]
        combo: Vec<Key>,
    },
```
```rust
fn one() -> u8 {
    1
}

/// Longest wait a single `Wait` action may request.
pub const MAX_WAIT_MS: u64 = 10_000;

impl Action {
    /// Rejects actions that parse but must not run (e.g. from a model).
    pub fn validate(&self) -> Result<(), crate::CoreError> {
        let bad = |m: &str| Err(crate::CoreError::InvalidAction(m.to_string()));
        match self {
            Action::Click { count, .. } if !(1..=3).contains(count) => bad("click count must be 1-3"),
            Action::Wait { ms } if *ms > MAX_WAIT_MS => bad("wait must be at most 10000 ms"),
            Action::Key { combo } if combo.is_empty() => bad("key combo is empty"),
            Action::Type { text } if text.is_empty() => bad("type text is empty"),
            _ => Ok(()),
        }
    }
}
```
In `crates/glide-core/src/lib.rs`, also export `MAX_WAIT_MS`: `pub use action::{Action, ElementRef, MouseButton, Target, MAX_WAIT_MS};`

- [ ] **Step 4: Run to verify pass**

Run: `cargo test --workspace`
Expected: all pass, including `dry_run_key_parses_combo` with the new format.

- [ ] **Step 5: Lint and commit**

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings
git add crates/glide-core crates/glide/tests/cli.rs
git commit -m "feat(core)!: model-friendly key/action wire format with validation"
```

---

### Task 2: Screen geometry, coordinate mapping, and FakeCapturer

**Files:**
- Modify: `crates/glide-capture/src/lib.rs`, `crates/glide-capture/src/xcap_backend.rs`
- Create: `crates/glide-capture/src/fake.rs`
- Modify: `crates/glide/src/main.rs` (the `shot` path uses `screen.frame`)
- Create: `crates/glide-engine/Cargo.toml`, `crates/glide-engine/src/lib.rs`, `crates/glide-engine/src/coords.rs`

**Interfaces:**
- Consumes: `Frame` and `XcapCapturer` (Phase 0); `glide_core::{Action, Point, Target}`.
- Produces:
  - `glide_capture::Screen { pub frame: Frame, pub origin_x: i32, pub origin_y: i32, pub scale_factor: f32 }` (derives `Debug, Clone, PartialEq`).
  - `trait Capturer { fn capture_primary(&self) -> Result<Screen, CaptureError>; }`. **The return type changes from Frame to Screen.**
  - `glide_capture::FakeCapturer { pub screen: Screen }` with `FakeCapturer::solid(width: u32, height: u32) -> FakeCapturer`. The origin is 0,0, the scale is 1.0, and the frame is mid-grey.
  - `glide_engine::ShotMap { shot_w, shot_h, phys_w, phys_h: u32, origin_x, origin_y: i32, input_scale: f32 }`
  - `ShotMap::new(screen: &Screen, shot_w: u32, shot_h: u32) -> ShotMap`. `input_scale` is `screen.scale_factor` on macOS and `1.0` elsewhere.
  - `ShotMap::to_screen(&self, p: Point) -> Point`
  - `glide_engine::map_action(action: &Action, map: &ShotMap) -> Action`, which maps every `Target::Point` and leaves element targets unchanged.

- [ ] **Step 1: Write failing tests**

Create `crates/glide-engine/Cargo.toml`:
```toml
[package]
name = "glide-engine"
description = "Agent loop for the Glide desktop agent"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
repository.workspace = true
authors.workspace = true

[dependencies]
glide-core.workspace = true
glide-capture.workspace = true
```
Add `glide-engine = { path = "crates/glide-engine", version = "0.1.0" }` to `[workspace.dependencies]` in the root `Cargo.toml`.

`crates/glide-engine/src/lib.rs`:
```rust
//! Glide's agent loop: prompt, reply parsing, coordinate mapping, execution.
mod coords;

pub use coords::{map_action, ShotMap};
```

`crates/glide-engine/src/coords.rs`:
```rust
use glide_capture::Screen;
use glide_core::{Action, Point, Target};

/// Maps pixel coordinates in a (downscaled) screenshot back to input coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShotMap {
    pub shot_w: u32,
    pub shot_h: u32,
    pub phys_w: u32,
    pub phys_h: u32,
    pub origin_x: i32,
    pub origin_y: i32,
    /// Physical pixels per input unit: the display scale on macOS (input is in points), 1.0 elsewhere.
    pub input_scale: f32,
}

impl ShotMap {
    pub fn new(screen: &Screen, shot_w: u32, shot_h: u32) -> ShotMap {
        todo!()
    }
    pub fn to_screen(&self, p: Point) -> Point {
        todo!()
    }
}

pub fn map_action(action: &Action, map: &ShotMap) -> Action {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_core::{ElementRef, MouseButton};

    fn map(shot: (u32, u32), phys: (u32, u32), origin: (i32, i32), scale: f32) -> ShotMap {
        ShotMap { shot_w: shot.0, shot_h: shot.1, phys_w: phys.0, phys_h: phys.1, origin_x: origin.0, origin_y: origin.1, input_scale: scale }
    }

    #[test]
    fn identity_when_not_downscaled() {
        let m = map((1280, 720), (1280, 720), (0, 0), 1.0);
        assert_eq!(m.to_screen(Point { x: 100, y: 50 }), Point { x: 100, y: 50 });
    }

    #[test]
    fn scales_up_from_downscaled_shot() {
        let m = map((1280, 720), (2560, 1440), (0, 0), 1.0);
        assert_eq!(m.to_screen(Point { x: 640, y: 360 }), Point { x: 1280, y: 720 });
    }

    #[test]
    fn applies_origin_and_input_scale() {
        // Retina-like: physical 2560 wide, input in points (scale 2), monitor at x=-1440.
        let m = map((1280, 800), (2560, 1600), (-1440, 0), 2.0);
        assert_eq!(m.to_screen(Point { x: 1280 / 2, y: 0 }), Point { x: -1440 + 640, y: 0 });
    }

    #[test]
    fn clamps_out_of_bounds_points_into_the_shot() {
        let m = map((100, 100), (100, 100), (0, 0), 1.0);
        assert_eq!(m.to_screen(Point { x: -5, y: 500 }), Point { x: 0, y: 99 });
    }

    #[test]
    fn map_action_maps_points_only() {
        let m = map((100, 100), (200, 200), (0, 0), 1.0);
        let click = Action::Click { target: Target::Point(Point { x: 10, y: 20 }), button: MouseButton::Left, count: 1 };
        assert_eq!(
            map_action(&click, &m),
            Action::Click { target: Target::Point(Point { x: 20, y: 40 }), button: MouseButton::Left, count: 1 }
        );
        let el = Target::Element(ElementRef { role: "button".into(), name: "OK".into(), path: vec![] });
        let drag = Action::Drag { from: Target::Point(Point { x: 1, y: 1 }), to: el.clone() };
        assert_eq!(map_action(&drag, &m), Action::Drag { from: Target::Point(Point { x: 2, y: 2 }), to: el });
        let scroll = Action::Scroll { target: None, dx: 0, dy: 3 };
        assert_eq!(map_action(&scroll, &m), scroll);
    }

    #[test]
    fn new_reads_screen() {
        let screen = glide_capture::FakeCapturer::solid(2560, 1440).screen;
        let m = ShotMap::new(&screen, 1280, 720);
        assert_eq!((m.phys_w, m.phys_h, m.shot_w, m.shot_h), (2560, 1440, 1280, 720));
    }
}
```

Add to `crates/glide-capture/src/fake.rs`:
```rust
use crate::{CaptureError, Capturer, Frame, Screen};

/// Returns a fixed screen. For tests and dry runs.
#[derive(Debug, Clone)]
pub struct FakeCapturer {
    pub screen: Screen,
}

impl FakeCapturer {
    pub fn solid(width: u32, height: u32) -> FakeCapturer {
        todo!()
    }
}

impl Capturer for FakeCapturer {
    fn capture_primary(&self) -> Result<Screen, CaptureError> {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_returns_its_screen() {
        let fake = FakeCapturer::solid(8, 4);
        let s = fake.capture_primary().unwrap();
        assert_eq!((s.frame.width, s.frame.height, s.origin_x, s.origin_y, s.scale_factor), (8, 4, 0, 0, 1.0));
        assert_eq!(s.frame.rgba.len(), 8 * 4 * 4);
    }
}
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test -p glide-engine -p glide-capture`
Expected: compile errors (`Screen` is missing) or `todo!` panics.

- [ ] **Step 3: Implement**

`crates/glide-capture/src/lib.rs`:
- Add `mod fake;` and `pub use fake::FakeCapturer;`.
- Change the trait and add `Screen`:
```rust
/// One captured monitor: pixels plus where it sits in the global desktop.
#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub frame: Frame,
    /// Top-left of the monitor in the OS's global coordinate space.
    pub origin_x: i32,
    pub origin_y: i32,
    /// Physical pixels per logical point (2.0 on Retina / 200% scaling).
    pub scale_factor: f32,
}

/// Anything that can produce a screenshot of the primary monitor.
pub trait Capturer {
    fn capture_primary(&self) -> Result<Screen, CaptureError>;
}
```

`fake.rs` bodies:
```rust
    pub fn solid(width: u32, height: u32) -> FakeCapturer {
        let frame = Frame::new(width, height, vec![128; (width * height * 4) as usize])
            .expect("solid frame has a matching buffer");
        FakeCapturer { screen: Screen { frame, origin_x: 0, origin_y: 0, scale_factor: 1.0 } }
    }
```
```rust
    fn capture_primary(&self) -> Result<Screen, CaptureError> {
        Ok(self.screen.clone())
    }
```

`xcap_backend.rs`: after capturing the image, build a `Screen`:
```rust
        let (w, h) = img.dimensions();
        let frame = Frame::new(w, h, img.into_raw())?;
        Ok(Screen {
            frame,
            origin_x: monitor.x().unwrap_or(0),
            origin_y: monitor.y().unwrap_or(0),
            scale_factor: monitor.scale_factor().unwrap_or(1.0),
        })
```
Adjust the imports to `use crate::{CaptureError, Capturer, Frame, Screen};`. If xcap 0.7's `x()`, `y()` or `scale_factor()` return plain values rather than `Result`, drop the `.unwrap_or`. Check `~/.cargo/registry/src/*/xcap-0.7*/src/monitor.rs`.

`crates/glide/src/main.rs`, in the shot path:
```rust
        let screen = XcapCapturer.capture_primary().context("screen capture failed")?;
        let mut frame = screen.frame;
```

`coords.rs` bodies:
```rust
    pub fn new(screen: &Screen, shot_w: u32, shot_h: u32) -> ShotMap {
        let input_scale = if cfg!(target_os = "macos") { screen.scale_factor.max(0.1) } else { 1.0 };
        ShotMap {
            shot_w: shot_w.max(1),
            shot_h: shot_h.max(1),
            phys_w: screen.frame.width,
            phys_h: screen.frame.height,
            origin_x: screen.origin_x,
            origin_y: screen.origin_y,
            input_scale,
        }
    }

    pub fn to_screen(&self, p: Point) -> Point {
        let sx = p.x.clamp(0, self.shot_w as i32 - 1) as f64;
        let sy = p.y.clamp(0, self.shot_h as i32 - 1) as f64;
        let phys_x = sx * self.phys_w as f64 / self.shot_w as f64;
        let phys_y = sy * self.phys_h as f64 / self.shot_h as f64;
        let scale = self.input_scale as f64;
        Point {
            x: self.origin_x + (phys_x / scale).round() as i32,
            y: self.origin_y + (phys_y / scale).round() as i32,
        }
    }
```
```rust
pub fn map_action(action: &Action, map: &ShotMap) -> Action {
    let t = |target: &Target| match target {
        Target::Point(p) => Target::Point(map.to_screen(*p)),
        other => other.clone(),
    };
    match action {
        Action::Click { target, button, count } => Action::Click { target: t(target), button: *button, count: *count },
        Action::Scroll { target, dx, dy } => Action::Scroll { target: target.as_ref().map(t), dx: *dx, dy: *dy },
        Action::Drag { from, to } => Action::Drag { from: t(from), to: t(to) },
        other => other.clone(),
    }
}
```

- [ ] **Step 4: Run to verify pass**

Run: `cargo test --workspace`
Expected: all pass.

- [ ] **Step 5: Lint and commit**

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings
git add Cargo.toml Cargo.lock crates/glide-capture crates/glide-engine crates/glide/src/main.rs
git commit -m "feat(capture,engine): Screen geometry, FakeCapturer, screenshot-to-screen mapping"
```

---

### Task 3: `glide-models`: provider trait and the OpenAI-compatible provider

**Files:**
- Create: `crates/glide-models/Cargo.toml`, `crates/glide-models/src/lib.rs`, `crates/glide-models/src/openai.rs`
- Modify: root `Cargo.toml` (workspace member deps)

**Interfaces:**
- Consumes: nothing from Glide crates.
- Produces:
  - `Role { User, Assistant }`, `Part { Text(String), Png(Vec<u8>) }`
  - `Message { pub role: Role, pub parts: Vec<Part> }` with `Message::user(parts: Vec<Part>) -> Message`
  - `ModelRequest { pub system: String, pub messages: Vec<Message> }`
  - `#[async_trait] pub trait ModelProvider: Send + Sync { fn name(&self) -> &str; async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError>; }`
  - `ModelError::{Http(String), Api { status: u16, body: String }, BadResponse(String), Refused(String), Config(String)}`
  - `OpenAiCompat::new(base_url: impl Into<String>, api_key: Option<String>, model: impl Into<String>) -> OpenAiCompat`. It POSTs `{base_url}/chat/completions`, with no trailing-slash duplication.
  - Pure helpers: `openai::build_body(model: &str, req: &ModelRequest) -> serde_json::Value` and `openai::parse_response(v: &serde_json::Value) -> Result<String, ModelError>`.

- [ ] **Step 1: Manifest and workspace deps**

Add to the root `[workspace.dependencies]`:
```toml
glide-models = { path = "crates/glide-models", version = "0.1.0" }
glide-safety = { path = "crates/glide-safety", version = "0.1.0" }
tokio = { version = "1", features = ["macros", "rt-multi-thread", "time"] }
async-trait = "0.1"
reqwest = { version = "0.13", features = ["json"] }
base64 = "0.23"
wiremock = "0.6"
anthropic = "0.2"
toml = "1"
directories = "6"
ctrlc = "3"
```
If `reqwest` with default features needs OpenSSL headers that aren't installed, switch to rustls: `default-features = false, features = ["json", "rustls"]`. Check the feature name in the crate's Cargo.toml. Note any change in the report.

`crates/glide-models/Cargo.toml`:
```toml
[package]
name = "glide-models"
description = "Model providers (OpenAI-compatible, Claude, Gemini, Ollama) for the Glide desktop agent"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
repository.workspace = true
authors.workspace = true

[dependencies]
async-trait.workspace = true
base64.workspace = true
reqwest.workspace = true
serde_json.workspace = true
thiserror.workspace = true

[dev-dependencies]
tokio.workspace = true
wiremock.workspace = true
```

- [ ] **Step 2: Write `lib.rs` types**

`crates/glide-models/src/lib.rs`:
```rust
//! Vision-model providers behind one trait.
pub mod openai;

pub use openai::OpenAiCompat;

use async_trait::async_trait;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Text(String),
    /// PNG-encoded image bytes.
    Png(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub role: Role,
    pub parts: Vec<Part>,
}

impl Message {
    pub fn user(parts: Vec<Part>) -> Message {
        Message { role: Role::User, parts }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRequest {
    pub system: String,
    pub messages: Vec<Message>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ModelError {
    #[error("network error: {0}")]
    Http(String),
    #[error("API error {status}: {body}")]
    Api { status: u16, body: String },
    #[error("unexpected response: {0}")]
    BadResponse(String),
    #[error("model refused: {0}")]
    Refused(String),
    #[error("configuration error: {0}")]
    Config(String),
}

/// A model that turns a request (text + screenshots) into reply text.
#[async_trait]
pub trait ModelProvider: Send + Sync {
    fn name(&self) -> &str;
    async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError>;
}

/// Shared HTTP helper: maps reqwest errors and non-2xx statuses to `ModelError`.
pub(crate) async fn send_json(rb: reqwest::RequestBuilder) -> Result<serde_json::Value, ModelError> {
    let resp = rb.send().await.map_err(|e| ModelError::Http(e.to_string()))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| ModelError::Http(e.to_string()))?;
    if !status.is_success() {
        return Err(ModelError::Api { status: status.as_u16(), body: text });
    }
    serde_json::from_str(&text).map_err(|e| ModelError::BadResponse(format!("{e}: {text}")))
}

pub(crate) fn b64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}
```

- [ ] **Step 3: Write failing tests for OpenAI-compatible**

`crates/glide-models/src/openai.rs`:
```rust
use crate::{b64, send_json, ModelError, ModelProvider, ModelRequest, Part, Role};
use async_trait::async_trait;
use serde_json::{json, Value};

/// OpenAI Chat Completions-compatible endpoint: OpenAI, DeepSeek, OpenRouter,
/// Ollama (`http://localhost:11434/v1`), vLLM, LM Studio.
pub struct OpenAiCompat {
    http: reqwest::Client,
    base_url: String,
    api_key: Option<String>,
    model: String,
}

impl OpenAiCompat {
    pub fn new(base_url: impl Into<String>, api_key: Option<String>, model: impl Into<String>) -> OpenAiCompat {
        OpenAiCompat {
            http: reqwest::Client::new(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key,
            model: model.into(),
        }
    }
}

pub fn build_body(model: &str, req: &ModelRequest) -> Value {
    todo!()
}

pub fn parse_response(v: &Value) -> Result<String, ModelError> {
    todo!()
}

#[async_trait]
impl ModelProvider for OpenAiCompat {
    fn name(&self) -> &str {
        "openai-compatible"
    }
    async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError> {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Message;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn req() -> ModelRequest {
        ModelRequest {
            system: "sys".into(),
            messages: vec![Message::user(vec![Part::Text("hi".into()), Part::Png(vec![1, 2, 3])])],
        }
    }

    #[test]
    fn body_has_system_text_and_data_url_image() {
        assert_eq!(
            build_body("m", &req()),
            json!({
                "model": "m",
                "messages": [
                    {"role": "system", "content": "sys"},
                    {"role": "user", "content": [
                        {"type": "text", "text": "hi"},
                        {"type": "image_url", "image_url": {"url": "data:image/png;base64,AQID"}}
                    ]}
                ]
            })
        );
    }

    #[test]
    fn parses_first_choice_text() {
        let v = json!({"choices":[{"message":{"role":"assistant","content":"hello"}}]});
        assert_eq!(parse_response(&v).unwrap(), "hello");
        assert!(matches!(parse_response(&json!({"choices":[]})), Err(ModelError::BadResponse(_))));
    }

    #[test]
    fn refusal_field_maps_to_refused() {
        let v = json!({"choices":[{"message":{"content":null,"refusal":"no"}}]});
        assert_eq!(parse_response(&v), Err(ModelError::Refused("no".into())));
    }

    #[tokio::test]
    async fn posts_to_chat_completions_with_bearer_key() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(header("authorization", "Bearer k"))
            .and(body_partial_json(json!({"model": "m"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"choices":[{"message":{"content":"ok"}}]})))
            .expect(1)
            .mount(&server)
            .await;
        let p = OpenAiCompat::new(format!("{}/v1/", server.uri()), Some("k".into()), "m");
        assert_eq!(p.complete(&req()).await.unwrap(), "ok");
    }

    #[tokio::test]
    async fn non_2xx_is_api_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(401).set_body_string("bad key"))
            .mount(&server)
            .await;
        let p = OpenAiCompat::new(server.uri(), None, "m");
        assert_eq!(p.complete(&req()).await, Err(ModelError::Api { status: 401, body: "bad key".into() }));
    }
}
```

- [ ] **Step 4: Run to verify failure**

Run: `cargo test -p glide-models`
Expected: FAIL, panicking with `not yet implemented`.

- [ ] **Step 5: Implement**

```rust
pub fn build_body(model: &str, req: &ModelRequest) -> Value {
    let mut messages = vec![json!({"role": "system", "content": req.system})];
    for m in &req.messages {
        let role = match m.role {
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        let content: Vec<Value> = m
            .parts
            .iter()
            .map(|p| match p {
                Part::Text(t) => json!({"type": "text", "text": t}),
                Part::Png(bytes) => json!({"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{}", b64(bytes))}}),
            })
            .collect();
        messages.push(json!({"role": role, "content": content}));
    }
    json!({"model": model, "messages": messages})
}

pub fn parse_response(v: &Value) -> Result<String, ModelError> {
    let msg = &v["choices"][0]["message"];
    if msg.is_null() {
        return Err(ModelError::BadResponse(format!("no choices: {v}")));
    }
    if let Some(r) = msg["refusal"].as_str() {
        return Err(ModelError::Refused(r.to_string()));
    }
    msg["content"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| ModelError::BadResponse(format!("no text content: {v}")))
}
```
```rust
    async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError> {
        let mut rb = self
            .http
            .post(format!("{}/chat/completions", self.base_url))
            .json(&build_body(&self.model, req));
        if let Some(k) = &self.api_key {
            rb = rb.bearer_auth(k);
        }
        parse_response(&send_json(rb).await?)
    }
```

- [ ] **Step 6: Run to verify pass, lint, commit**

```bash
cargo test -p glide-models
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings
git add Cargo.toml Cargo.lock crates/glide-models
git commit -m "feat(models): ModelProvider trait and OpenAI-compatible provider (OpenAI, DeepSeek, Ollama, ...)"
```
Expected: `5 passed`.

---

### Task 4: Claude provider (official SDK) and Gemini provider

**Files:**
- Create: `crates/glide-models/src/anthropic.rs`, `crates/glide-models/src/gemini.rs`
- Modify: `crates/glide-models/src/lib.rs`, `crates/glide-models/Cargo.toml`
- Modify: root `Cargo.toml` (`rust-version = "1.94.1"`), `.github/workflows/ci.yml` (the msrv job uses `toolchain: "1.94.1"` and `cargo +1.94.1 check --workspace --locked`), `README.md` (the "Requires Rust" line and the badge read 1.94.1)

**Interfaces:**
- Consumes: `ModelProvider`, `ModelRequest`, `ModelError`, `Part`, `Role`, `send_json` and `b64` (Task 3).
- Produces:
  - `Claude::new(client: anthropic::Client, model: impl Into<String>) -> Claude`
  - `Claude::from_env(model: impl Into<String>) -> Result<Claude, ModelError>`. This uses `anthropic::Client::from_env()`, so it picks up `ANTHROPIC_API_KEY` or an `ant auth login` profile.
  - `pub const DEFAULT_CLAUDE_MODEL: &str = "claude-opus-5-5";`
  - `Gemini::new(base_url: impl Into<String>, api_key: String, model: impl Into<String>) -> Gemini`. It POSTs `{base}/v1beta/models/{model}:generateContent` with the header `x-goog-api-key`.
  - `pub const GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com";`
  - Pure helpers: `gemini::build_body(req) -> Value` and `gemini::parse_response(&Value) -> Result<String, ModelError>`.

- [ ] **Step 1: Bump MSRV and add deps**

- Set `rust-version = "1.94.1"` in the root `Cargo.toml`.
- Update `.github/workflows/ci.yml`: in the msrv job, change `toolchain: "1.89"` to `toolchain: "1.94.1"`, and the run line to `cargo +1.94.1 check --workspace --locked`.
- In `README.md`, replace every `1.89` with `1.94.1`, and the badge text `rust-1.89%2B` with `rust-1.94.1%2B`.
- In `crates/glide-models/Cargo.toml` `[dependencies]`, add `anthropic.workspace = true`.

- [ ] **Step 2: Write failing tests**

`crates/glide-models/src/gemini.rs`:
```rust
use crate::{b64, send_json, ModelError, ModelProvider, ModelRequest, Part, Role};
use async_trait::async_trait;
use serde_json::{json, Value};

pub const GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com";

pub struct Gemini {
    http: reqwest::Client,
    base_url: String,
    api_key: String,
    model: String,
}

impl Gemini {
    pub fn new(base_url: impl Into<String>, api_key: String, model: impl Into<String>) -> Gemini {
        Gemini { http: reqwest::Client::new(), base_url: base_url.into().trim_end_matches('/').to_string(), api_key, model: model.into() }
    }
}

pub fn build_body(req: &ModelRequest) -> Value {
    todo!()
}

pub fn parse_response(v: &Value) -> Result<String, ModelError> {
    todo!()
}

#[async_trait]
impl ModelProvider for Gemini {
    fn name(&self) -> &str {
        "gemini"
    }
    async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError> {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Message;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn req() -> ModelRequest {
        ModelRequest { system: "sys".into(), messages: vec![Message::user(vec![Part::Text("hi".into()), Part::Png(vec![1, 2, 3])])] }
    }

    #[test]
    fn body_has_system_instruction_and_inline_image() {
        assert_eq!(
            build_body(&req()),
            json!({
                "systemInstruction": {"parts": [{"text": "sys"}]},
                "contents": [{"role": "user", "parts": [
                    {"text": "hi"},
                    {"inlineData": {"mimeType": "image/png", "data": "AQID"}}
                ]}]
            })
        );
    }

    #[test]
    fn joins_text_parts_of_first_candidate() {
        let v = json!({"candidates":[{"content":{"parts":[{"text":"a"},{"text":"b"}]}}]});
        assert_eq!(parse_response(&v).unwrap(), "ab");
        let blocked = json!({"promptFeedback":{"blockReason":"SAFETY"}});
        assert_eq!(parse_response(&blocked), Err(ModelError::Refused("SAFETY".into())));
    }

    #[tokio::test]
    async fn posts_generate_content_with_key_header() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1beta/models/g1:generateContent"))
            .and(header("x-goog-api-key", "k"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"candidates":[{"content":{"parts":[{"text":"ok"}]}}]})))
            .expect(1)
            .mount(&server)
            .await;
        let g = Gemini::new(server.uri(), "k".into(), "g1");
        assert_eq!(g.complete(&req()).await.unwrap(), "ok");
    }
}
```

`crates/glide-models/src/anthropic.rs`:
```rust
use crate::{ModelError, ModelProvider, ModelRequest, Part, Role};
use async_trait::async_trait;

pub const DEFAULT_CLAUDE_MODEL: &str = "claude-opus-5-5";

/// Claude via the official `anthropic` SDK (beta Messages endpoint, for server-side refusal fallbacks).
pub struct Claude {
    client: anthropic::Client,
    model: String,
}

impl Claude {
    pub fn new(client: anthropic::Client, model: impl Into<String>) -> Claude {
        Claude { client, model: model.into() }
    }

    /// Uses ANTHROPIC_API_KEY, or the `ant auth login` profile.
    pub fn from_env(model: impl Into<String>) -> Result<Claude, ModelError> {
        let client = anthropic::Client::from_env().map_err(|e| ModelError::Config(e.to_string()))?;
        Ok(Claude::new(client, model))
    }
}

#[async_trait]
impl ModelProvider for Claude {
    fn name(&self) -> &str {
        "claude"
    }
    async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError> {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Message;
    use serde_json::json;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn reply(content: serde_json::Value) -> serde_json::Value {
        json!({
            "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-opus-5-5",
            "content": content, "stop_reason": "end_turn", "stop_sequence": null,
            "usage": {"input_tokens": 1, "output_tokens": 1}
        })
    }

    async fn claude_at(server: &MockServer) -> Claude {
        let client = anthropic::Client::builder().api_key("k").base_url(server.uri()).build().unwrap();
        Claude::new(client, DEFAULT_CLAUDE_MODEL)
    }

    fn req() -> ModelRequest {
        ModelRequest { system: "sys".into(), messages: vec![Message::user(vec![Part::Text("hi".into()), Part::Png(vec![1, 2, 3])])] }
    }

    #[tokio::test]
    async fn sends_image_block_system_and_fallbacks() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .and(header("anthropic-beta", "server-side-fallback-2026-07-01"))
            .and(body_partial_json(json!({
                "model": "claude-opus-5-5",
                "max_tokens": 16000,
                "system": "sys",
                "thinking": {"type": "adaptive"},
                "output_config": {"effort": "medium"},
                "fallbacks": "default",
                "messages": [{"role": "user", "content": [
                    {"type": "text", "text": "hi"},
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AQID"}}
                ]}]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply(json!([{"type": "text", "text": "ok"}]))))
            .expect(1)
            .mount(&server)
            .await;
        assert_eq!(claude_at(&server).await.complete(&req()).await.unwrap(), "ok");
    }

    #[tokio::test]
    async fn keeps_only_text_after_a_fallback_block() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply(json!([
                {"type": "text", "text": "partial-from-refusing-model"},
                {"type": "fallback", "model": "claude-opus-4-8"},
                {"type": "text", "text": "final"}
            ]))))
            .mount(&server)
            .await;
        assert_eq!(claude_at(&server).await.complete(&req()).await.unwrap(), "final");
    }

    #[tokio::test]
    async fn refusal_stop_reason_is_refused_error() {
        let server = MockServer::start().await;
        let mut body = reply(json!([]));
        body["stop_reason"] = json!("refusal");
        Mock::given(method("POST")).respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(&server).await;
        assert!(matches!(claude_at(&server).await.complete(&req()).await, Err(ModelError::Refused(_))));
    }
}
```
The JSON shape of a `fallback` content block may carry more fields than shown. Check the SDK's beta content-block type for `fallback` in `~/.cargo/registry/src/*/anthropic-0.2.*/src/types/beta/` and match the mock to it.

- [ ] **Step 3: Run to verify failure**

Run: `cargo test -p glide-models`
Expected: FAIL (`todo!`).

- [ ] **Step 4: Implement Gemini**

```rust
pub fn build_body(req: &ModelRequest) -> Value {
    let contents: Vec<Value> = req
        .messages
        .iter()
        .map(|m| {
            let role = match m.role {
                Role::User => "user",
                Role::Assistant => "model",
            };
            let parts: Vec<Value> = m
                .parts
                .iter()
                .map(|p| match p {
                    Part::Text(t) => json!({"text": t}),
                    Part::Png(b) => json!({"inlineData": {"mimeType": "image/png", "data": b64(b)}}),
                })
                .collect();
            json!({"role": role, "parts": parts})
        })
        .collect();
    json!({"systemInstruction": {"parts": [{"text": req.system}]}, "contents": contents})
}

pub fn parse_response(v: &Value) -> Result<String, ModelError> {
    if let Some(reason) = v["promptFeedback"]["blockReason"].as_str() {
        return Err(ModelError::Refused(reason.to_string()));
    }
    let parts = v["candidates"][0]["content"]["parts"]
        .as_array()
        .ok_or_else(|| ModelError::BadResponse(format!("no candidate parts: {v}")))?;
    Ok(parts.iter().filter_map(|p| p["text"].as_str()).collect())
}
```
```rust
    async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError> {
        let rb = self
            .http
            .post(format!("{}/v1beta/models/{}:generateContent", self.base_url, self.model))
            .header("x-goog-api-key", &self.api_key)
            .json(&build_body(req));
        parse_response(&send_json(rb).await?)
    }
```

- [ ] **Step 5: Implement Claude with the SDK**

Use the beta Messages endpoint, since it carries `fallbacks`. Names below come from the `anthropic` 0.2 README. Verify each one against `~/.cargo/registry/src/*/anthropic-0.2.*/api.md` and `src/types/beta/messages/`, and let compiler errors guide renames. Where a type has a `Beta` prefix (for example `BetaImageBlockParam`, `BetaTextBlockParam`, `BetaContentBlock`, `BetaStopReason`), use it. Keep the behavior exactly as the tests specify.
```rust
    async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError> {
        use anthropic::types::beta::messages::{
            BetaContentBlockParam, BetaFallbacksParam, BetaImageBlockParam, BetaMessageParam,
            BetaTextBlockParam, BetaThinkingConfigAdaptive, BetaOutputConfig, BetaEffortLevel,
            MessageCreateParams,
        };
        let messages: Vec<BetaMessageParam> = req
            .messages
            .iter()
            .map(|m| {
                let blocks: Vec<BetaContentBlockParam> = m
                    .parts
                    .iter()
                    .map(|p| match p {
                        Part::Text(t) => BetaTextBlockParam::new(t.clone()).into(),
                        Part::Png(b) => BetaImageBlockParam::from_bytes(b, anthropic::types::beta::messages::BetaBase64ImageSourceMediaType::Png).into(),
                    })
                    .collect();
                match m.role {
                    Role::User => BetaMessageParam::user(blocks),
                    Role::Assistant => BetaMessageParam::assistant(blocks),
                }
            })
            .collect();
        let params = MessageCreateParams::new(self.model.clone(), messages, 16000)
            .system(req.system.clone())
            .thinking(BetaThinkingConfigAdaptive::new())
            .output_config(BetaOutputConfig::new().effort(BetaEffortLevel::Medium))
            .add_beta("server-side-fallback-2026-07-01")
            .fallbacks(BetaFallbacksParam::Default);
        let msg = self
            .client
            .beta()
            .messages()
            .create(params)
            .await
            .map_err(|e| ModelError::Http(e.to_string()))?;
        if msg.stop_reason.as_ref().map(|r| format!("{r:?}").to_lowercase()) == Some("refusal".into()) {
            return Err(ModelError::Refused(format!("{:?}", msg.stop_details)));
        }
        // Blocks before a `fallback` block came from the model that refused: keep only what follows.
        let start = msg.content.iter().rposition(|b| b.kind() == "fallback").map_or(0, |i| i + 1);
        let text: String = msg.content[start..]
            .iter()
            .filter_map(|b| b.as_text().map(|t| t.text.clone()))
            .collect();
        Ok(text)
    }
```
If the SDK has no `as_text()`, match on the enum's text variant instead, for example `BetaContentBlock::Text(t) => Some(t.text.clone())` with `_ => None`. Compare `stop_reason` against the enum's `Refusal` variant directly if one exists, rather than using `Debug` strings. Map API errors to `ModelError::Api { status, body }` when the SDK exposes a status code (`CallError::Api(e)`), and other errors to `ModelError::Http`.

Update `crates/glide-models/src/lib.rs`:
```rust
pub mod anthropic;
pub mod gemini;
pub mod openai;

pub use self::anthropic::{Claude, DEFAULT_CLAUDE_MODEL};
pub use gemini::{Gemini, GEMINI_BASE_URL};
pub use openai::OpenAiCompat;
```
The module `anthropic` shadows the crate name inside `glide-models`. Write the external crate as `::anthropic::` inside `src/anthropic.rs` wherever it's ambiguous.

- [ ] **Step 6: Run to verify pass, lint, MSRV check, commit**

```bash
cargo test -p glide-models
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings
rustup toolchain install 1.94.1 --profile minimal && cargo +1.94.1 check --workspace --locked
git add Cargo.toml Cargo.lock .github/workflows/ci.yml README.md crates/glide-models
git commit -m "feat(models): Claude (official SDK, opus-5-5, refusal fallbacks) and Gemini providers; MSRV 1.94.1"
```
Expected: `11 passed`.

---

### Task 5: `glide-safety`: policy, confirmation, audit log

**Files:**
- Create: `crates/glide-safety/Cargo.toml`, `crates/glide-safety/src/{lib.rs,policy.rs,confirm.rs,audit.rs}`

**Interfaces:**
- Consumes: `glide_core::{Action, Key, parse_combo}`.
- Produces:
  - `Risk { Safe, Confirm(String), Deny(String) }`. The `String` holds the reason.
  - `Policy { pub confirm_words: Vec<String>, pub risky_combos: Vec<Vec<Key>> }` with `Default`:
    - words: `delete, remove, send, submit, purchase, buy, pay, transfer, format, shutdown, uninstall`;
    - combos: `alt+f4, ctrl+w, ctrl+q, meta+q, shift+delete, ctrl+alt+delete`.
  - `Policy::classify(&self, thought: &str, action: &Action) -> Risk`:
    - an invalid action → `Deny`;
    - a combo in `risky_combos`, compared order-insensitively → `Confirm`;
    - a confirm word in the thought or in the typed text, matched case-insensitively as a whole word → `Confirm`;
    - otherwise → `Safe`.
  - `trait Confirmer { fn confirm(&mut self, question: &str) -> bool; }`
  - `TerminalConfirmer`: it prints to stderr and reads one line from stdin. It returns false if stdin isn't a terminal.
  - `ScriptedConfirmer { answers: VecDeque<bool>, pub asked: Vec<String> }` with `ScriptedConfirmer::new(answers: Vec<bool>)`.
  - `AuditEntry { pub step: u32, pub thought: String, pub action: Option<Action>, pub risk: String, pub decision: String, pub result: String }` (Serialize).
  - `AuditLog::create(dir: &Path) -> io::Result<AuditLog>`, which creates `dir/audit-<unix_secs>-<pid>.jsonl`.
  - `AuditLog::record(&mut self, e: &AuditEntry) -> io::Result<()>`, which writes one JSON line with `"ts"` (unix secs) added and flushes.
  - `AuditLog::path(&self) -> &Path`.

- [ ] **Step 1: Manifest and lib**

`crates/glide-safety/Cargo.toml`:
```toml
[package]
name = "glide-safety"
description = "Safety policy, confirmations and audit log for the Glide desktop agent"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
repository.workspace = true
authors.workspace = true

[dependencies]
glide-core.workspace = true
serde.workspace = true
serde_json.workspace = true
```

`crates/glide-safety/src/lib.rs`:
```rust
//! What the agent may do, asking the user, and recording what happened.
mod audit;
mod confirm;
mod policy;

pub use audit::{AuditEntry, AuditLog};
pub use confirm::{Confirmer, ScriptedConfirmer, TerminalConfirmer};
pub use policy::{Policy, Risk};
```

- [ ] **Step 2: Write failing tests (policy)**

`crates/glide-safety/src/policy.rs`:
```rust
use glide_core::{parse_combo, Action, Key};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Risk {
    Safe,
    Confirm(String),
    Deny(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub confirm_words: Vec<String>,
    pub risky_combos: Vec<Vec<Key>>,
}

impl Default for Policy {
    fn default() -> Self {
        let words = ["delete", "remove", "send", "submit", "purchase", "buy", "pay", "transfer", "format", "shutdown", "uninstall"];
        let combos = ["alt+f4", "ctrl+w", "ctrl+q", "meta+q", "shift+delete", "ctrl+alt+delete"];
        Policy {
            confirm_words: words.iter().map(|w| w.to_string()).collect(),
            risky_combos: combos.iter().map(|c| parse_combo(c).expect("valid default combo")).collect(),
        }
    }
}

impl Policy {
    pub fn classify(&self, thought: &str, action: &Action) -> Risk {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_core::{MouseButton, Point, Target};

    fn click() -> Action {
        Action::Click { target: Target::Point(Point { x: 1, y: 1 }), button: MouseButton::Left, count: 1 }
    }

    #[test]
    fn plain_click_is_safe() {
        assert_eq!(Policy::default().classify("open the File menu", &click()), Risk::Safe);
    }

    #[test]
    fn confirm_word_in_thought_needs_confirmation() {
        assert!(matches!(Policy::default().classify("Click Send to email Bob", &click()), Risk::Confirm(_)));
    }

    #[test]
    fn words_match_whole_words_only() {
        assert_eq!(Policy::default().classify("open the sender column", &click()), Risk::Safe);
        assert_eq!(Policy::default().classify("click the paycheck tab", &click()), Risk::Safe);
    }

    #[test]
    fn typed_text_is_checked_too() {
        let a = Action::Type { text: "rm -rf and DELETE everything".into() };
        assert!(matches!(Policy::default().classify("typing", &a), Risk::Confirm(_)));
    }

    #[test]
    fn risky_combo_needs_confirmation_regardless_of_order() {
        let a = Action::Key { combo: vec![Key::F(4), Key::Alt] };
        assert!(matches!(Policy::default().classify("close", &a), Risk::Confirm(_)));
        let ok = Action::Key { combo: vec![Key::Ctrl, Key::Char('c')] };
        assert_eq!(Policy::default().classify("copy", &ok), Risk::Safe);
    }

    #[test]
    fn invalid_action_is_denied() {
        let a = Action::Click { target: Target::Point(Point { x: 1, y: 1 }), button: MouseButton::Left, count: 9 };
        assert!(matches!(Policy::default().classify("spam", &a), Risk::Deny(_)));
    }
}
```

- [ ] **Step 3: Write failing tests (confirm + audit)**

`crates/glide-safety/src/confirm.rs`:
```rust
use std::collections::VecDeque;
use std::io::{BufRead, IsTerminal, Write};

/// Asks the human. Implementations must never be driven by model output.
pub trait Confirmer {
    fn confirm(&mut self, question: &str) -> bool;
}

/// Asks on the terminal; refuses when stdin is not interactive.
pub struct TerminalConfirmer;

impl Confirmer for TerminalConfirmer {
    fn confirm(&mut self, question: &str) -> bool {
        let stdin = std::io::stdin();
        if !stdin.is_terminal() {
            eprintln!("glide: refusing \"{question}\" (no interactive terminal to confirm)");
            return false;
        }
        eprint!("\n⚠️  {question}\n   Allow? [y/N] ");
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        if stdin.lock().read_line(&mut line).is_err() {
            return false;
        }
        matches!(line.trim().to_lowercase().as_str(), "y" | "yes")
    }
}

/// Pre-programmed answers, for tests. Answers `false` once the script runs out.
pub struct ScriptedConfirmer {
    answers: VecDeque<bool>,
    pub asked: Vec<String>,
}

impl ScriptedConfirmer {
    pub fn new(answers: Vec<bool>) -> Self {
        ScriptedConfirmer { answers: answers.into(), asked: Vec::new() }
    }
}

impl Confirmer for ScriptedConfirmer {
    fn confirm(&mut self, question: &str) -> bool {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripted_answers_in_order_then_refuses() {
        let mut c = ScriptedConfirmer::new(vec![true, false]);
        assert!(c.confirm("a"));
        assert!(!c.confirm("b"));
        assert!(!c.confirm("c"));
        assert_eq!(c.asked, vec!["a", "b", "c"]);
    }
}
```

`crates/glide-safety/src/audit.rs`:
```rust
use glide_core::Action;
use serde::Serialize;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AuditEntry {
    pub step: u32,
    pub thought: String,
    pub action: Option<Action>,
    pub risk: String,
    pub decision: String,
    pub result: String,
}

/// Append-only JSON Lines log of every agent step.
pub struct AuditLog {
    path: PathBuf,
    file: File,
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl AuditLog {
    pub fn create(dir: &Path) -> io::Result<AuditLog> {
        todo!()
    }
    pub fn record(&mut self, e: &AuditEntry) -> io::Result<()> {
        todo!()
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_one_json_line_per_entry_with_ts() {
        let dir = std::env::temp_dir().join(format!("glide-audit-test-{}", std::process::id()));
        let mut log = AuditLog::create(&dir).unwrap();
        let e = AuditEntry {
            step: 1,
            thought: "t".into(),
            action: Some(Action::Wait { ms: 5 }),
            risk: "safe".into(),
            decision: "allowed".into(),
            result: "ok".into(),
        };
        log.record(&e).unwrap();
        log.record(&AuditEntry { step: 2, action: None, ..e.clone() }).unwrap();
        let text = std::fs::read_to_string(log.path()).unwrap();
        let lines: Vec<serde_json::Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["step"], 1);
        assert_eq!(lines[0]["action"]["type"], "wait");
        assert!(lines[0]["ts"].as_u64().unwrap() > 0);
        assert_eq!(lines[1]["action"], serde_json::Value::Null);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
```

- [ ] **Step 4: Run to verify failure**

Run: `cargo test -p glide-safety`
Expected: FAIL (`todo!`).

- [ ] **Step 5: Implement**

`policy.rs`:
```rust
fn contains_word(haystack: &str, word: &str) -> bool {
    haystack
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w.eq_ignore_ascii_case(word))
}

fn same_keys(a: &[Key], b: &[Key]) -> bool {
    a.len() == b.len() && a.iter().all(|k| b.contains(k))
}

impl Policy {
    pub fn classify(&self, thought: &str, action: &Action) -> Risk {
        if let Err(e) = action.validate() {
            return Risk::Deny(e.to_string());
        }
        if let Action::Key { combo } = action {
            if self.risky_combos.iter().any(|r| same_keys(r, combo)) {
                let names: Vec<String> = combo.iter().map(|k| k.name()).collect();
                return Risk::Confirm(format!("risky key combo {}", names.join("+")));
            }
        }
        let typed = match action {
            Action::Type { text } => text.as_str(),
            _ => "",
        };
        for w in &self.confirm_words {
            if contains_word(thought, w) || contains_word(typed, w) {
                return Risk::Confirm(format!("mentions \"{w}\""));
            }
        }
        Risk::Safe
    }
}
```

`confirm.rs` (ScriptedConfirmer):
```rust
    fn confirm(&mut self, question: &str) -> bool {
        self.asked.push(question.to_string());
        self.answers.pop_front().unwrap_or(false)
    }
```

`audit.rs`:
```rust
    pub fn create(dir: &Path) -> io::Result<AuditLog> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(format!("audit-{}-{}.jsonl", now_secs(), std::process::id()));
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        Ok(AuditLog { path, file })
    }

    pub fn record(&mut self, e: &AuditEntry) -> io::Result<()> {
        let mut v = serde_json::to_value(e).map_err(io::Error::other)?;
        v["ts"] = now_secs().into();
        writeln!(self.file, "{v}")?;
        self.file.flush()
    }
```

- [ ] **Step 6: Run to verify pass, lint, commit**

```bash
cargo test -p glide-safety
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings
git add Cargo.toml Cargo.lock crates/glide-safety
git commit -m "feat(safety): risk policy, local confirmation, JSONL audit log"
```
Expected: `8 passed`.

---

### Task 6: Engine protocol: system prompt and reply parsing

**Files:**
- Create: `crates/glide-engine/src/protocol.rs`
- Modify: `crates/glide-engine/src/lib.rs`, `crates/glide-engine/Cargo.toml` (add `serde`, `serde_json`, `thiserror`)

**Interfaces:**
- Consumes: `glide_core::Action` with its `validate()` (Task 1).
- Produces:
  - `system_prompt(shot_w: u32, shot_h: u32) -> String`. It describes the protocol and every action shape with examples, says that coordinates are pixels in the attached WxH screenshot, and says to reply with exactly one JSON object.
  - `AgentStep { pub thought: String, pub action: Action }` (Deserialize; `thought` defaults to empty).
  - `parse_reply(text: &str) -> Result<AgentStep, ParseError>`. It accepts:
    - bare JSON;
    - JSON inside ```` ```json ```` fences;
    - JSON surrounded by prose. Extraction runs from the first `{` to the last `}`.

    It then runs `action.validate()`.
  - `ParseError(pub String)` (thiserror, Display = the message).

- [ ] **Step 1: Write failing tests**

`crates/glide-engine/src/protocol.rs`:
```rust
use glide_core::Action;
use serde::Deserialize;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AgentStep {
    #[serde(default)]
    pub thought: String,
    pub action: Action,
}

#[derive(Debug, Error, PartialEq, Eq)]
#[error("{0}")]
pub struct ParseError(pub String);

pub fn system_prompt(shot_w: u32, shot_h: u32) -> String {
    todo!()
}

pub fn parse_reply(text: &str) -> Result<AgentStep, ParseError> {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_core::{Key, MouseButton, Point, Target};

    #[test]
    fn parses_bare_json() {
        let s = parse_reply(r#"{"thought":"open menu","action":{"type":"click","target":{"kind":"point","x":10,"y":20}}}"#).unwrap();
        assert_eq!(s.thought, "open menu");
        assert_eq!(s.action, Action::Click { target: Target::Point(Point { x: 10, y: 20 }), button: MouseButton::Left, count: 1 });
    }

    #[test]
    fn parses_fenced_json_with_prose() {
        let text = "Sure! Here is my step:\n```json\n{\"thought\":\"save\",\"action\":{\"type\":\"key\",\"combo\":\"ctrl+s\"}}\n```\nDone.";
        assert_eq!(parse_reply(text).unwrap().action, Action::Key { combo: vec![Key::Ctrl, Key::Char('s')] });
    }

    #[test]
    fn missing_thought_defaults_to_empty() {
        assert_eq!(parse_reply(r#"{"action":{"type":"done","summary":"x"}}"#).unwrap().thought, "");
    }

    #[test]
    fn rejects_no_json_bad_json_and_invalid_actions() {
        assert!(parse_reply("I will click the button").is_err());
        assert!(parse_reply(r#"{"thought":"x","action":{"type":"teleport"}}"#).is_err());
        assert!(parse_reply(r#"{"action":{"type":"wait","ms":999999}}"#).is_err());
    }

    #[test]
    fn prompt_mentions_size_and_every_action_type() {
        let p = system_prompt(1280, 720);
        assert!(p.contains("1280x720"));
        for t in ["\"click\"", "\"type\"", "\"key\"", "\"scroll\"", "\"drag\"", "\"wait\"", "\"done\""] {
            assert!(p.contains(t), "prompt missing {t}");
        }
    }
}
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test -p glide-engine protocol`
Expected: FAIL (`todo!`).

- [ ] **Step 3: Implement**

```rust
pub fn system_prompt(shot_w: u32, shot_h: u32) -> String {
    format!(
        r#"You are Glide, an agent that operates a computer desktop to complete the user's task.
Each turn you receive the task, the steps taken so far, and a fresh screenshot that is {shot_w}x{shot_h} pixels.
Choose exactly ONE next action. Reply with ONE JSON object and nothing else:
{{"thought": "<one short sentence: what you see and why this action>", "action": <action>}}

Coordinates are integer pixels in the attached {shot_w}x{shot_h} screenshot, origin at the top-left.
Actions:
  {{"type": "click", "target": {{"kind": "point", "x": 100, "y": 200}}, "button": "left", "count": 1}}   (button: left|right|middle, count 1-3)
  {{"type": "type", "text": "hello"}}
  {{"type": "key", "combo": "ctrl+s"}}   (keys: ctrl shift alt meta enter tab escape backspace delete space up down left right home end pageup pagedown f1-f12, or a single character)
  {{"type": "scroll", "target": {{"kind": "point", "x": 100, "y": 200}}, "dx": 0, "dy": -3}}   (dy < 0 scrolls up)
  {{"type": "drag", "from": {{"kind": "point", "x": 1, "y": 2}}, "to": {{"kind": "point", "x": 3, "y": 4}}}}
  {{"type": "wait", "ms": 1000}}   (at most 10000)
  {{"type": "done", "summary": "<what was accomplished, or why it cannot be done>"}}

Rules:
- Click the center of the element you mean. Before typing, make sure the right field is focused.
- If the last step did not have the expected effect, try a different approach instead of repeating it.
- If the task is complete, impossible, or needs information you do not have, reply with "done" and explain.
- Never try to bypass a confirmation; the user decides on risky actions."#
    )
}

pub fn parse_reply(text: &str) -> Result<AgentStep, ParseError> {
    let start = text.find('{').ok_or_else(|| ParseError("reply contains no JSON object".into()))?;
    let end = text.rfind('}').ok_or_else(|| ParseError("reply contains no JSON object".into()))?;
    if end < start {
        return Err(ParseError("reply contains no JSON object".into()));
    }
    let step: AgentStep =
        serde_json::from_str(&text[start..=end]).map_err(|e| ParseError(format!("invalid step JSON: {e}")))?;
    step.action.validate().map_err(|e| ParseError(e.to_string()))?;
    Ok(step)
}
```
In `lib.rs`, add `mod protocol;` and `pub use protocol::{parse_reply, system_prompt, AgentStep, ParseError};`.

- [ ] **Step 4: Run to verify pass, lint, commit**

```bash
cargo test -p glide-engine
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings
git add Cargo.lock crates/glide-engine
git commit -m "feat(engine): model protocol (system prompt, tolerant reply parsing)"
```

---

### Task 7: The agent loop

**Files:**
- Create: `crates/glide-engine/src/agent.rs`, `crates/glide-engine/tests/loop.rs`
- Modify: `crates/glide-engine/src/lib.rs`, `crates/glide-engine/Cargo.toml` (add `glide-input`, `glide-models`, `glide-safety`, `tokio`, `async-trait`; dev: `glide-input` and `tokio` with `macros`)

**Interfaces:**
- Consumes:
  - `Capturer`, `Screen` and `FakeCapturer` (Task 2);
  - `InputDriver` and `RecordingDriver` (Phase 0);
  - `ModelProvider`, `ModelRequest`, `Message`, `Part` and `ModelError` (Task 3);
  - `Policy`, `Risk`, `Confirmer`, `AuditLog` and `AuditEntry` (Task 5);
  - `system_prompt` and `parse_reply` (Task 6);
  - `ShotMap` and `map_action` (Task 2).
- Produces:
  - `AgentOptions { pub max_steps: u32, pub max_side: u32, pub history: usize }`. Default: 30, 1280, 8.
  - `StepRecord { pub step: u32, pub thought: String, pub action: Action, pub decision: String, pub result: String }` (Debug, Clone).
  - `Outcome { Done(String), MaxSteps, Cancelled }` (Debug, PartialEq).
  - `EngineError { Capture(String), Model(ModelError), BadModelOutput(String) }` (thiserror).
  - `Agent<'a>` with pub fields:
    - `capturer: &'a dyn Capturer`
    - `input: &'a mut dyn InputDriver`
    - `model: &'a dyn ModelProvider`
    - `policy: &'a Policy`
    - `confirmer: &'a mut dyn Confirmer`
    - `audit: Option<&'a mut AuditLog>`
    - `cancel: Arc<AtomicBool>`
    - `options: AgentOptions`
    - `on_step: &'a mut dyn FnMut(&StepRecord)`
  - `Agent::run(&mut self, task: &str) -> Result<Outcome, EngineError>` (async).

Loop contract (the tests pin it):
1. Before each step, a set `cancel` → `Ok(Outcome::Cancelled)`.
2. Capture → downscale to `max_side` → PNG → `ShotMap`.
3. Request: `system_prompt(shot_w, shot_h)` plus ONE user message, `[Text(task + last `history` step summaries), Png]`.
4. Parse the reply. On a `ParseError`, re-ask ONCE with an added text part: `Your previous reply was invalid (<err>). Reply with only the JSON object.` A second failure → `Err(BadModelOutput)`.
5. `Done { summary }` → record it, then `Ok(Outcome::Done(summary))`.
6. `policy.classify(thought, &action)`:
   - `Deny(r)` → do not execute; decision `denied: r`.
   - `Confirm(r)` → `confirmer.confirm("<thought> — <action json> (<r>)")`. Yes → execute with decision `confirmed`. No → decision `declined by user`, not executed.
   - `Safe` → execute with decision `allowed`.
7. Execute:
   - `Wait { ms }` is handled by the engine. It sleeps in 50 ms slices, checking `cancel`, and is never sent to the input driver.
   - Every other action goes to `input.perform(&map_action(&action, &map))`.
   - The result is `ok` or `error: <e>`. An input error does NOT end the loop; the model sees it next step.
8. Each step → `on_step(&record)`, and, when `audit` is present, an `AuditEntry`.
9. After `max_steps` → `Ok(Outcome::MaxSteps)`.

- [ ] **Step 1: Write failing integration tests**

`crates/glide-engine/tests/loop.rs`:
```rust
use async_trait::async_trait;
use glide_capture::FakeCapturer;
use glide_core::{Action, MouseButton, Point, Target};
use glide_engine::{Agent, AgentOptions, EngineError, Outcome, StepRecord};
use glide_input::RecordingDriver;
use glide_models::{ModelError, ModelProvider, ModelRequest, Part};
use glide_safety::{Policy, ScriptedConfirmer};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Returns canned replies in order and records every request.
struct Scripted {
    replies: Mutex<Vec<String>>,
    requests: Mutex<Vec<ModelRequest>>,
}

impl Scripted {
    fn new(replies: &[&str]) -> Self {
        Scripted { replies: Mutex::new(replies.iter().rev().map(|s| s.to_string()).collect()), requests: Mutex::new(vec![]) }
    }
}

#[async_trait]
impl ModelProvider for Scripted {
    fn name(&self) -> &str {
        "scripted"
    }
    async fn complete(&self, req: &ModelRequest) -> Result<String, ModelError> {
        self.requests.lock().unwrap().push(req.clone());
        self.replies.lock().unwrap().pop().ok_or(ModelError::BadResponse("script exhausted".into()))
    }
}

const CLICK: &str = r#"{"thought":"click it","action":{"type":"click","target":{"kind":"point","x":640,"y":360}}}"#;
const DONE: &str = r#"{"thought":"finished","action":{"type":"done","summary":"all good"}}"#;

struct Harness {
    capturer: FakeCapturer,
    input: RecordingDriver,
    policy: Policy,
    confirmer: ScriptedConfirmer,
    cancel: Arc<AtomicBool>,
    steps: Vec<StepRecord>,
}

impl Harness {
    fn new(confirm_answers: Vec<bool>) -> Self {
        Harness {
            capturer: FakeCapturer::solid(2560, 1440),
            input: RecordingDriver::new(),
            policy: Policy::default(),
            confirmer: ScriptedConfirmer::new(confirm_answers),
            cancel: Arc::new(AtomicBool::new(false)),
            steps: vec![],
        }
    }

    async fn run(&mut self, model: &Scripted, max_steps: u32) -> Result<Outcome, EngineError> {
        let steps = &mut self.steps;
        let mut on_step = |r: &StepRecord| steps.push(r.clone());
        let mut agent = Agent {
            capturer: &self.capturer,
            input: &mut self.input,
            model,
            policy: &self.policy,
            confirmer: &mut self.confirmer,
            audit: None,
            cancel: self.cancel.clone(),
            options: AgentOptions { max_steps, ..AgentOptions::default() },
            on_step: &mut on_step,
        };
        agent.run("open the menu").await
    }
}

#[tokio::test]
async fn clicks_with_mapped_coordinates_then_finishes() {
    let model = Scripted::new(&[CLICK, DONE]);
    let mut h = Harness::new(vec![]);
    assert_eq!(h.run(&model, 10).await.unwrap(), Outcome::Done("all good".into()));
    // 2560x1440 screen downscaled to 1280x720: (640,360) in the shot is (1280,720) on screen.
    assert_eq!(
        h.input.performed,
        vec![Action::Click { target: Target::Point(Point { x: 1280, y: 720 }), button: MouseButton::Left, count: 1 }]
    );
    assert_eq!(h.steps.len(), 2);
    assert_eq!(h.steps[0].decision, "allowed");
    assert_eq!(h.steps[0].result, "ok");
}

#[tokio::test]
async fn request_has_prompt_task_history_and_screenshot() {
    let model = Scripted::new(&[CLICK, DONE]);
    let mut h = Harness::new(vec![]);
    h.run(&model, 10).await.unwrap();
    let reqs = model.requests.lock().unwrap();
    assert!(reqs[0].system.contains("1280x720"));
    let parts = &reqs[1].messages[0].parts;
    let text = match &parts[0] {
        Part::Text(t) => t.clone(),
        other => panic!("expected text first, got {other:?}"),
    };
    assert!(text.contains("open the menu"));
    assert!(text.contains("click it"), "history should include the previous thought: {text}");
    assert!(matches!(parts[1], Part::Png(ref b) if b.starts_with(b"\x89PNG")));
}

#[tokio::test]
async fn reasks_once_on_bad_json_then_errors() {
    let model = Scripted::new(&["no json here", DONE]);
    let mut h = Harness::new(vec![]);
    assert_eq!(h.run(&model, 10).await.unwrap(), Outcome::Done("all good".into()));
    let reqs = model.requests.lock().unwrap();
    assert!(matches!(reqs[1].messages[0].parts.last(), Some(Part::Text(t)) if t.contains("previous reply was invalid")));

    let model = Scripted::new(&["nope", "still nope"]);
    let mut h = Harness::new(vec![]);
    assert!(matches!(h.run(&model, 10).await, Err(EngineError::BadModelOutput(_))));
}

#[tokio::test]
async fn risky_action_declined_is_not_executed() {
    let send = r#"{"thought":"click Send to email it","action":{"type":"click","target":{"kind":"point","x":1,"y":1}}}"#;
    let model = Scripted::new(&[send, DONE]);
    let mut h = Harness::new(vec![false]);
    h.run(&model, 10).await.unwrap();
    assert!(h.input.performed.is_empty());
    assert_eq!(h.confirmer.asked.len(), 1);
    assert_eq!(h.steps[0].decision, "declined by user");
}

#[tokio::test]
async fn risky_action_confirmed_is_executed() {
    let send = r#"{"thought":"click Send to email it","action":{"type":"click","target":{"kind":"point","x":1,"y":1}}}"#;
    let model = Scripted::new(&[send, DONE]);
    let mut h = Harness::new(vec![true]);
    h.run(&model, 10).await.unwrap();
    assert_eq!(h.input.performed.len(), 1);
    assert_eq!(h.steps[0].decision, "confirmed");
}

#[tokio::test]
async fn wait_is_handled_by_engine_not_driver() {
    let wait = r#"{"thought":"let it load","action":{"type":"wait","ms":60}}"#;
    let model = Scripted::new(&[wait, DONE]);
    let mut h = Harness::new(vec![]);
    h.run(&model, 10).await.unwrap();
    assert!(h.input.performed.is_empty());
    assert_eq!(h.steps[0].result, "ok");
}

#[tokio::test]
async fn stops_at_max_steps_and_on_cancel() {
    let model = Scripted::new(&[CLICK, CLICK, CLICK]);
    let mut h = Harness::new(vec![]);
    assert_eq!(h.run(&model, 2).await.unwrap(), Outcome::MaxSteps);
    assert_eq!(h.input.performed.len(), 2);

    let model = Scripted::new(&[CLICK]);
    let mut h = Harness::new(vec![]);
    h.cancel.store(true, Ordering::SeqCst);
    assert_eq!(h.run(&model, 10).await.unwrap(), Outcome::Cancelled);
    assert!(model.requests.lock().unwrap().is_empty());
}
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test -p glide-engine --test loop`
Expected: compile errors, since `Agent` etc. don't exist yet.

- [ ] **Step 3: Implement**

`crates/glide-engine/Cargo.toml`, `[dependencies]` additions:
```toml
glide-input.workspace = true
glide-models.workspace = true
glide-safety.workspace = true
serde.workspace = true
serde_json.workspace = true
thiserror.workspace = true
tokio.workspace = true

[dev-dependencies]
async-trait.workspace = true
tokio.workspace = true
```

`crates/glide-engine/src/agent.rs`:
```rust
use crate::{map_action, parse_reply, system_prompt, AgentStep, ShotMap};
use glide_capture::Capturer;
use glide_core::Action;
use glide_input::InputDriver;
use glide_models::{Message, ModelError, ModelProvider, ModelRequest, Part};
use glide_safety::{AuditEntry, AuditLog, Confirmer, Policy, Risk};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Clone, Copy)]
pub struct AgentOptions {
    pub max_steps: u32,
    pub max_side: u32,
    pub history: usize,
}

impl Default for AgentOptions {
    fn default() -> Self {
        AgentOptions { max_steps: 30, max_side: 1280, history: 8 }
    }
}

#[derive(Debug, Clone)]
pub struct StepRecord {
    pub step: u32,
    pub thought: String,
    pub action: Action,
    pub decision: String,
    pub result: String,
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Done(String),
    MaxSteps,
    Cancelled,
}

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("screen capture failed: {0}")]
    Capture(String),
    #[error(transparent)]
    Model(#[from] ModelError),
    #[error("model output unusable after retry: {0}")]
    BadModelOutput(String),
}

pub struct Agent<'a> {
    pub capturer: &'a dyn Capturer,
    pub input: &'a mut dyn InputDriver,
    pub model: &'a dyn ModelProvider,
    pub policy: &'a Policy,
    pub confirmer: &'a mut dyn Confirmer,
    pub audit: Option<&'a mut AuditLog>,
    pub cancel: Arc<AtomicBool>,
    pub options: AgentOptions,
    pub on_step: &'a mut dyn FnMut(&StepRecord),
}

impl Agent<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    fn task_text(task: &str, history: &[StepRecord]) -> String {
        let mut s = format!("Task: {task}\n");
        if history.is_empty() {
            s.push_str("No steps taken yet.\n");
        } else {
            s.push_str("Recent steps (oldest first):\n");
            for r in history {
                let action = serde_json::to_string(&r.action).unwrap_or_default();
                s.push_str(&format!("{}. {} -> {} [{}; {}]\n", r.step, r.thought, action, r.decision, r.result));
            }
        }
        s.push_str("The current screenshot is attached. What is the next action?");
        s
    }

    async fn ask(&self, system: &str, text: String, png: Vec<u8>) -> Result<AgentStep, EngineError> {
        let mut parts = vec![Part::Text(text), Part::Png(png)];
        let req = ModelRequest { system: system.to_string(), messages: vec![Message::user(parts.clone())] };
        let reply = self.model.complete(&req).await?;
        match parse_reply(&reply) {
            Ok(step) => Ok(step),
            Err(first) => {
                parts.push(Part::Text(format!(
                    "Your previous reply was invalid ({first}). Reply with only the JSON object."
                )));
                let req = ModelRequest { system: system.to_string(), messages: vec![Message::user(parts)] };
                let reply = self.model.complete(&req).await?;
                parse_reply(&reply).map_err(|e| EngineError::BadModelOutput(e.to_string()))
            }
        }
    }

    async fn sleep_cancellable(&self, ms: u64) {
        let mut left = ms;
        while left > 0 && !self.cancelled() {
            let slice = left.min(50);
            tokio::time::sleep(Duration::from_millis(slice)).await;
            left -= slice;
        }
    }

    fn report(&mut self, rec: StepRecord, risk: &str) {
        if let Some(log) = self.audit.as_deref_mut() {
            let entry = AuditEntry {
                step: rec.step,
                thought: rec.thought.clone(),
                action: Some(rec.action.clone()),
                risk: risk.to_string(),
                decision: rec.decision.clone(),
                result: rec.result.clone(),
            };
            if let Err(e) = log.record(&entry) {
                eprintln!("glide: audit log write failed: {e}");
            }
        }
        (self.on_step)(&rec);
    }

    pub async fn run(&mut self, task: &str) -> Result<Outcome, EngineError> {
        let mut history: Vec<StepRecord> = Vec::new();
        for step in 1..=self.options.max_steps {
            if self.cancelled() {
                return Ok(Outcome::Cancelled);
            }
            let screen = self.capturer.capture_primary().map_err(|e| EngineError::Capture(e.to_string()))?;
            let shot = screen.frame.downscale_to_max(self.options.max_side);
            let map = ShotMap::new(&screen, shot.width, shot.height);
            let png = shot.to_png().map_err(|e| EngineError::Capture(e.to_string()))?;
            let system = system_prompt(shot.width, shot.height);
            let start = history.len().saturating_sub(self.options.history);
            let AgentStep { thought, action } = self.ask(&system, Self::task_text(task, &history[start..]), png).await?;

            if let Action::Done { summary } = &action {
                let summary = summary.clone();
                self.report(
                    StepRecord { step, thought, action, decision: "done".into(), result: "ok".into() },
                    "safe",
                );
                return Ok(Outcome::Done(summary));
            }

            let risk = self.policy.classify(&thought, &action);
            let (decision, execute) = match &risk {
                Risk::Safe => ("allowed".to_string(), true),
                Risk::Deny(r) => (format!("denied: {r}"), false),
                Risk::Confirm(r) => {
                    let json = serde_json::to_string(&action).unwrap_or_default();
                    if self.confirmer.confirm(&format!("{thought} — {json} ({r})")) {
                        ("confirmed".to_string(), true)
                    } else {
                        ("declined by user".to_string(), false)
                    }
                }
            };

            let result = if !execute {
                "not executed".to_string()
            } else if let Action::Wait { ms } = action {
                self.sleep_cancellable(ms).await;
                "ok".to_string()
            } else {
                match self.input.perform(&map_action(&action, &map)) {
                    Ok(()) => "ok".to_string(),
                    Err(e) => format!("error: {e}"),
                }
            };

            let risk_label = match &risk {
                Risk::Safe => "safe".to_string(),
                Risk::Confirm(r) => format!("confirm: {r}"),
                Risk::Deny(r) => format!("deny: {r}"),
            };
            let rec = StepRecord { step, thought, action, decision, result };
            history.push(rec.clone());
            self.report(rec, &risk_label);
        }
        Ok(Outcome::MaxSteps)
    }
}
```
Update `crates/glide-engine/src/lib.rs`:
```rust
//! Glide's agent loop: prompt, reply parsing, coordinate mapping, execution.
mod agent;
mod coords;
mod protocol;

pub use agent::{Agent, AgentOptions, EngineError, Outcome, StepRecord};
pub use coords::{map_action, ShotMap};
pub use protocol::{parse_reply, system_prompt, AgentStep, ParseError};
```

- [ ] **Step 4: Run to verify pass, lint, commit**

```bash
cargo test -p glide-engine
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings
git add Cargo.lock crates/glide-engine
git commit -m "feat(engine): observe-decide-confirm-act agent loop with cancel, retry, audit"
```
Expected: the 7 loop tests pass, plus the earlier unit tests.

---

### Task 8: `glide do`: config, provider selection, kill switch

**Files:**
- Create: `crates/glide/src/config.rs`
- Modify: `crates/glide/Cargo.toml`, `crates/glide/src/cli.rs`, `crates/glide/src/main.rs`, `crates/glide/tests/cli.rs`

**Interfaces:**
- Consumes: everything above. Specifically:
  - `Agent`, `AgentOptions`, `Outcome` and `StepRecord`;
  - `OpenAiCompat`, `Claude`, `Gemini`, `DEFAULT_CLAUDE_MODEL` and `GEMINI_BASE_URL`;
  - `Policy`, `TerminalConfirmer` and `AuditLog`;
  - `XcapCapturer`, `EnigoDriver` and `RecordingDriver`.
- Produces:
  - `config::Provider { Ollama, Openai, Anthropic, Gemini }` (clap `ValueEnum` and serde, lowercase).
  - `config::Config { model: ModelConfig, safety: SafetyConfig }` (serde with defaults):
    - `ModelConfig { provider: Provider, model: Option<String>, base_url: Option<String>, api_key: Option<String> }`
    - `SafetyConfig { confirm_words: Option<Vec<String>>, max_steps: u32 }` (default 30)
  - `config::load(path: Option<&Path>) -> anyhow::Result<Config>`:
    - an explicit path must exist;
    - with no path, it uses `<config_dir>/glide/config.toml` from `directories::ProjectDirs::from("dev", "glide", "glide")`, and a missing file gives defaults.
  - `config::resolve(cfg: &ModelConfig) -> anyhow::Result<Resolved>`, with `Resolved { provider, model: String, base_url: String, api_key: Option<String> }`:

    | Provider | Default model | Default base URL | Key env var |
    |---|---|---|---|
    | ollama | `qwen2.5vl:7b` | `http://localhost:11434/v1` | none |
    | openai | **required** | `https://api.openai.com/v1` | `OPENAI_API_KEY` |
    | anthropic | `claude-opus-5-5` | SDK default | none (SDK `from_env`) |
    | gemini | **required** | `GEMINI_BASE_URL` | `GEMINI_API_KEY` |

    `GLIDE_API_KEY` overrides every provider's key. A missing required model or key is an error that says how to set it.
  - `config::build_provider(r: &Resolved) -> anyhow::Result<Box<dyn ModelProvider>>`. For anthropic: an api_key → `Client::builder().api_key(k).build()`; otherwise `Claude::from_env`.
  - CLI: `glide do <TASK> [--provider P] [--model M] [--base-url U] [--max-steps N] [--config PATH]`. Global `--dry-run` applies: the loop runs with real capture and model but a `RecordingDriver`, so nothing on the desktop changes.
  - The audit log goes to `<data_dir>/glide/audit/`, from `ProjectDirs::data_dir()`.
  - Ctrl+C (`ctrlc`) sets the cancel flag. A second Ctrl+C exits immediately with code 130.
  - Each step prints to stderr: `[3] <thought>\n    -> <action json>  (<decision>: <result>)`.
  - Exit code: 0 on Done, 2 on MaxSteps, 130 on Cancelled, and 1 on error (via anyhow).

- [ ] **Step 1: Write failing tests**

Unit tests at the bottom of `crates/glide/src/config.rs`. Write the file with the types first and `todo!()` bodies for `load`, `resolve` and `build_provider`:
```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn mc(provider: Provider) -> ModelConfig {
        ModelConfig { provider, model: None, base_url: None, api_key: None }
    }

    #[test]
    fn defaults_to_local_ollama() {
        let c = Config::default();
        let r = resolve(&c.model).unwrap();
        assert_eq!(r.provider, Provider::Ollama);
        assert_eq!(r.model, "qwen2.5vl:7b");
        assert_eq!(r.base_url, "http://localhost:11434/v1");
        assert_eq!(c.safety.max_steps, 30);
    }

    #[test]
    fn anthropic_defaults_to_opus_5_5() {
        assert_eq!(resolve(&mc(Provider::Anthropic)).unwrap().model, "claude-opus-5-5");
    }

    #[test]
    fn openai_and_gemini_require_a_model() {
        let e = resolve(&mc(Provider::Openai)).unwrap_err().to_string();
        assert!(e.contains("--model"), "{e}");
        assert!(resolve(&mc(Provider::Gemini)).is_err());
    }

    #[test]
    fn explicit_key_and_base_url_win() {
        let mut m = mc(Provider::Openai);
        m.model = Some("gpt-x".into());
        m.base_url = Some("https://api.deepseek.com/v1".into());
        m.api_key = Some("k".into());
        let r = resolve(&m).unwrap();
        assert_eq!((r.base_url.as_str(), r.api_key.as_deref()), ("https://api.deepseek.com/v1", Some("k")));
    }

    #[test]
    fn parses_toml_file() {
        let dir = std::env::temp_dir().join(format!("glide-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.toml");
        std::fs::write(&p, "[model]\nprovider = \"anthropic\"\n\n[safety]\nmax_steps = 5\nconfirm_words = [\"wire\"]\n").unwrap();
        let c = load(Some(&p)).unwrap();
        assert_eq!(c.model.provider, Provider::Anthropic);
        assert_eq!(c.safety.max_steps, 5);
        assert_eq!(c.safety.confirm_words, Some(vec!["wire".to_string()]));
        assert!(load(Some(&dir.join("missing.toml"))).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
```
These tests must not depend on the ambient `OPENAI_API_KEY`, `GEMINI_API_KEY` or `GLIDE_API_KEY`. `resolve` reads the env only when `api_key` is `None`, and none of these assertions check an env-derived key.

Add to `crates/glide/tests/cli.rs`:
```rust
#[test]
fn do_help_lists_provider_options() {
    glide()
        .args(["do", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--provider"))
        .stdout(predicate::str::contains("ollama"))
        .stdout(predicate::str::contains("anthropic"));
}

#[test]
fn do_with_missing_required_model_fails_cleanly() {
    glide()
        .args(["--dry-run", "do", "x", "--provider", "openai"])
        .env_remove("GLIDE_API_KEY")
        .assert()
        .failure()
        .stderr(predicate::str::contains("--model"));
}
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test -p glide-agent`
Expected: FAIL. There's no `do` subcommand yet, and the config tests panic with `todo!`.

- [ ] **Step 3: Implement**

`crates/glide/Cargo.toml` `[dependencies]` additions:
```toml
glide-engine.workspace = true
glide-models.workspace = true
glide-safety.workspace = true
anthropic.workspace = true
tokio.workspace = true
serde.workspace = true
toml.workspace = true
directories.workspace = true
ctrlc.workspace = true
```

`crates/glide/src/config.rs`:
```rust
use anyhow::{anyhow, bail, Context, Result};
use glide_models::{Claude, Gemini, ModelProvider, OpenAiCompat, DEFAULT_CLAUDE_MODEL, GEMINI_BASE_URL};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, clap::ValueEnum, Default)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Ollama,
    Openai,
    Anthropic,
    Gemini,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ModelConfig {
    pub provider: Provider,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SafetyConfig {
    pub confirm_words: Option<Vec<String>>,
    pub max_steps: u32,
}

impl Default for SafetyConfig {
    fn default() -> Self {
        SafetyConfig { confirm_words: None, max_steps: 30 }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    pub model: ModelConfig,
    pub safety: SafetyConfig,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub provider: Provider,
    pub model: String,
    pub base_url: String,
    pub api_key: Option<String>,
}

pub fn dirs() -> Option<directories::ProjectDirs> {
    directories::ProjectDirs::from("dev", "glide", "glide")
}

pub fn default_config_path() -> Option<PathBuf> {
    dirs().map(|d| d.config_dir().join("config.toml"))
}

pub fn load(path: Option<&Path>) -> Result<Config> {
    let (path, required) = match path {
        Some(p) => (p.to_path_buf(), true),
        None => match default_config_path() {
            Some(p) => (p, false),
            None => return Ok(Config::default()),
        },
    };
    if !path.exists() {
        if required {
            bail!("config file not found: {}", path.display());
        }
        return Ok(Config::default());
    }
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

fn env_key(var: &str) -> Option<String> {
    std::env::var("GLIDE_API_KEY").ok().or_else(|| std::env::var(var).ok()).filter(|k| !k.is_empty())
}

pub fn resolve(cfg: &ModelConfig) -> Result<Resolved> {
    let need_model = |name: &str| {
        cfg.model.clone().ok_or_else(|| {
            anyhow!("provider {name} needs a model: pass --model <name> or set model in config.toml")
        })
    };
    let (model, base_url, api_key) = match cfg.provider {
        Provider::Ollama => (
            cfg.model.clone().unwrap_or_else(|| "qwen2.5vl:7b".into()),
            cfg.base_url.clone().unwrap_or_else(|| "http://localhost:11434/v1".into()),
            cfg.api_key.clone(),
        ),
        Provider::Openai => (
            need_model("openai")?,
            cfg.base_url.clone().unwrap_or_else(|| "https://api.openai.com/v1".into()),
            cfg.api_key.clone().or_else(|| env_key("OPENAI_API_KEY")),
        ),
        Provider::Anthropic => (
            cfg.model.clone().unwrap_or_else(|| DEFAULT_CLAUDE_MODEL.into()),
            cfg.base_url.clone().unwrap_or_default(),
            cfg.api_key.clone().or_else(|| std::env::var("GLIDE_API_KEY").ok()),
        ),
        Provider::Gemini => (
            need_model("gemini")?,
            cfg.base_url.clone().unwrap_or_else(|| GEMINI_BASE_URL.into()),
            cfg.api_key.clone().or_else(|| env_key("GEMINI_API_KEY")),
        ),
    };
    Ok(Resolved { provider: cfg.provider, model, base_url, api_key })
}

pub fn build_provider(r: &Resolved) -> Result<Box<dyn ModelProvider>> {
    Ok(match r.provider {
        Provider::Ollama | Provider::Openai => {
            if r.provider == Provider::Openai && r.api_key.is_none() {
                bail!("no API key: set OPENAI_API_KEY (or GLIDE_API_KEY), or api_key in config.toml");
            }
            Box::new(OpenAiCompat::new(&r.base_url, r.api_key.clone(), &r.model))
        }
        Provider::Anthropic => match &r.api_key {
            Some(k) => {
                let mut b = anthropic::Client::builder().api_key(k.clone());
                if !r.base_url.is_empty() {
                    b = b.base_url(r.base_url.clone());
                }
                Box::new(Claude::new(b.build().map_err(|e| anyhow!("{e}"))?, &r.model))
            }
            None => Box::new(
                Claude::from_env(&r.model)
                    .map_err(|e| anyhow!("{e}. Run `ant auth login` or set ANTHROPIC_API_KEY"))?,
            ),
        },
        Provider::Gemini => {
            let key = r.api_key.clone().ok_or_else(|| anyhow!("no API key: set GEMINI_API_KEY (or GLIDE_API_KEY)"))?;
            Box::new(Gemini::new(&r.base_url, key, &r.model))
        }
    })
}
```

`crates/glide/src/cli.rs`:
- Add a variant to `Command`:
```rust
    /// Let the AI do a task on your desktop, e.g. glide do "open the calculator".
    Do {
        /// What you want done, in plain words.
        task: String,
        #[arg(long, value_enum)]
        provider: Option<crate::config::Provider>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long)]
        max_steps: Option<u32>,
        /// Config file (default: <config dir>/glide/config.toml).
        #[arg(long)]
        config: Option<std::path::PathBuf>,
    },
```
- In `to_action`, make `Command::Do { .. } => return Ok(None),` sit next to `Shot`.

`crates/glide/src/main.rs`: add `mod config;` and change `fn main()` to:
```rust
#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Command::Do { task, provider, model, base_url, max_steps, config } = &cli.command {
        let code = run_do(cli.dry_run, task, *provider, model.clone(), base_url.clone(), *max_steps, config.as_deref()).await?;
        std::process::exit(code);
    }
    // ... existing shot / input-action code unchanged ...
}

async fn run_do(
    dry_run: bool,
    task: &str,
    provider: Option<config::Provider>,
    model: Option<String>,
    base_url: Option<String>,
    max_steps: Option<u32>,
    config_path: Option<&std::path::Path>,
) -> Result<i32> {
    use glide_engine::{Agent, AgentOptions, Outcome, StepRecord};
    use glide_input::RecordingDriver;
    use glide_safety::{AuditLog, Policy, TerminalConfirmer};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let mut cfg = config::load(config_path)?;
    if let Some(p) = provider {
        cfg.model.provider = p;
    }
    if model.is_some() {
        cfg.model.model = model;
    }
    if base_url.is_some() {
        cfg.model.base_url = base_url;
    }
    let resolved = config::resolve(&cfg.model)?;
    let provider = config::build_provider(&resolved)?;

    let mut policy = Policy::default();
    if let Some(words) = cfg.safety.confirm_words.clone() {
        policy.confirm_words = words;
    }

    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    ctrlc::set_handler(move || {
        if flag.swap(true, Ordering::SeqCst) {
            std::process::exit(130);
        }
        eprintln!("\nglide: stopping after the current step (Ctrl+C again to quit now)");
    })?;

    let mut audit = match config::dirs() {
        Some(d) => AuditLog::create(&d.data_dir().join("audit")).ok(),
        None => None,
    };
    if let Some(a) = &audit {
        eprintln!("glide: audit log {}", a.path().display());
    }
    eprintln!("glide: {:?} / {} {}", resolved.provider, resolved.model, if dry_run { "(dry run: no input sent)" } else { "" });

    let mut real_input;
    let mut dry_input = RecordingDriver::new();
    let input: &mut dyn InputDriver = if dry_run {
        &mut dry_input
    } else {
        real_input = EnigoDriver::new()?;
        &mut real_input
    };
    let mut confirmer = TerminalConfirmer;
    let mut on_step = |r: &StepRecord| {
        let json = serde_json::to_string(&r.action).unwrap_or_default();
        eprintln!("[{}] {}\n    -> {}  ({}: {})", r.step, r.thought, json, r.decision, r.result);
    };
    let mut agent = Agent {
        capturer: &XcapCapturer,
        input,
        model: provider.as_ref(),
        policy: &policy,
        confirmer: &mut confirmer,
        audit: audit.as_mut(),
        cancel,
        options: AgentOptions { max_steps: max_steps.unwrap_or(cfg.safety.max_steps), ..AgentOptions::default() },
        on_step: &mut on_step,
    };
    Ok(match agent.run(task).await? {
        Outcome::Done(summary) => {
            println!("{summary}");
            0
        }
        Outcome::MaxSteps => {
            eprintln!("glide: stopped after the step limit without finishing");
            2
        }
        Outcome::Cancelled => 130,
    })
}
```
Keep the existing code paths for shot and input actions. Remove the `expect` in favor of matching on `to_action()?`: `None` is unreachable after the `Shot` and `Do` early returns, so turn it into `bail!("internal: no action")`.

- [ ] **Step 4: Run to verify pass, lint, commit**

```bash
cargo test --workspace
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings
git add Cargo.lock crates/glide
git commit -m "feat(cli): glide do — config file, provider selection, Ctrl+C kill switch, audit log"
```
Do NOT run `glide do` without `--dry-run`, and not with `--dry-run` either in automation: it captures the real screen and calls a real model.

---

### Task 9: Docs for `glide do`

**Files:**
- Modify: `README.md`, `CHANGELOG.md`, `assets/terminal.svg`

**Interfaces:**
- Consumes: the CLI from Task 8.
- Produces: user-facing docs. There is no release tag: v0.2.0 waits for native Wayland support, which is a separate plan.

- [ ] **Step 1: README**

In `README.md`:
1. Change the status callout to:
   > **Status: v0.2 in development.** `glide do "..."` (the AI agent loop) works on Windows, macOS and Linux X11. Native Wayland is next, before the v0.2.0 release. Items marked 🚧 are planned.
2. In "Why Glide?", change the 🧠 **Any model** and 🛡️ **Safe by design** bullets from `🚧 v0.2` to `✅ (main branch)`. Leave the kill-switch *hotkey* bullet text saying "Ctrl+C to stop", since a global hotkey comes with the v0.5 UI.
3. In the comparison table, change "Bring any model, incl. local Ollama" from `🚧 v0.2` to `✅`.
4. Add a section after "Usage (v0.1)", titled `## Let the AI drive (glide do)`:
````markdown
## Let the AI drive (`glide do`)

```bash
# 100% local with Ollama (default): needs a vision model
ollama pull qwen2.5vl:7b
glide do "open the calculator and compute 12*34"

# Claude (default model claude-opus-5-5); sign in with `ant auth login` or set ANTHROPIC_API_KEY
glide do "rename the files on the desktop to lowercase" --provider anthropic

# Any OpenAI-compatible API: OpenAI, DeepSeek, OpenRouter, vLLM, LM Studio
OPENAI_API_KEY=... glide do "..." --provider openai --model <vision-model>
glide do "..." --provider openai --base-url https://api.deepseek.com/v1 --model <model>

# Gemini
GEMINI_API_KEY=... glide do "..." --provider gemini --model <gemini-model>

# See what it would do without touching mouse/keyboard
glide --dry-run do "..."
```

How it stays safe:
- Before any risky step (words like *delete, send, purchase*, or keys like `alt+f4`), Glide stops and asks **you** in the terminal. The model can't answer for you.
- **Ctrl+C** stops after the current step; press it twice to quit immediately.
- Every step is written to an audit log (path printed at start).
- The step limit defaults to 30 (`--max-steps`).

Optional config file at `~/.config/glide/config.toml` (Linux; `glide do --help` shows the flags):
```toml
[model]
provider = "anthropic"   # ollama | openai | anthropic | gemini
# model = "claude-opus-5-5"
# base_url = "..."

[safety]
max_steps = 30
# confirm_words = ["delete", "send", "purchase"]
```
````

- [ ] **Step 2: Terminal screenshot uses the new key format**

In `assets/terminal.svg`, replace the text `{"type":"key","combo":["ctrl","shift",{"char":"s"}]}` with `{"type":"key","combo":["ctrl","shift","s"]}`. Verify it against real output: `cargo run -q -p glide-agent -- --dry-run key ctrl+shift+s`.

- [ ] **Step 3: CHANGELOG**

Add at the top of `CHANGELOG.md`, under `# Changelog`:
```markdown
## Unreleased (v0.2)
- `glide do "<task>"`: AI agent loop with screenshot → decide → safety check → act.
- Providers: Ollama (default, local), OpenAI-compatible (OpenAI, DeepSeek, OpenRouter, vLLM, LM Studio), Claude (official SDK, `claude-opus-5-5`), Gemini.
- Safety: local confirmation for risky steps, Ctrl+C stop, JSONL audit log, step limit.
- Screenshot coordinates are mapped to real screen coordinates (HiDPI and multi-monitor origin aware).
- **Breaking:** action JSON keys are strings (`"combo": ["ctrl","s"]` or `"ctrl+s"`); click `button`/`count` are optional.
- MSRV is now Rust 1.94.1.
```

- [ ] **Step 4: Commit**

```bash
git add README.md CHANGELOG.md assets/terminal.svg
git commit -m "docs: glide do quickstart, providers, safety; changelog for v0.2"
```

---

## Next Plans

- `docs/superpowers/plans/YYYY-MM-DD-glide-phase1b-wayland.md`: native Wayland capture through xdg-desktop-portal Screenshot/ScreenCast (the `ashpd` crate), and Wayland input through RemoteDesktop portal/libei (enigo's `libei` feature). Release **v0.2.0** after it lands, together with the launch demo GIF.
- Phase 2 (MCP server) per spec §8.
