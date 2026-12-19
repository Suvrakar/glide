# Glide Phase 1b: Native Wayland Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `glide shot` and `glide do` work on Wayland sessions (the GNOME and KDE defaults), not only X11.

**Architecture:**
- **Capture:** upgrade `xcap` 0.7 → 0.10. On Wayland it already tries GNOME Shell's screenshot service, then the `org.freedesktop.portal.Screenshot` portal, then wlroots.
- **Input:** a new `PortalDriver` in `glide-input` (Linux only) drives the mouse and keyboard through the xdg-desktop-portal **RemoteDesktop + ScreenCast** session, via `ashpd` 0.14.
  - The user approves once in the desktop's dialog. A restore token is saved, so later runs don't ask again.
  - The portal API is async. `PortalDriver` owns a worker thread with its own tokio current-thread runtime, and `perform()` sends commands over a channel, so `InputDriver` stays synchronous.
- **Coordinates:** portal pointer coordinates are in the selected stream's coordinate space. `InputDriver` gains `input_space()`, and when a driver reports a space, the engine maps screenshot pixels straight into it.
- **Driver selection:** on Linux, `XDG_SESSION_TYPE=wayland` selects the portal driver, and everything else uses enigo. `GLIDE_INPUT=portal|x11` overrides.

**Tech Stack:** xcap 0.10, ashpd 0.14 (features `remote_desktop`, `screencast`, tokio), tokio, plus the Phase 1 crates.

## Global Constraints

- MSRV stays **1.94.1**. ashpd 0.14 needs 1.89. Check the xcap 0.10 rust-version and report it if it's higher.
- Platform code stays in `glide-capture` and `glide-input`. `ashpd` is a **Linux-only** target dependency (`[target.'cfg(target_os = "linux")'.dependencies]`), and the crate must still build on Windows and macOS.
- No new `unsafe`.
- The portal shows a consent dialog that only the human can answer. **Never run portal code in automation.** Its tests are `#[ignore]`. Unit tests cover only pure mapping logic.
- Linux evdev button codes: left `0x110`, right `0x111`, middle `0x112`.
- XKB keysyms:
  - Return `0xff0d`, Tab `0xff09`, Escape `0xff1b`, BackSpace `0xff08`, Delete `0xffff`, space `0x20`.
  - Left `0xff51`, Up `0xff52`, Right `0xff53`, Down `0xff54`, Home `0xff50`, End `0xff57`, Prior (PageUp) `0xff55`, Next (PageDown) `0xff56`.
  - F1 `0xffbe` … F12 `0xffc9`.
  - Control_L `0xffe3`, Shift_L `0xffe1`, Alt_L `0xffe9`, Super_L `0xffeb`.
  - Character keysyms: printable Latin-1 (U+0020–U+007E, U+00A0–U+00FF) uses the codepoint itself. Any other char uses `0x0100_0000 | codepoint`.

---

### Task 1: Upgrade xcap to 0.10

**Files:**
- Modify: root `Cargo.toml` (`xcap = "0.10"`), `crates/glide-capture/src/xcap_backend.rs`, `README.md`

**Interfaces:** `Capturer`, `Screen` and `XcapCapturer` are unchanged.

- [ ] **Step 1:** Set `xcap = "0.10"` in `[workspace.dependencies]`, then run `cargo update -p xcap`.
- [ ] **Step 2:** Run `cargo build -p glide-capture` and fix compile errors against xcap 0.10's real API (`~/.cargo/registry/src/*/xcap-0.10.*/src/monitor.rs`): `Monitor::all`, `is_primary`, `x`, `y`, `scale_factor` and `capture_image`. If the `image` crate version conflicts, align the workspace `image` version with xcap's (`cargo tree -p xcap -i image`). Keep the Phase 0/1 behavior: pick the primary monitor and fill `Screen`. Keep the Wayland hint on errors, but reword it to: ` (Wayland: allow the screenshot permission if your desktop asks; GNOME/KDE portal or wlroots required)`.
- [ ] **Step 3:** Run `cargo test --workspace`, fmt, `clippy -D warnings` and `cargo +1.94.1 check --workspace --locked`. If xcap 0.10 needs a newer Rust than 1.94.1, report it as BLOCKED and don't bump the MSRV.
- [ ] **Step 4:** Update the README Linux note: "Linux: X11 and Wayland (GNOME, KDE, wlroots). On Wayland your desktop may ask once for screenshot and remote-control permission."
- [ ] **Step 5:** Commit `feat(capture): xcap 0.10 with Wayland (GNOME Shell / portal / wlroots) capture`.

The controller runs `glide shot` once on the dev machine afterwards, as a manual check.

---

### Task 2: Driver-provided input coordinate space

**Files:**
- Modify: `crates/glide-input/src/lib.rs`, `crates/glide-engine/src/coords.rs`, `crates/glide-engine/src/agent.rs`, `crates/glide-engine/tests/loop.rs`

**Interfaces:**
- Produces:
  - `InputDriver::input_space(&self) -> Option<(u32, u32)>`, a provided method that returns `None` by default. `Some((w, h))` means "absolute pointer coordinates are in a `w`x`h` space whose origin is the captured monitor's top-left".
  - `ShotMap::for_input_space(shot_w: u32, shot_h: u32, space_w: u32, space_h: u32) -> ShotMap`, with `phys = space`, origin `0,0` and `input_scale = 1.0`.
  - The engine uses `for_input_space` when `self.input.input_space()` is `Some`, and `ShotMap::new(&screen, ..)` otherwise.

- [ ] **Step 1: Failing tests**

In `coords.rs` tests:
```rust
    #[test]
    fn for_input_space_maps_into_driver_space() {
        let m = ShotMap::for_input_space(1280, 720, 1920, 1080);
        assert_eq!(m.to_screen(Point { x: 640, y: 360 }), Point { x: 960, y: 540 });
        assert_eq!(m.to_screen(Point { x: 5000, y: -3 }), Point { x: 1918, y: 0 });
    }
```
Use the exact clamp result the existing formula produces: x clamps to 1279, then 1279*1920/1280 = 1918.5, which rounds to 1919 or 1918 depending on the rounding. Compute it and assert that real value.

In `tests/loop.rs`, add a driver that wraps `RecordingDriver` and reports `input_space() = Some((1920, 1080))`. With `FakeCapturer::solid(2560, 1440)` (shot 1280x720), a model click at (640,360) must reach the driver as (960,540).

- [ ] **Step 2:** Run it and verify it fails (compile error: no `input_space` / `for_input_space`).
- [ ] **Step 3: Implement**

`glide-input/src/lib.rs`:
```rust
pub trait InputDriver {
    fn perform(&mut self, action: &Action) -> Result<(), InputError>;
    /// Coordinate space for absolute pointer moves, if it differs from screen pixels
    /// (e.g. a Wayland portal stream). Origin = captured monitor's top-left.
    fn input_space(&self) -> Option<(u32, u32)> {
        None
    }
}
```
`coords.rs`:
```rust
    pub fn for_input_space(shot_w: u32, shot_h: u32, space_w: u32, space_h: u32) -> ShotMap {
        ShotMap {
            shot_w: shot_w.max(1),
            shot_h: shot_h.max(1),
            phys_w: space_w.max(1),
            phys_h: space_h.max(1),
            origin_x: 0,
            origin_y: 0,
            input_scale: 1.0,
        }
    }
```
In `agent.rs` `run`, replace `let map = ShotMap::new(&screen, shot.width, shot.height);` with:
```rust
            let map = match self.input.input_space() {
                Some((w, h)) => ShotMap::for_input_space(shot.width, shot.height, w, h),
                None => ShotMap::new(&screen, shot.width, shot.height),
            };
```
- [ ] **Step 4:** Run `cargo test --workspace`, fmt and clippy, then commit `feat(engine,input): drivers can declare their own input coordinate space`.

---

### Task 3: Portal input mapping (pure, testable)

**Files:**
- Create: `crates/glide-input/src/portal_map.rs` (no OS dependencies, compiled on all platforms)
- Modify: `crates/glide-input/src/lib.rs` (`mod portal_map; pub use portal_map::{PortalCmd, to_portal_cmds, keysym_for_key, keysym_for_char};`)

**Interfaces:**
- Produces:
```rust
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PortalCmd {
    /// Absolute pointer move in the stream's coordinate space.
    Motion { x: f64, y: f64 },
    /// evdev button code (0x110 left, 0x111 right, 0x112 middle).
    Button { code: i32, pressed: bool },
    /// XKB keysym.
    Keysym { sym: i32, pressed: bool },
    /// Discrete scroll steps; vertical when `vertical`, positive = down/right.
    Axis { vertical: bool, steps: i32 },
    /// Pause between commands (drag, double-click).
    Sleep { ms: u64 },
}
pub fn keysym_for_key(k: Key) -> Result<i32, InputError>
pub fn keysym_for_char(c: char) -> i32
pub fn to_portal_cmds(action: &Action) -> Result<Vec<PortalCmd>, InputError>
```
- `to_portal_cmds` rules:
  - **Click:** `Motion` to the point, then for each of `count` clicks: `Button pressed`, `Button released`, with `Sleep{ms:40}` between clicks.
  - **Type:** for each char, `Keysym pressed` then `Keysym released`. `'\n'` and `'\r'` map to Return.
  - **Key combo:** press all keys in order, then release them in reverse order.
  - **Scroll:** if there is a target, `Motion` first. Then `Axis{vertical:true, steps:dy}` if `dy != 0`, and `Axis{vertical:false, steps:dx}` if `dx != 0`.
  - **Drag:** `Motion from`, `Button left pressed`, `Sleep 50`, `Motion to`, `Button left released`.
  - **Wait / Done:** an empty vec.
  - **Element targets:** `Err(InputError::Unsupported(..))`.
  - **`Key::F(n)` outside 1..=12:** `Err(Unsupported)`.

- [ ] **Step 1: Failing tests** (in `portal_map.rs`)
```rust
#[cfg(test)]
mod tests {
    use super::*;
    use glide_core::{ElementRef, MouseButton, Point, Target};

    #[test]
    fn keysyms_for_named_keys() {
        assert_eq!(keysym_for_key(Key::Enter).unwrap(), 0xff0d);
        assert_eq!(keysym_for_key(Key::Ctrl).unwrap(), 0xffe3);
        assert_eq!(keysym_for_key(Key::Meta).unwrap(), 0xffeb);
        assert_eq!(keysym_for_key(Key::PageDown).unwrap(), 0xff56);
        assert_eq!(keysym_for_key(Key::F(1)).unwrap(), 0xffbe);
        assert_eq!(keysym_for_key(Key::F(12)).unwrap(), 0xffc9);
        assert!(keysym_for_key(Key::F(13)).is_err());
        assert_eq!(keysym_for_key(Key::Char('a')).unwrap(), 0x61);
    }

    #[test]
    fn keysyms_for_chars() {
        assert_eq!(keysym_for_char('A'), 0x41);
        assert_eq!(keysym_for_char(' '), 0x20);
        assert_eq!(keysym_for_char('é'), 0xe9);
        assert_eq!(keysym_for_char('€'), 0x0100_20ac);
        assert_eq!(keysym_for_char('\n'), 0xff0d);
    }

    #[test]
    fn double_right_click() {
        let a = Action::Click { target: Target::Point(Point { x: 10, y: 20 }), button: MouseButton::Right, count: 2 };
        assert_eq!(
            to_portal_cmds(&a).unwrap(),
            vec![
                PortalCmd::Motion { x: 10.0, y: 20.0 },
                PortalCmd::Button { code: 0x111, pressed: true },
                PortalCmd::Button { code: 0x111, pressed: false },
                PortalCmd::Sleep { ms: 40 },
                PortalCmd::Button { code: 0x111, pressed: true },
                PortalCmd::Button { code: 0x111, pressed: false },
            ]
        );
    }

    #[test]
    fn combo_presses_then_releases_in_reverse() {
        let a = Action::Key { combo: vec![Key::Ctrl, Key::Char('s')] };
        assert_eq!(
            to_portal_cmds(&a).unwrap(),
            vec![
                PortalCmd::Keysym { sym: 0xffe3, pressed: true },
                PortalCmd::Keysym { sym: 0x73, pressed: true },
                PortalCmd::Keysym { sym: 0x73, pressed: false },
                PortalCmd::Keysym { sym: 0xffe3, pressed: false },
            ]
        );
    }

    #[test]
    fn type_and_scroll_and_drag() {
        let t = to_portal_cmds(&Action::Type { text: "hi".into() }).unwrap();
        assert_eq!(t.len(), 4);
        let s = to_portal_cmds(&Action::Scroll { target: None, dx: 2, dy: -3 }).unwrap();
        assert_eq!(s, vec![PortalCmd::Axis { vertical: true, steps: -3 }, PortalCmd::Axis { vertical: false, steps: 2 }]);
        let d = to_portal_cmds(&Action::Drag {
            from: Target::Point(Point { x: 1, y: 2 }),
            to: Target::Point(Point { x: 3, y: 4 }),
        })
        .unwrap();
        assert_eq!(d[0], PortalCmd::Motion { x: 1.0, y: 2.0 });
        assert_eq!(d.last(), Some(&PortalCmd::Button { code: 0x110, pressed: false }));
    }

    #[test]
    fn wait_done_empty_and_elements_unsupported() {
        assert!(to_portal_cmds(&Action::Wait { ms: 5 }).unwrap().is_empty());
        let el = Target::Element(ElementRef { role: "button".into(), name: "OK".into(), path: vec![] });
        let a = Action::Click { target: el, button: MouseButton::Left, count: 1 };
        assert!(matches!(to_portal_cmds(&a), Err(InputError::Unsupported(_))));
    }
}
```
- [ ] **Step 2:** Run it and verify it fails.
- [ ] **Step 3: Implement**
```rust
use crate::InputError;
use glide_core::{Action, Key, MouseButton, Target};

// (PortalCmd enum as above)

pub fn keysym_for_char(c: char) -> i32 {
    match c {
        '\n' | '\r' => 0xff0d,
        '\t' => 0xff09,
        c if ('\u{20}'..='\u{7e}').contains(&c) || ('\u{a0}'..='\u{ff}').contains(&c) => c as i32,
        c => 0x0100_0000 | c as i32,
    }
}

pub fn keysym_for_key(k: Key) -> Result<i32, InputError> {
    Ok(match k {
        Key::Ctrl => 0xffe3,
        Key::Shift => 0xffe1,
        Key::Alt => 0xffe9,
        Key::Meta => 0xffeb,
        Key::Enter => 0xff0d,
        Key::Tab => 0xff09,
        Key::Escape => 0xff1b,
        Key::Backspace => 0xff08,
        Key::Delete => 0xffff,
        Key::Space => 0x20,
        Key::Up => 0xff52,
        Key::Down => 0xff54,
        Key::Left => 0xff51,
        Key::Right => 0xff53,
        Key::Home => 0xff50,
        Key::End => 0xff57,
        Key::PageUp => 0xff55,
        Key::PageDown => 0xff56,
        Key::F(n @ 1..=12) => 0xffbe + (n as i32 - 1),
        Key::F(n) => return Err(InputError::Unsupported(format!("function key F{n} (only F1-F12 supported)"))),
        Key::Char(c) => keysym_for_char(c),
    })
}

fn button_code(b: MouseButton) -> i32 {
    match b {
        MouseButton::Left => 0x110,
        MouseButton::Right => 0x111,
        MouseButton::Middle => 0x112,
    }
}

fn motion(t: &Target) -> Result<PortalCmd, InputError> {
    match t {
        Target::Point(p) => Ok(PortalCmd::Motion { x: p.x as f64, y: p.y as f64 }),
        Target::Element(e) => Err(InputError::Unsupported(format!(
            "element targets need glide-a11y (Phase 4): {} {:?}",
            e.role, e.name
        ))),
    }
}

pub fn to_portal_cmds(action: &Action) -> Result<Vec<PortalCmd>, InputError> {
    let mut v = Vec::new();
    match action {
        Action::Click { target, button, count } => {
            v.push(motion(target)?);
            let code = button_code(*button);
            for i in 0..(*count).max(1) {
                if i > 0 {
                    v.push(PortalCmd::Sleep { ms: 40 });
                }
                v.push(PortalCmd::Button { code, pressed: true });
                v.push(PortalCmd::Button { code, pressed: false });
            }
        }
        Action::Type { text } => {
            for c in text.chars() {
                let sym = keysym_for_char(c);
                v.push(PortalCmd::Keysym { sym, pressed: true });
                v.push(PortalCmd::Keysym { sym, pressed: false });
            }
        }
        Action::Key { combo } => {
            let syms = combo.iter().map(|k| keysym_for_key(*k)).collect::<Result<Vec<_>, _>>()?;
            v.extend(syms.iter().map(|&sym| PortalCmd::Keysym { sym, pressed: true }));
            v.extend(syms.iter().rev().map(|&sym| PortalCmd::Keysym { sym, pressed: false }));
        }
        Action::Scroll { target, dx, dy } => {
            if let Some(t) = target {
                v.push(motion(t)?);
            }
            if *dy != 0 {
                v.push(PortalCmd::Axis { vertical: true, steps: *dy });
            }
            if *dx != 0 {
                v.push(PortalCmd::Axis { vertical: false, steps: *dx });
            }
        }
        Action::Drag { from, to } => {
            let (a, b) = (motion(from)?, motion(to)?);
            v.push(a);
            v.push(PortalCmd::Button { code: 0x110, pressed: true });
            v.push(PortalCmd::Sleep { ms: 50 });
            v.push(b);
            v.push(PortalCmd::Button { code: 0x110, pressed: false });
        }
        Action::Wait { .. } | Action::Done { .. } => {}
    }
    Ok(v)
}
```
- [ ] **Step 4:** Run `cargo test -p glide-input`, fmt and clippy, then commit `feat(input): portal command mapping (keysyms, evdev buttons)`.

---

### Task 4: `PortalDriver` (Linux, xdg-desktop-portal RemoteDesktop + ScreenCast)

**Files:**
- Create: `crates/glide-input/src/portal.rs` (`#[cfg(target_os = "linux")]`)
- Modify: `crates/glide-input/Cargo.toml`, `crates/glide-input/src/lib.rs`

**Interfaces:**
- Consumes: `PortalCmd` and `to_portal_cmds` (Task 3); `InputDriver::input_space` (Task 2).
- Produces (Linux only):
  - `PortalDriver::connect(restore_token_file: Option<std::path::PathBuf>) -> Result<PortalDriver, InputError>`. This blocks until the session has started, which may show the desktop's permission dialog. Afterwards it saves any new restore token to the file (creating parent dirs; mode 0600 on unix via `OpenOptionsExt`).
  - `impl InputDriver for PortalDriver`:
    - `perform` maps through `to_portal_cmds` and runs each command in order. `Sleep` uses `std::thread::sleep`.
    - Before returning an error mid-sequence, it best-effort releases every key and button pressed so far in that action, so nothing is left held.
    - `input_space()` returns the stream's `size()`.
  - The session is closed when the driver is dropped.

Design (no `unsafe`):
- `connect` spawns a worker `std::thread` that builds a `tokio::runtime::Builder::new_current_thread().enable_all()` runtime. Inside it, the worker:
  1. creates `RemoteDesktop` and `Screencast` proxies;
  2. calls `create_session`;
  3. calls `select_devices` with `KEYBOARD | POINTER`, `PersistMode::ExplicitlyRevoked`, and the restore token if the file exists;
  4. calls `select_sources` with `MONITOR`, `multiple(false)` and `CursorMode::EMBEDDED`;
  5. calls `start(&session, None, ..).await?.response()?`;
  6. reads `streams()[0]`: `pipe_wire_node_id()` and `size()`;
  7. sends `Ok((size, token))` back over a `std::sync::mpsc` channel;
  8. loops receiving `(Vec<PortalCmd>, std::sync::mpsc::Sender<Result<(), InputError>>)` jobs and runs them with `notify_pointer_motion_absolute(&session, node, x, y, Default::default())`, `notify_pointer_button`, `notify_keyboard_keysym` and `notify_pointer_axis_discrete`.
- `PortalDriver` holds the job `Sender` and the stream size. On drop, it closes the job sender, so the worker loop ends and closes the session.
- Verify every ashpd name against `~/.cargo/registry/src/*/ashpd-0.14.*/src/desktop/{remote_desktop,screencast}.rs` and the module docs. If a name differs, adapt to the real API. Note: the restore token for a combined session is returned in the `start` response, `SelectedDevices::restore_token()`.

- [ ] **Step 1:** Add to `crates/glide-input/Cargo.toml`:
```toml
[target.'cfg(target_os = "linux")'.dependencies]
ashpd = { version = "0.14", default-features = false, features = ["tokio", "remote_desktop", "screencast"] }
tokio = { workspace = true }
```
Verify the feature names in ashpd's Cargo.toml.
- [ ] **Step 2:** Write `portal.rs` following the design. Add one `#[ignore = "shows the desktop permission dialog; run manually on Wayland"]` test that connects and performs a zero-length scroll (`Scroll { target: None, dx: 0, dy: 0 }` produces no commands, so use `Action::Wait`, which produces none either). Assert `input_space()` is `Some` with nonzero size. **Do not run it.**
- [ ] **Step 3:** Export it in `lib.rs` with `#[cfg(target_os = "linux")] mod portal;` and `#[cfg(target_os = "linux")] pub use portal::PortalDriver;`.
- [ ] **Step 4:** Run `cargo build --workspace`, `cargo test --workspace` (unit tests only), fmt, clippy, and `cargo +1.94.1 check --workspace --locked`. Commit `feat(input): Wayland input via xdg-desktop-portal RemoteDesktop (PortalDriver)`.

---

### Task 5: Driver selection in the CLI, plus docs

**Files:**
- Modify: `crates/glide/src/main.rs`, `crates/glide/src/config.rs` (or a new `crates/glide/src/input.rs`), `README.md`, `CHANGELOG.md`

**Interfaces:**
- Produces:
  - A pure `fn choose_input(os_linux: bool, session_type: Option<&str>, override_env: Option<&str>) -> InputKind`, with `InputKind { Enigo, Portal }`:
    - an override of `"portal"` → Portal, and `"x11"` or `"enigo"` → Enigo;
    - otherwise, Linux with session type `"wayland"` → Portal;
    - everything else → Enigo.
  - `fn make_input(kind) -> anyhow::Result<Box<dyn InputDriver>>`. Portal uses the token file `<data_dir>/glide/portal-restore-token`, and is cfg-gated to Linux. On non-Linux it falls back to Enigo.
  - Both `glide do` (non-dry-run) and the direct `click/type/key/scroll` commands use `make_input(choose_input(...))`.
  - When the portal is chosen, print to stderr once: `glide: Wayland detected — using the desktop remote-control portal (approve the permission dialog once)`.

- [ ] **Step 1:** Write unit tests for `choose_input`, covering every branch. They must fail first.
- [ ] **Step 2:** Implement and wire it. `--dry-run` must still never construct any real driver.
- [ ] **Step 3: Docs.**
  - README: replace the X11-only note with "X11 and Wayland (GNOME, KDE, wlroots). On Wayland, Glide uses your desktop's screenshot and remote-control portals; approve the permission dialog the first time. Set `GLIDE_INPUT=x11` to force the X11 path."
  - Remove "Native Wayland is next" from the status callout and the roadmap row ("agent loop + Wayland done").
  - CHANGELOG Unreleased: "Native Wayland: capture via GNOME Shell/portal/wlroots (xcap 0.10) and input via the xdg-desktop-portal RemoteDesktop session (consent once, restore token saved)."
- [ ] **Step 4:** Run `cargo test --workspace`, fmt, clippy and the MSRV check. Commit `feat(cli): auto-select Wayland portal input; docs`.

The controller does a manual run on the dev machine afterwards (GNOME Wayland) and reports the result to the user. No v0.2.0 tag is made without the user.
