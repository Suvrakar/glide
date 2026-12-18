# Glide Phase 0 — Foundation Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship Glide v0.1 — a Rust workspace with shared core types, cross-platform screen capture, mouse/keyboard input, and a `glide` CLI (`shot`, `click`, `type`, `key`, `scroll`) with a `--dry-run` mode.

**Architecture:** Cargo workspace under `crates/`. `glide-core` holds pure, serializable types (`Action`, `Target`, `Key`, geometry). `glide-capture` and `glide-input` each expose a small trait (`Capturer`, `InputDriver`) with one real OS backend (xcap, enigo) and one test double. The `glide` binary (crate `glide-agent`) wires them together with clap. Everything platform-specific sits behind traits so later phases (agent loop, skills) can be tested against fakes.

**Tech Stack:** Rust (stable, edition 2021, MSRV 1.85), `serde`/`serde_json`, `thiserror`, `xcap`, `image`, `enigo`, `clap`, `anyhow`, `assert_cmd`, GitHub Actions.

Spec: `docs/superpowers/specs/2026-12-18-glide-design.md`

## Global Constraints

- License: `MIT OR Apache-2.0` on every crate.
- Crate names: internal crates `glide-core`, `glide-capture`, `glide-input`; binary crate is `glide-agent` with binary name `glide`.
- No Electron/Chromium or webview dependencies.
- Targets: Linux, Windows, macOS. CI runs `fmt`, `clippy -D warnings`, `test` on all three.
- Platform code only in `glide-capture` and `glide-input` backends; `glide-core` has no OS dependencies.
- Tests that need a real display are `#[ignore]` and run manually with `cargo test -- --ignored`.

---

## File Structure

```
Cargo.toml                         # workspace manifest + shared deps
rust-toolchain.toml                # pin stable + rustfmt/clippy
LICENSE-MIT, LICENSE-APACHE
README.md, CHANGELOG.md
.github/workflows/ci.yml
crates/glide-core/
  Cargo.toml
  src/lib.rs                       # re-exports
  src/geometry.rs                  # Point, Rect
  src/key.rs                       # Key enum + parse_combo()
  src/action.rs                    # Action, Target, ElementRef, MouseButton
  src/error.rs                     # CoreError
crates/glide-capture/
  Cargo.toml
  src/lib.rs                       # Capturer trait, CaptureError, re-exports
  src/frame.rs                     # Frame (RGBA buffer), downscale, PNG encode
  src/xcap_backend.rs              # XcapCapturer (real OS)
crates/glide-input/
  Cargo.toml
  src/lib.rs                       # InputDriver trait, InputError, re-exports
  src/recording.rs                 # RecordingDriver (test double / dry-run)
  src/enigo_backend.rs             # EnigoDriver (real OS)
crates/glide/
  Cargo.toml                       # package glide-agent, [[bin]] glide
  src/main.rs                      # entry: parse + dispatch
  src/cli.rs                       # clap definitions + Command -> Action mapping
  tests/cli.rs                     # assert_cmd tests using --dry-run
```

---

### Task 1: Toolchain, workspace, and `glide-core`

**Files:**
- Create: `rust-toolchain.toml`, `Cargo.toml`, `.gitignore`, `LICENSE-MIT`, `LICENSE-APACHE`
- Create: `crates/glide-core/Cargo.toml`, `crates/glide-core/src/{lib.rs,geometry.rs,key.rs,action.rs,error.rs}`

**Interfaces:**
- Consumes: nothing.
- Produces (used by every later task):
  - `glide_core::Point { x: i32, y: i32 }`, `glide_core::Rect { x: i32, y: i32, w: u32, h: u32 }` with `Rect::center(&self) -> Point`, `Rect::contains(&self, p: Point) -> bool`
  - `glide_core::Key` enum: `Ctrl, Shift, Alt, Meta, Enter, Tab, Escape, Backspace, Delete, Space, Up, Down, Left, Right, Home, End, PageUp, PageDown, F(u8), Char(char)`
  - `glide_core::parse_combo(s: &str) -> Result<Vec<Key>, CoreError>`
  - `glide_core::MouseButton { Left, Right, Middle }`
  - `glide_core::ElementRef { role: String, name: String, path: Vec<usize> }`
  - `glide_core::Target { Point(Point), Element(ElementRef) }` (serde tag `"kind"`)
  - `glide_core::Action` (serde tag `"type"`, snake_case): `Click { target, button, count: u8 }`, `Type { text }`, `Key { combo: Vec<Key> }`, `Scroll { target: Option<Target>, dx: i32, dy: i32 }`, `Drag { from: Target, to: Target }`, `Wait { ms: u64 }`, `Done { summary: String }`
  - `glide_core::CoreError::{EmptyCombo, UnknownKey(String)}`

- [ ] **Step 1: Install the toolchain and Linux system libraries**

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
source "$HOME/.cargo/env"
# Linux (Debian/Ubuntu) libs needed by xcap and enigo:
sudo apt-get install -y pkg-config libxcb1-dev libxrandr-dev libdbus-1-dev \
  libpipewire-0.3-dev libwayland-dev libegl-dev libgbm-dev libxdo-dev clang
cargo --version
```
Expected: `cargo 1.8x.x ...`

- [ ] **Step 2: Create workspace files**

`rust-toolchain.toml`:
```toml
[toolchain]
channel = "stable"
components = ["rustfmt", "clippy"]
```

`Cargo.toml`:
```toml
[workspace]
resolver = "2"
members = ["crates/*"]

[workspace.package]
version = "0.1.0"
edition = "2021"
rust-version = "1.85"
license = "MIT OR Apache-2.0"
repository = "https://github.com/OWNER/glide"
authors = ["Glide contributors"]

[workspace.dependencies]
glide-core = { path = "crates/glide-core", version = "0.1.0" }
glide-capture = { path = "crates/glide-capture", version = "0.1.0" }
glide-input = { path = "crates/glide-input", version = "0.1.0" }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
thiserror = "2"
anyhow = "1"
image = { version = "0.25", default-features = false, features = ["png"] }
xcap = "0.7"
enigo = "0.3"
clap = { version = "4", features = ["derive"] }
assert_cmd = "2"
predicates = "3"
```
(Replace `OWNER` with the GitHub account name when the repo is created.)

`.gitignore`:
```
/target
*.png
!docs/**/*.png
```

`LICENSE-MIT`: standard MIT text with `Copyright (c) 2026 Glide contributors`.
`LICENSE-APACHE`: full Apache License 2.0 text from https://www.apache.org/licenses/LICENSE-2.0.txt.

- [ ] **Step 3: Create `glide-core` manifest and module skeleton**

`crates/glide-core/Cargo.toml`:
```toml
[package]
name = "glide-core"
description = "Core types for the Glide desktop agent"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
repository.workspace = true
authors.workspace = true

[dependencies]
serde.workspace = true
thiserror.workspace = true

[dev-dependencies]
serde_json.workspace = true
```

`crates/glide-core/src/lib.rs`:
```rust
//! Core, OS-independent types shared by all Glide crates.
mod action;
mod error;
mod geometry;
mod key;

pub use action::{Action, ElementRef, MouseButton, Target};
pub use error::CoreError;
pub use geometry::{Point, Rect};
pub use key::{parse_combo, Key};
```

`crates/glide-core/src/error.rs`:
```rust
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CoreError {
    #[error("key combo is empty")]
    EmptyCombo,
    #[error("unknown key: {0:?}")]
    UnknownKey(String),
}
```

- [ ] **Step 4: Write failing tests for geometry**

`crates/glide-core/src/geometry.rs`:
```rust
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn center(&self) -> Point {
        todo!()
    }
    pub fn contains(&self, p: Point) -> bool {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn center_of_rect() {
        let r = Rect { x: 10, y: 20, w: 100, h: 50 };
        assert_eq!(r.center(), Point { x: 60, y: 45 });
    }

    #[test]
    fn contains_is_inclusive_start_exclusive_end() {
        let r = Rect { x: 0, y: 0, w: 10, h: 10 };
        assert!(r.contains(Point { x: 0, y: 0 }));
        assert!(r.contains(Point { x: 9, y: 9 }));
        assert!(!r.contains(Point { x: 10, y: 5 }));
        assert!(!r.contains(Point { x: -1, y: 5 }));
    }
}
```

Also create stub files so the crate compiles:

`crates/glide-core/src/key.rs`:
```rust
use crate::CoreError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Key {
    Ctrl, Shift, Alt, Meta, Enter, Tab, Escape, Backspace, Delete, Space,
    Up, Down, Left, Right, Home, End, PageUp, PageDown,
    F(u8),
    Char(char),
}

pub fn parse_combo(_s: &str) -> Result<Vec<Key>, CoreError> {
    todo!()
}
```

`crates/glide-core/src/action.rs`:
```rust
use crate::{Key, Point};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    #[default]
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElementRef {
    pub role: String,
    pub name: String,
    pub path: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    Point(Point),
    Element(ElementRef),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    Click { target: Target, button: MouseButton, count: u8 },
    Type { text: String },
    Key { combo: Vec<Key> },
    Scroll { target: Option<Target>, dx: i32, dy: i32 },
    Drag { from: Target, to: Target },
    Wait { ms: u64 },
    Done { summary: String },
}
```

- [ ] **Step 5: Run geometry tests to verify they fail**

Run: `cargo test -p glide-core geometry`
Expected: FAIL — panics with `not yet implemented`.

- [ ] **Step 6: Implement geometry**

Replace the two `todo!()` bodies in `geometry.rs`:
```rust
    pub fn center(&self) -> Point {
        Point {
            x: self.x + (self.w / 2) as i32,
            y: self.y + (self.h / 2) as i32,
        }
    }
    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x
            && p.y >= self.y
            && (p.x as i64) < self.x as i64 + self.w as i64
            && (p.y as i64) < self.y as i64 + self.h as i64
    }
```

- [ ] **Step 7: Run geometry tests to verify they pass**

Run: `cargo test -p glide-core geometry`
Expected: `2 passed`

- [ ] **Step 8: Write failing tests for `parse_combo`**

Append to `crates/glide-core/src/key.rs`:
```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modifier_combo_case_insensitive() {
        assert_eq!(
            parse_combo("Ctrl+Shift+s").unwrap(),
            vec![Key::Ctrl, Key::Shift, Key::Char('s')]
        );
    }

    #[test]
    fn parses_aliases_and_named_keys() {
        assert_eq!(parse_combo("cmd+enter").unwrap(), vec![Key::Meta, Key::Enter]);
        assert_eq!(parse_combo("control+esc").unwrap(), vec![Key::Ctrl, Key::Escape]);
        assert_eq!(parse_combo("alt+f4").unwrap(), vec![Key::Alt, Key::F(4)]);
        assert_eq!(parse_combo("pagedown").unwrap(), vec![Key::PageDown]);
    }

    #[test]
    fn trims_whitespace() {
        assert_eq!(parse_combo(" ctrl + c ").unwrap(), vec![Key::Ctrl, Key::Char('c')]);
    }

    #[test]
    fn rejects_empty_and_unknown() {
        assert_eq!(parse_combo(""), Err(CoreError::EmptyCombo));
        assert_eq!(parse_combo("ctrl+"), Err(CoreError::UnknownKey(String::new())));
        assert_eq!(parse_combo("hyper"), Err(CoreError::UnknownKey("hyper".into())));
        assert_eq!(parse_combo("f13"), Err(CoreError::UnknownKey("f13".into())));
    }
}
```

- [ ] **Step 9: Run to verify failure**

Run: `cargo test -p glide-core key`
Expected: FAIL — `not yet implemented`.

- [ ] **Step 10: Implement `parse_combo`**

Replace the stub in `key.rs`:
```rust
pub fn parse_combo(s: &str) -> Result<Vec<Key>, CoreError> {
    if s.trim().is_empty() {
        return Err(CoreError::EmptyCombo);
    }
    s.split('+').map(|part| parse_key(part.trim())).collect()
}

fn parse_key(raw: &str) -> Result<Key, CoreError> {
    let lower = raw.to_lowercase();
    let key = match lower.as_str() {
        "ctrl" | "control" => Key::Ctrl,
        "shift" => Key::Shift,
        "alt" | "option" => Key::Alt,
        "meta" | "cmd" | "command" | "super" | "win" => Key::Meta,
        "enter" | "return" => Key::Enter,
        "tab" => Key::Tab,
        "esc" | "escape" => Key::Escape,
        "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "space" => Key::Space,
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        _ => {
            let mut chars = lower.chars();
            match (chars.next(), chars.as_str()) {
                (Some(c), "") => Key::Char(c),
                (Some('f'), num) => match num.parse::<u8>() {
                    Ok(n @ 1..=12) => Key::F(n),
                    _ => return Err(CoreError::UnknownKey(raw.to_string())),
                },
                _ => return Err(CoreError::UnknownKey(raw.to_string())),
            }
        }
    };
    Ok(key)
}
```

- [ ] **Step 11: Run to verify pass**

Run: `cargo test -p glide-core key`
Expected: `4 passed`

- [ ] **Step 12: Write serde round-trip tests for `Action`**

Append to `crates/glide-core/src/action.rs`:
```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_serializes_with_type_and_kind_tags() {
        let a = Action::Click {
            target: Target::Point(Point { x: 5, y: 7 }),
            button: MouseButton::Left,
            count: 1,
        };
        let json = serde_json::to_value(&a).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "click",
                "target": { "kind": "point", "x": 5, "y": 7 },
                "button": "left",
                "count": 1
            })
        );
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
}
```

- [ ] **Step 13: Run all core tests**

Run: `cargo test -p glide-core`
Expected: `8 passed`. (The types already exist, so these pass right away. They lock in the wire format that later phases rely on.)

- [ ] **Step 14: Format, lint, commit**

```bash
cargo fmt --all && cargo clippy -p glide-core -- -D warnings
git add Cargo.toml rust-toolchain.toml .gitignore LICENSE-MIT LICENSE-APACHE crates/glide-core
git commit -m "feat(core): workspace and glide-core types (Action, Key, geometry)"
```

---

### Task 2: `glide-capture` — Frame and screen capture

**Files:**
- Create: `crates/glide-capture/Cargo.toml`, `crates/glide-capture/src/{lib.rs,frame.rs,xcap_backend.rs}`

**Interfaces:**
- Consumes: nothing from earlier tasks (independent of `glide-core`).
- Produces:
  - `glide_capture::Frame { width: u32, height: u32, rgba: Vec<u8> }`
  - `Frame::new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Frame, CaptureError>` (validates `rgba.len() == w*h*4`)
  - `Frame::downscale_to_max(&self, max_side: u32) -> Frame` (keeps aspect ratio; returns a clone if already small enough)
  - `Frame::to_png(&self) -> Result<Vec<u8>, CaptureError>`
  - `trait Capturer { fn capture_primary(&self) -> Result<Frame, CaptureError>; }`
  - `glide_capture::XcapCapturer` (unit struct, implements `Capturer`)
  - `CaptureError::{BadBuffer { expected: usize, got: usize }, NoMonitor, Backend(String), Encode(String)}`

- [ ] **Step 1: Manifest and lib skeleton**

`crates/glide-capture/Cargo.toml`:
```toml
[package]
name = "glide-capture"
description = "Cross-platform screen capture for the Glide desktop agent"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
repository.workspace = true
authors.workspace = true

[dependencies]
image.workspace = true
thiserror.workspace = true
xcap.workspace = true
```

`crates/glide-capture/src/lib.rs`:
```rust
//! Screen capture for Glide.
mod frame;
mod xcap_backend;

pub use frame::Frame;
pub use xcap_backend::XcapCapturer;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("rgba buffer has {got} bytes, expected {expected}")]
    BadBuffer { expected: usize, got: usize },
    #[error("no monitor found")]
    NoMonitor,
    #[error("capture backend error: {0}")]
    Backend(String),
    #[error("image encode error: {0}")]
    Encode(String),
}

/// Anything that can produce a screenshot of the primary monitor.
pub trait Capturer {
    fn capture_primary(&self) -> Result<Frame, CaptureError>;
}
```

- [ ] **Step 2: Write failing Frame tests**

`crates/glide-capture/src/frame.rs`:
```rust
use crate::CaptureError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Frame {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Frame, CaptureError> {
        todo!()
    }
    pub fn downscale_to_max(&self, max_side: u32) -> Frame {
        todo!()
    }
    pub fn to_png(&self) -> Result<Vec<u8>, CaptureError> {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32) -> Frame {
        Frame::new(w, h, vec![200; (w * h * 4) as usize]).unwrap()
    }

    #[test]
    fn new_rejects_wrong_buffer_length() {
        let err = Frame::new(2, 2, vec![0; 15]).unwrap_err();
        assert!(matches!(err, CaptureError::BadBuffer { expected: 16, got: 15 }));
    }

    #[test]
    fn downscale_keeps_aspect_ratio() {
        let f = solid(400, 200).downscale_to_max(100);
        assert_eq!((f.width, f.height), (100, 50));
        assert_eq!(f.rgba.len(), 100 * 50 * 4);
    }

    #[test]
    fn downscale_is_noop_when_small() {
        let f = solid(80, 60);
        assert_eq!(f.downscale_to_max(100), f);
    }

    #[test]
    fn png_has_signature() {
        let png = solid(4, 4).to_png().unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    }
}
```

`crates/glide-capture/src/xcap_backend.rs` (stub so it compiles):
```rust
use crate::{CaptureError, Capturer, Frame};

pub struct XcapCapturer;

impl Capturer for XcapCapturer {
    fn capture_primary(&self) -> Result<Frame, CaptureError> {
        todo!()
    }
}
```

- [ ] **Step 3: Run to verify failure**

Run: `cargo test -p glide-capture`
Expected: FAIL — `not yet implemented`.

- [ ] **Step 4: Implement Frame**

Replace the `impl Frame` block in `frame.rs`:
```rust
use image::{imageops::FilterType, ImageFormat, RgbaImage};
use std::io::Cursor;

impl Frame {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Frame, CaptureError> {
        let expected = width as usize * height as usize * 4;
        if rgba.len() != expected {
            return Err(CaptureError::BadBuffer { expected, got: rgba.len() });
        }
        Ok(Frame { width, height, rgba })
    }

    pub fn downscale_to_max(&self, max_side: u32) -> Frame {
        let longest = self.width.max(self.height);
        if longest <= max_side {
            return self.clone();
        }
        let scale = max_side as f64 / longest as f64;
        let w = ((self.width as f64 * scale).round() as u32).max(1);
        let h = ((self.height as f64 * scale).round() as u32).max(1);
        let img = self.as_image();
        let resized = image::imageops::resize(&img, w, h, FilterType::Triangle);
        Frame { width: w, height: h, rgba: resized.into_raw() }
    }

    pub fn to_png(&self) -> Result<Vec<u8>, CaptureError> {
        let mut out = Cursor::new(Vec::new());
        self.as_image()
            .write_to(&mut out, ImageFormat::Png)
            .map_err(|e| CaptureError::Encode(e.to_string()))?;
        Ok(out.into_inner())
    }

    fn as_image(&self) -> RgbaImage {
        RgbaImage::from_raw(self.width, self.height, self.rgba.clone())
            .expect("Frame invariant: buffer length matches dimensions")
    }
}
```

- [ ] **Step 5: Run to verify pass**

Run: `cargo test -p glide-capture`
Expected: `4 passed`

- [ ] **Step 6: Implement the xcap backend with an ignored integration test**

Replace `crates/glide-capture/src/xcap_backend.rs`:
```rust
use crate::{CaptureError, Capturer, Frame};

/// Captures the primary monitor using the `xcap` crate
/// (X11/Wayland on Linux, DXGI/GDI on Windows, CoreGraphics on macOS).
pub struct XcapCapturer;

impl Capturer for XcapCapturer {
    fn capture_primary(&self) -> Result<Frame, CaptureError> {
        let monitors = xcap::Monitor::all().map_err(|e| CaptureError::Backend(e.to_string()))?;
        let monitor = monitors
            .iter()
            .find(|m| m.is_primary().unwrap_or(false))
            .or_else(|| monitors.first())
            .ok_or(CaptureError::NoMonitor)?;
        let img = monitor
            .capture_image()
            .map_err(|e| CaptureError::Backend(e.to_string()))?;
        let (w, h) = img.dimensions();
        Frame::new(w, h, img.into_raw())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs a real display"]
    fn captures_primary_monitor() {
        let f = XcapCapturer.capture_primary().unwrap();
        assert!(f.width > 0 && f.height > 0);
    }
}
```
Note: if xcap's `is_primary()` returns `bool` in the version that resolves, drop the `.unwrap_or(false)`. Check the current signature at https://docs.rs/xcap. `capture_image()` returns an `image::RgbaImage`; if the image crate versions conflict, set `image` in the workspace to the version xcap depends on (`cargo tree -p xcap | grep image`).

- [ ] **Step 7: Build, run the ignored test locally, then lint**

```bash
cargo test -p glide-capture
cargo test -p glide-capture -- --ignored     # on a machine with a desktop session
cargo clippy -p glide-capture -- -D warnings
```
Expected: `4 passed; 1 ignored`, then `1 passed` for the ignored run.

- [ ] **Step 8: Commit**

```bash
cargo fmt --all
git add crates/glide-capture
git commit -m "feat(capture): Frame type, downscale/PNG, xcap primary-monitor capture"
```

---

### Task 3: `glide-input` — input drivers

**Files:**
- Create: `crates/glide-input/Cargo.toml`, `crates/glide-input/src/{lib.rs,recording.rs,enigo_backend.rs}`

**Interfaces:**
- Consumes: `glide_core::{Action, Target, Point, Key, MouseButton}` (Task 1).
- Produces:
  - `trait InputDriver { fn perform(&mut self, action: &Action) -> Result<(), InputError>; }`
  - `glide_input::RecordingDriver { pub performed: Vec<Action> }` with `RecordingDriver::new()`; `perform` pushes a clone and returns `Ok(())`
  - `glide_input::EnigoDriver` with `EnigoDriver::new() -> Result<EnigoDriver, InputError>`
  - `InputError::{Unsupported(String), Backend(String)}`

- [ ] **Step 1: Manifest and lib**

`crates/glide-input/Cargo.toml`:
```toml
[package]
name = "glide-input"
description = "Mouse and keyboard control for the Glide desktop agent"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
repository.workspace = true
authors.workspace = true

[dependencies]
glide-core.workspace = true
thiserror.workspace = true
enigo.workspace = true
```

`crates/glide-input/src/lib.rs`:
```rust
//! Mouse/keyboard input for Glide.
mod enigo_backend;
mod recording;

pub use enigo_backend::EnigoDriver;
pub use recording::RecordingDriver;

use glide_core::Action;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum InputError {
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("input backend error: {0}")]
    Backend(String),
}

/// Executes `Action`s against some desktop (real or fake).
pub trait InputDriver {
    fn perform(&mut self, action: &Action) -> Result<(), InputError>;
}
```

- [ ] **Step 2: Write failing test for RecordingDriver**

`crates/glide-input/src/recording.rs`:
```rust
use crate::{InputDriver, InputError};
use glide_core::Action;

/// Records actions instead of executing them. Used for tests and `--dry-run`.
#[derive(Debug, Default)]
pub struct RecordingDriver {
    pub performed: Vec<Action>,
}

impl RecordingDriver {
    pub fn new() -> Self {
        Self::default()
    }
}

impl InputDriver for RecordingDriver {
    fn perform(&mut self, _action: &Action) -> Result<(), InputError> {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_actions_in_order() {
        let mut d = RecordingDriver::new();
        d.perform(&Action::Type { text: "a".into() }).unwrap();
        d.perform(&Action::Wait { ms: 1 }).unwrap();
        assert_eq!(
            d.performed,
            vec![Action::Type { text: "a".into() }, Action::Wait { ms: 1 }]
        );
    }
}
```

`crates/glide-input/src/enigo_backend.rs` (stub):
```rust
use crate::{InputDriver, InputError};
use glide_core::Action;

pub struct EnigoDriver;

impl EnigoDriver {
    pub fn new() -> Result<EnigoDriver, InputError> {
        todo!()
    }
}

impl InputDriver for EnigoDriver {
    fn perform(&mut self, _action: &Action) -> Result<(), InputError> {
        todo!()
    }
}
```

- [ ] **Step 3: Run to verify failure**

Run: `cargo test -p glide-input`
Expected: FAIL — `not yet implemented`.

- [ ] **Step 4: Implement RecordingDriver**

```rust
impl InputDriver for RecordingDriver {
    fn perform(&mut self, action: &Action) -> Result<(), InputError> {
        self.performed.push(action.clone());
        Ok(())
    }
}
```

- [ ] **Step 5: Run to verify pass**

Run: `cargo test -p glide-input`
Expected: `1 passed`

- [ ] **Step 6: Write failing tests for the enigo key mapping and target resolution**

The OS calls can't be unit-tested, but the pure mapping can. Replace `enigo_backend.rs`:
```rust
use crate::{InputDriver, InputError};
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Keyboard, Mouse, Settings};
use glide_core::{Action, Key, MouseButton, Point, Target};
use std::{thread, time::Duration};

/// Real mouse/keyboard via the `enigo` crate.
pub struct EnigoDriver {
    enigo: Enigo,
}

pub(crate) fn map_key(k: Key) -> enigo::Key {
    todo!()
}

pub(crate) fn map_button(b: MouseButton) -> Button {
    todo!()
}

pub(crate) fn point_of(t: &Target) -> Result<Point, InputError> {
    todo!()
}

impl EnigoDriver {
    pub fn new() -> Result<EnigoDriver, InputError> {
        todo!()
    }
}

impl InputDriver for EnigoDriver {
    fn perform(&mut self, _action: &Action) -> Result<(), InputError> {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_core::ElementRef;

    #[test]
    fn maps_keys() {
        assert_eq!(map_key(Key::Ctrl), enigo::Key::Control);
        assert_eq!(map_key(Key::Enter), enigo::Key::Return);
        assert_eq!(map_key(Key::Char('s')), enigo::Key::Unicode('s'));
        assert_eq!(map_key(Key::F(4)), enigo::Key::F4);
    }

    #[test]
    fn maps_buttons() {
        assert_eq!(map_button(MouseButton::Right), Button::Right);
    }

    #[test]
    fn point_targets_resolve_and_elements_are_unsupported_in_phase0() {
        assert_eq!(point_of(&Target::Point(Point { x: 1, y: 2 })).unwrap(), Point { x: 1, y: 2 });
        let el = Target::Element(ElementRef { role: "button".into(), name: "OK".into(), path: vec![] });
        assert!(matches!(point_of(&el), Err(InputError::Unsupported(_))));
    }

    #[test]
    #[ignore = "moves the real mouse"]
    fn moves_real_mouse() {
        let mut d = EnigoDriver::new().unwrap();
        d.perform(&Action::Scroll { target: Some(Target::Point(Point { x: 100, y: 100 })), dx: 0, dy: 0 })
            .unwrap();
    }
}
```

- [ ] **Step 7: Run to verify failure**

Run: `cargo test -p glide-input enigo`
Expected: FAIL — `not yet implemented`.

- [ ] **Step 8: Implement EnigoDriver**

Replace the four `todo!()` items:
```rust
pub(crate) fn map_key(k: Key) -> enigo::Key {
    use enigo::Key as E;
    match k {
        Key::Ctrl => E::Control,
        Key::Shift => E::Shift,
        Key::Alt => E::Alt,
        Key::Meta => E::Meta,
        Key::Enter => E::Return,
        Key::Tab => E::Tab,
        Key::Escape => E::Escape,
        Key::Backspace => E::Backspace,
        Key::Delete => E::Delete,
        Key::Space => E::Space,
        Key::Up => E::UpArrow,
        Key::Down => E::DownArrow,
        Key::Left => E::LeftArrow,
        Key::Right => E::RightArrow,
        Key::Home => E::Home,
        Key::End => E::End,
        Key::PageUp => E::PageUp,
        Key::PageDown => E::PageDown,
        Key::F(1) => E::F1,
        Key::F(2) => E::F2,
        Key::F(3) => E::F3,
        Key::F(4) => E::F4,
        Key::F(5) => E::F5,
        Key::F(6) => E::F6,
        Key::F(7) => E::F7,
        Key::F(8) => E::F8,
        Key::F(9) => E::F9,
        Key::F(10) => E::F10,
        Key::F(11) => E::F11,
        Key::F(_) => E::F12,
        Key::Char(c) => E::Unicode(c),
    }
}

pub(crate) fn map_button(b: MouseButton) -> Button {
    match b {
        MouseButton::Left => Button::Left,
        MouseButton::Right => Button::Right,
        MouseButton::Middle => Button::Middle,
    }
}

pub(crate) fn point_of(t: &Target) -> Result<Point, InputError> {
    match t {
        Target::Point(p) => Ok(*p),
        Target::Element(e) => Err(InputError::Unsupported(format!(
            "element targets need glide-a11y (Phase 4): {} {:?}",
            e.role, e.name
        ))),
    }
}

fn be<E: std::fmt::Display>(e: E) -> InputError {
    InputError::Backend(e.to_string())
}

impl EnigoDriver {
    pub fn new() -> Result<EnigoDriver, InputError> {
        Ok(EnigoDriver { enigo: Enigo::new(&Settings::default()).map_err(be)? })
    }

    fn move_to(&mut self, p: Point) -> Result<(), InputError> {
        self.enigo.move_mouse(p.x, p.y, Coordinate::Abs).map_err(be)
    }
}

impl InputDriver for EnigoDriver {
    fn perform(&mut self, action: &Action) -> Result<(), InputError> {
        match action {
            Action::Click { target, button, count } => {
                self.move_to(point_of(target)?)?;
                for _ in 0..(*count).max(1) {
                    self.enigo.button(map_button(*button), Direction::Click).map_err(be)?;
                }
            }
            Action::Type { text } => self.enigo.text(text).map_err(be)?,
            Action::Key { combo } => {
                let keys: Vec<_> = combo.iter().map(|k| map_key(*k)).collect();
                let (last, mods) = keys.split_last().ok_or_else(|| be("empty key combo"))?;
                for m in mods {
                    self.enigo.key(*m, Direction::Press).map_err(be)?;
                }
                let res = self.enigo.key(*last, Direction::Click).map_err(be);
                for m in mods.iter().rev() {
                    self.enigo.key(*m, Direction::Release).map_err(be)?;
                }
                res?;
            }
            Action::Scroll { target, dx, dy } => {
                if let Some(t) = target {
                    self.move_to(point_of(t)?)?;
                }
                if *dy != 0 {
                    self.enigo.scroll(*dy, Axis::Vertical).map_err(be)?;
                }
                if *dx != 0 {
                    self.enigo.scroll(*dx, Axis::Horizontal).map_err(be)?;
                }
            }
            Action::Drag { from, to } => {
                self.move_to(point_of(from)?)?;
                self.enigo.button(Button::Left, Direction::Press).map_err(be)?;
                thread::sleep(Duration::from_millis(50));
                self.move_to(point_of(to)?)?;
                self.enigo.button(Button::Left, Direction::Release).map_err(be)?;
            }
            Action::Wait { ms } => thread::sleep(Duration::from_millis(*ms)),
            Action::Done { .. } => {}
        }
        Ok(())
    }
}
```
Modifiers are always released, even when the final key fails, so a crash never leaves Ctrl held down.

- [ ] **Step 9: Run to verify pass, then lint**

```bash
cargo test -p glide-input
cargo clippy -p glide-input -- -D warnings
```
Expected: `4 passed; 1 ignored`.

- [ ] **Step 10: Commit**

```bash
cargo fmt --all
git add crates/glide-input
git commit -m "feat(input): InputDriver trait, RecordingDriver, enigo backend"
```

---

### Task 4: `glide` CLI

**Files:**
- Create: `crates/glide/Cargo.toml`, `crates/glide/src/{main.rs,cli.rs}`, `crates/glide/tests/cli.rs`

**Interfaces:**
- Consumes: `glide_core::{Action, Target, Point, MouseButton, parse_combo}`, `glide_capture::{Capturer, XcapCapturer, Frame}`, `glide_input::{InputDriver, EnigoDriver, RecordingDriver}`.
- Produces: the `glide` binary with:
  - `glide [--dry-run] shot [-o PATH] [--max-side N]` — writes a PNG (default `screenshot.png`); dry-run prints `{"type":"shot",...}` without capturing
  - `glide [--dry-run] click X Y [--right] [--double]`
  - `glide [--dry-run] type TEXT`
  - `glide [--dry-run] key COMBO` (e.g. `ctrl+s`)
  - `glide [--dry-run] scroll DY [--dx DX]`
  - In dry-run mode every input command prints the `Action` as one line of JSON to stdout and does nothing else.
  - `cli::Command::to_action(&self) -> anyhow::Result<Option<Action>>` (`None` for `shot`)

- [ ] **Step 1: Manifest**

`crates/glide/Cargo.toml`:
```toml
[package]
name = "glide-agent"
description = "Glide: an open-source desktop agent that drives your apps with any AI model"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
repository.workspace = true
authors.workspace = true
readme = "../../README.md"
keywords = ["agent", "automation", "desktop", "computer-use", "mcp"]
categories = ["command-line-utilities", "gui"]

[[bin]]
name = "glide"
path = "src/main.rs"

[dependencies]
glide-core.workspace = true
glide-capture.workspace = true
glide-input.workspace = true
anyhow.workspace = true
clap.workspace = true
serde_json.workspace = true

[dev-dependencies]
assert_cmd.workspace = true
predicates.workspace = true
```

- [ ] **Step 2: Write failing CLI tests**

`crates/glide/tests/cli.rs`:
```rust
use assert_cmd::Command;
use predicates::prelude::*;

fn glide() -> Command {
    Command::cargo_bin("glide").unwrap()
}

#[test]
fn dry_run_click_prints_action_json() {
    glide()
        .args(["--dry-run", "click", "10", "20", "--double"])
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""type":"click""#))
        .stdout(predicate::str::contains(r#""x":10"#))
        .stdout(predicate::str::contains(r#""count":2"#));
}

#[test]
fn dry_run_right_click() {
    glide()
        .args(["--dry-run", "click", "1", "2", "--right"])
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""button":"right""#));
}

#[test]
fn dry_run_key_parses_combo() {
    glide()
        .args(["--dry-run", "key", "ctrl+s"])
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""combo":["ctrl",{"char":"s"}]"#));
}

#[test]
fn bad_key_combo_fails_with_message() {
    glide()
        .args(["--dry-run", "key", "ctrl+hyper"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("unknown key"));
}

#[test]
fn dry_run_type_and_scroll() {
    glide()
        .args(["--dry-run", "type", "hello"])
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""text":"hello""#));
    glide()
        .args(["--dry-run", "scroll", "--", "-3"])
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""dy":-3"#));
}

#[test]
fn dry_run_shot_does_not_capture() {
    glide()
        .args(["--dry-run", "shot", "-o", "x.png"])
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""type":"shot""#));
}
```

`crates/glide/src/main.rs` (stub):
```rust
fn main() {
    todo!()
}
```

- [ ] **Step 3: Run to verify failure**

Run: `cargo test -p glide-agent`
Expected: FAIL — the binary panics with `not yet implemented`.

- [ ] **Step 4: Implement the CLI**

`crates/glide/src/cli.rs`:
```rust
use anyhow::Result;
use clap::{Parser, Subcommand};
use glide_core::{parse_combo, Action, MouseButton, Point, Target};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(name = "glide", version, about = "Open-source desktop agent")]
pub struct Cli {
    /// Print actions as JSON instead of executing them.
    #[arg(long, global = true)]
    pub dry_run: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Save a screenshot of the primary monitor as PNG.
    Shot {
        #[arg(short, long, default_value = "screenshot.png")]
        output: PathBuf,
        /// Downscale so the longest side is at most N pixels.
        #[arg(long)]
        max_side: Option<u32>,
    },
    /// Click at absolute screen coordinates.
    Click {
        x: i32,
        y: i32,
        #[arg(long)]
        right: bool,
        #[arg(long)]
        double: bool,
    },
    /// Type text.
    Type { text: String },
    /// Press a key combo, e.g. ctrl+s.
    Key { combo: String },
    /// Scroll vertically by DY (negative = up), optionally horizontally.
    Scroll {
        #[arg(allow_hyphen_values = true)]
        dy: i32,
        #[arg(long, default_value_t = 0, allow_hyphen_values = true)]
        dx: i32,
    },
}

impl Command {
    /// Converts an input command into an `Action`. `Shot` returns `None`.
    pub fn to_action(&self) -> Result<Option<Action>> {
        Ok(Some(match self {
            Command::Shot { .. } => return Ok(None),
            Command::Click { x, y, right, double } => Action::Click {
                target: Target::Point(Point { x: *x, y: *y }),
                button: if *right { MouseButton::Right } else { MouseButton::Left },
                count: if *double { 2 } else { 1 },
            },
            Command::Type { text } => Action::Type { text: text.clone() },
            Command::Key { combo } => Action::Key { combo: parse_combo(combo)? },
            Command::Scroll { dy, dx } => Action::Scroll { target: None, dx: *dx, dy: *dy },
        }))
    }
}
```

`crates/glide/src/main.rs`:
```rust
mod cli;

use anyhow::{Context, Result};
use clap::Parser;
use cli::{Cli, Command};
use glide_capture::{Capturer, XcapCapturer};
use glide_input::{EnigoDriver, InputDriver};

fn main() -> Result<()> {
    let cli = Cli::parse();

    if let Command::Shot { output, max_side } = &cli.command {
        if cli.dry_run {
            println!(
                "{}",
                serde_json::json!({ "type": "shot", "output": output, "max_side": max_side })
            );
            return Ok(());
        }
        let mut frame = XcapCapturer.capture_primary().context("screen capture failed")?;
        if let Some(n) = max_side {
            frame = frame.downscale_to_max(*n);
        }
        std::fs::write(output, frame.to_png()?)
            .with_context(|| format!("writing {}", output.display()))?;
        println!("saved {} ({}x{})", output.display(), frame.width, frame.height);
        return Ok(());
    }

    let action = cli.command.to_action()?.expect("non-shot commands produce an action");
    if cli.dry_run {
        println!("{}", serde_json::to_string(&action)?);
        return Ok(());
    }
    EnigoDriver::new()?.perform(&action)?;
    Ok(())
}
```

- [ ] **Step 5: Run to verify pass**

Run: `cargo test -p glide-agent`
Expected: `6 passed`. If `dry_run_key_parses_combo` fails on formatting, check the serde output of `Key::Char('s')`: it should be `{"char":"s"}` because `Key` is externally tagged with `rename_all = "snake_case"`.

- [ ] **Step 6: Manual smoke test on a real desktop**

```bash
cargo run -p glide-agent -- shot -o /tmp/g.png --max-side 1280   # expect: saved /tmp/g.png (1280xNNN)
cargo run -p glide-agent -- click 200 200                         # mouse moves and clicks
cargo run -p glide-agent -- key ctrl+a                            # selects all in the focused window
```

- [ ] **Step 7: Lint and commit**

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings
git add crates/glide
git commit -m "feat(cli): glide shot/click/type/key/scroll with --dry-run"
```

---

### Task 5: CI, README, and the v0.1.0 release

**Files:**
- Create: `.github/workflows/ci.yml`, `README.md`, `CHANGELOG.md`, `CONTRIBUTING.md`

**Interfaces:**
- Consumes: the whole workspace.
- Produces: green CI on 3 OSes and the `v0.1.0` git tag.

- [ ] **Step 1: CI workflow**

`.github/workflows/ci.yml`:
```yaml
name: CI
on:
  push: { branches: [main] }
  pull_request:

jobs:
  test:
    strategy:
      fail-fast: false
      matrix:
        os: [ubuntu-latest, windows-latest, macos-latest]
    runs-on: ${{ matrix.os }}
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with: { components: "rustfmt, clippy" }
      - uses: Swatinem/rust-cache@v2
      - name: Linux deps
        if: runner.os == 'Linux'
        run: |
          sudo apt-get update
          sudo apt-get install -y pkg-config libxcb1-dev libxrandr-dev libdbus-1-dev \
            libpipewire-0.3-dev libwayland-dev libegl-dev libgbm-dev libxdo-dev clang
      - run: cargo fmt --all -- --check
      - run: cargo clippy --workspace --all-targets -- -D warnings
      - run: cargo test --workspace
```

- [ ] **Step 2: Verify locally that the CI commands pass**

```bash
cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```
Expected: no fmt diff, no clippy warnings, all tests pass (22 tests in total: core 8, capture 4, input 4, cli 6; ignored tests are skipped).

- [ ] **Step 3: README**

`README.md`:
````markdown
<div align="center">

# Glide

**Open-source desktop agent. Any model. Teach once, replay forever.**

Linux · Windows · macOS · Rust · No Electron · MIT/Apache-2.0

</div>

> ⚠️ Early development (v0.1). Today Glide offers screen capture and input
> primitives. The AI agent loop arrives in v0.2. See the [roadmap](#roadmap).

## Install (from source)

```bash
cargo install --git https://github.com/OWNER/glide glide-agent
```

## Usage

```bash
glide shot -o screen.png --max-side 1280   # screenshot
glide click 640 360 --double               # double-click
glide type "hello world"
glide key ctrl+s
glide scroll -- -5                         # scroll up
glide --dry-run key cmd+shift+4            # print the action as JSON, don't run it
```

## Roadmap

| Version | Feature |
|---|---|
| v0.1 ✅ | Capture + input primitives, CLI |
| v0.2 | AI agent loop: OpenAI-compatible, Anthropic, Gemini, Ollama; safety confirmations |
| v0.3 | MCP server for Claude Code / Codex / Cursor |
| v0.4 | **Skills**: record a task once, replay it without the model |
| v0.5 | Accessibility-tree grounding, native overlay UI |
| v0.6 | Voice + fully offline mode |
| v1.0 | Installers, docs site, community skills |

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
````

`CHANGELOG.md`:
```markdown
# Changelog

## 0.1.0 — 2026-12-18
- Workspace with `glide-core`, `glide-capture`, `glide-input`, `glide-agent`.
- `glide shot | click | type | key | scroll`, with `--dry-run`.
- CI on Linux, Windows, macOS.
```

`CONTRIBUTING.md`:
```markdown
# Contributing to Glide

1. Install Rust via https://rustup.rs (on Linux, also install the packages listed in `.github/workflows/ci.yml`).
2. Before opening a PR, run `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`.
3. Tests that touch the real screen or mouse are `#[ignore]`. Run them with `cargo test -- --ignored`.
4. Keep OS-specific code inside `glide-capture` / `glide-input` backends.
5. Commit style: `feat(scope): ...`, `fix(scope): ...`, `docs: ...`.
```

- [ ] **Step 4: Commit and tag**

```bash
git add .github README.md CHANGELOG.md CONTRIBUTING.md
git commit -m "chore: CI, README, changelog, contributing guide for v0.1.0"
git tag -a v0.1.0 -m "Glide v0.1.0"
```
(Pushing to GitHub and publishing crates waits until the user has created the repo and replaced `OWNER`.)

---

## Next Plans

After v0.1.0, write `docs/superpowers/plans/YYYY-MM-DD-glide-phase1-agent.md` covering `glide-models`, `glide-agent`, `glide-safety`, config, and `glide do`, as defined in spec §8.
