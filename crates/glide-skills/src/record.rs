//! Teach by demonstrating: turn a recording of the user's own mouse and
//! keyboard into a skill.
//!
//! The builder ([`skill_from_events`]) is pure and always compiled. The live
//! listener ([`listen::record`], feature `record`) uses `rdev` global input
//! hooks, which exist on X11, Windows and macOS but not on Wayland.
//!
//! Recording rules:
//! - consecutive typed characters become one `type` step;
//! - a modifier (ctrl/alt/meta, or shift with a non-character key) held while
//!   a key goes down becomes a `key` combo;
//! - a second (or third) click of the same button within
//!   [`DOUBLE_CLICK_MS`] at the same spot raises the previous click's count;
//! - consecutive scrolls at the same spot are summed into one step;
//! - the stop hotkey **Ctrl+Alt+End** ends the recording and is not recorded.
use crate::{make_target, Gray, Skill, SkillError, Step, StepTarget, MAX_NAME_CHARS};
use glide_capture::Frame;
use glide_core::{Action, Key, MouseButton, Point, Target, MAX_SCROLL, MAX_TYPE_CHARS};
use glide_engine::ShotMap;
use std::sync::Arc;

/// Longest gap between two clicks that still makes a double click.
pub const DOUBLE_CLICK_MS: u64 = 400;
/// Furthest apart (input units, per axis) two clicks of a double click may be.
pub const DOUBLE_CLICK_SLOP: i32 = 4;

/// One input event as the listener saw it. Coordinates are in input space
/// (what `ShotMap::to_screen` produces).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RawEvent {
    Click {
        x: i32,
        y: i32,
        button: MouseButton,
    },
    KeyDown(Key),
    KeyUp(Key),
    /// A printable character typed without ctrl/alt/meta held.
    Text(char),
    Scroll {
        dx: i32,
        dy: i32,
        x: i32,
        y: i32,
    },
}

/// A recorded event with when it happened and, for clicks (and the first
/// scroll of a run), the shot-space screenshot taken *before* it plus the map
/// between that shot and input space.
#[derive(Debug, Clone)]
pub struct Recorded {
    pub event: RawEvent,
    /// Milliseconds since the recording started.
    pub at_ms: u64,
    pub shot: Option<(Arc<Frame>, ShotMap)>,
}

fn is_modifier(k: Key) -> bool {
    matches!(k, Key::Ctrl | Key::Shift | Key::Alt | Key::Meta)
}

/// Modifier keys currently held, in a fixed order (ctrl, alt, shift, meta).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

impl Modifiers {
    /// Track a key event; returns true if it was a modifier.
    pub fn update(&mut self, ev: &RawEvent) -> bool {
        let (k, down) = match ev {
            RawEvent::KeyDown(k) => (*k, true),
            RawEvent::KeyUp(k) => (*k, false),
            _ => return false,
        };
        match k {
            Key::Ctrl => self.ctrl = down,
            Key::Alt => self.alt = down,
            Key::Shift => self.shift = down,
            Key::Meta => self.meta = down,
            _ => return false,
        }
        true
    }

    /// Whether `ev` is the stop hotkey (Ctrl+Alt+End) given these modifiers.
    pub fn is_stop(&self, ev: &RawEvent) -> bool {
        self.ctrl && self.alt && matches!(ev, RawEvent::KeyDown(Key::End))
    }

    fn combo(&self, key: Key) -> Vec<Key> {
        let mut c = Vec::new();
        if self.ctrl {
            c.push(Key::Ctrl);
        }
        if self.alt {
            c.push(Key::Alt);
        }
        // Shift alone with a character is just typing; keep it for the rest
        // (shift+tab) or when it joins another modifier (ctrl+shift+t).
        let with_other = self.ctrl || self.alt || self.meta;
        if self.shift && (with_other || !matches!(key, Key::Char(_))) {
            c.push(Key::Shift);
        }
        if self.meta {
            c.push(Key::Meta);
        }
        c.push(key);
        c
    }
}

/// Where the last click step was, for double-click detection.
struct LastClick {
    step: usize,
    at_ms: u64,
    x: i32,
    y: i32,
    button: MouseButton,
}

/// The open scroll run, for summing consecutive scrolls.
struct LastScroll {
    step: usize,
    x: i32,
    y: i32,
}

struct Builder {
    steps: Vec<Step>,
    text: String,
    last_click: Option<LastClick>,
    last_scroll: Option<LastScroll>,
}

impl Builder {
    fn flush_text(&mut self) {
        if !self.text.is_empty() {
            let text = std::mem::take(&mut self.text);
            self.steps.push(Step {
                intent: "type text".into(),
                action: Action::Type { text },
                target: None,
            });
        }
    }

    /// Ends open click/scroll runs and pending text before a new kind of step.
    fn break_runs(&mut self) {
        self.flush_text();
        self.last_click = None;
        self.last_scroll = None;
    }

    fn push_text(&mut self, c: char) {
        self.last_click = None;
        self.last_scroll = None;
        // A skill file cannot express `{{`, so split it across two steps.
        let splits_braces = c == '{' && self.text.ends_with('{');
        if splits_braces || self.text.chars().count() >= MAX_TYPE_CHARS {
            self.flush_text();
        }
        self.text.push(c);
    }
}

fn button_name(b: MouseButton) -> &'static str {
    match b {
        MouseButton::Left => "left",
        MouseButton::Right => "right",
        MouseButton::Middle => "middle",
    }
}

/// The shot-space point and template for an input-space point.
fn target_at(
    shot: &(Arc<Frame>, ShotMap),
    x: i32,
    y: i32,
    what: &str,
) -> Result<(Point, StepTarget), SkillError> {
    let (frame, map) = shot;
    let screen = Point { x, y };
    if !map.contains_screen(screen) {
        return Err(SkillError::Invalid(format!(
            "{what} at ({x}, {y}) is outside the primary screen; \
             only the primary monitor can be recorded"
        )));
    }
    let p = map.to_shot(screen);
    Ok((p, make_target(&Gray::from_rgba(frame), p)?))
}

/// Build a skill from a recording. Events after the stop hotkey are ignored.
pub fn skill_from_events(
    name: &str,
    description: &str,
    events: &[Recorded],
) -> Result<Skill, SkillError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(SkillError::Invalid("skill name is empty".into()));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(SkillError::Invalid(format!(
            "skill name is longer than {MAX_NAME_CHARS} characters"
        )));
    }
    let mut mods = Modifiers::default();
    let mut b = Builder {
        steps: Vec::new(),
        text: String::new(),
        last_click: None,
        last_scroll: None,
    };
    for (i, r) in events.iter().enumerate() {
        if mods.is_stop(&r.event) {
            break;
        }
        if mods.update(&r.event) {
            continue;
        }
        match r.event {
            RawEvent::KeyUp(_) => {}
            RawEvent::Text(c) if mods.ctrl || mods.alt || mods.meta => {
                // The listener should send these as KeyDown; be safe anyway.
                b.break_runs();
                push_key(&mut b, &mods, Key::Char(c.to_ascii_lowercase()));
            }
            RawEvent::Text(c) => {
                if c.is_control() {
                    continue;
                }
                b.push_text(c);
            }
            RawEvent::KeyDown(k) => {
                debug_assert!(!is_modifier(k));
                b.break_runs();
                push_key(&mut b, &mods, k);
            }
            RawEvent::Click { x, y, button } => {
                b.flush_text();
                b.last_scroll = None;
                if let Some(last) = &b.last_click {
                    let same_spot = (last.x - x).abs() <= DOUBLE_CLICK_SLOP
                        && (last.y - y).abs() <= DOUBLE_CLICK_SLOP;
                    let quick = r.at_ms.saturating_sub(last.at_ms) <= DOUBLE_CLICK_MS;
                    let step = last.step;
                    if same_spot && quick && last.button == button {
                        if let Action::Click { count, .. } = &mut b.steps[step].action {
                            if *count < 3 {
                                *count += 1;
                                b.steps[step].intent = format!(
                                    "{} click {} at ({x}, {y})",
                                    if *count == 2 { "double" } else { "triple" },
                                    button_name(button)
                                );
                                b.last_click = Some(LastClick {
                                    step,
                                    at_ms: r.at_ms,
                                    x,
                                    y,
                                    button,
                                });
                                continue;
                            }
                        }
                    }
                }
                let Some(shot) = &r.shot else {
                    return Err(SkillError::Invalid(format!(
                        "event {} (click at ({x}, {y})) has no screenshot",
                        i + 1
                    )));
                };
                let (p, target) = target_at(shot, x, y, "click")?;
                b.last_click = Some(LastClick {
                    step: b.steps.len(),
                    at_ms: r.at_ms,
                    x,
                    y,
                    button,
                });
                b.steps.push(Step {
                    intent: format!("click {} at ({x}, {y})", button_name(button)),
                    action: Action::Click {
                        target: Target::Point(p),
                        button,
                        count: 1,
                    },
                    target: Some(target),
                });
            }
            RawEvent::Scroll { dx, dy, x, y } => {
                b.flush_text();
                b.last_click = None;
                if let Some(last) = &b.last_scroll {
                    let same_spot = (last.x - x).abs() <= DOUBLE_CLICK_SLOP
                        && (last.y - y).abs() <= DOUBLE_CLICK_SLOP;
                    if same_spot {
                        if let Action::Scroll {
                            dx: sdx, dy: sdy, ..
                        } = &mut b.steps[last.step].action
                        {
                            let nx = *sdx + dx;
                            let ny = *sdy + dy;
                            if nx.abs() <= MAX_SCROLL && ny.abs() <= MAX_SCROLL {
                                (*sdx, *sdy) = (nx, ny);
                                continue;
                            }
                        }
                    }
                }
                let (target, step_target) = match &r.shot {
                    Some(shot) => {
                        let (p, t) = target_at(shot, x, y, "scroll")?;
                        (Some(Target::Point(p)), Some(t))
                    }
                    None => (None, None),
                };
                b.last_scroll = Some(LastScroll {
                    step: b.steps.len(),
                    x,
                    y,
                });
                b.steps.push(Step {
                    intent: format!("scroll at ({x}, {y})"),
                    action: Action::Scroll {
                        target,
                        dx: dx.clamp(-MAX_SCROLL, MAX_SCROLL),
                        dy: dy.clamp(-MAX_SCROLL, MAX_SCROLL),
                    },
                    target: step_target,
                });
            }
        }
    }
    b.flush_text();
    if b.steps.is_empty() {
        return Err(SkillError::Invalid(
            "the recording has no steps, so there is nothing to save".into(),
        ));
    }
    let skill = Skill {
        name: name.to_string(),
        description: glide_safety::sanitize(description, crate::MAX_DESCRIPTION_CHARS),
        params: Default::default(),
        steps: b.steps,
        version: 1,
    };
    skill.validate()?;
    Ok(skill)
}

fn push_key(b: &mut Builder, mods: &Modifiers, k: Key) {
    let combo = mods.combo(k);
    let names: Vec<String> = combo.iter().map(|k| k.name()).collect();
    b.steps.push(Step {
        intent: format!("press {}", names.join("+")),
        action: Action::Key { combo },
        target: None,
    });
}

#[cfg(feature = "record")]
pub mod listen {
    //! The live recorder: `rdev` global hooks on their own thread, events over
    //! a channel. Never run in tests.
    use super::{Modifiers, RawEvent, Recorded};
    use glide_capture::Capturer;
    use glide_core::{Key, MouseButton};
    use glide_engine::ShotMap;
    use std::sync::mpsc;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// Shot-space long side, as `glide do` uses.
    pub const SHOT_MAX_SIDE: u32 = 1280;
    /// A cached "before" screenshot older than this is refreshed when the
    /// input is quiet or the mouse moves.
    const SHOT_MAX_AGE: Duration = Duration::from_millis(400);
    /// How long after a click or key the screen is given to change before
    /// the next "before" shot is taken.
    const SETTLE: Duration = Duration::from_millis(300);

    enum Msg {
        Move,
        /// An event and when the listener saw it.
        Event(RawEvent, Instant),
        Failed(String),
    }

    fn map_key(k: rdev::Key) -> Option<Key> {
        use rdev::Key as R;
        Some(match k {
            R::ControlLeft | R::ControlRight => Key::Ctrl,
            R::ShiftLeft | R::ShiftRight => Key::Shift,
            R::Alt => Key::Alt,
            R::MetaLeft | R::MetaRight => Key::Meta,
            R::Return | R::KpReturn => Key::Enter,
            R::Tab => Key::Tab,
            R::Escape => Key::Escape,
            R::Backspace => Key::Backspace,
            R::Delete | R::KpDelete => Key::Delete,
            R::Space => Key::Space,
            R::UpArrow => Key::Up,
            R::DownArrow => Key::Down,
            R::LeftArrow => Key::Left,
            R::RightArrow => Key::Right,
            R::Home => Key::Home,
            R::End => Key::End,
            R::PageUp => Key::PageUp,
            R::PageDown => Key::PageDown,
            R::F1 => Key::F(1),
            R::F2 => Key::F(2),
            R::F3 => Key::F(3),
            R::F4 => Key::F(4),
            R::F5 => Key::F(5),
            R::F6 => Key::F(6),
            R::F7 => Key::F(7),
            R::F8 => Key::F(8),
            R::F9 => Key::F(9),
            R::F10 => Key::F(10),
            R::F11 => Key::F(11),
            R::F12 => Key::F(12),
            other => Key::Char(us_char(other)?),
        })
    }

    /// The unshifted character of a key on a US layout (for combos like ctrl+s).
    fn us_char(k: rdev::Key) -> Option<char> {
        use rdev::Key as R;
        Some(match k {
            R::KeyA => 'a',
            R::KeyB => 'b',
            R::KeyC => 'c',
            R::KeyD => 'd',
            R::KeyE => 'e',
            R::KeyF => 'f',
            R::KeyG => 'g',
            R::KeyH => 'h',
            R::KeyI => 'i',
            R::KeyJ => 'j',
            R::KeyK => 'k',
            R::KeyL => 'l',
            R::KeyM => 'm',
            R::KeyN => 'n',
            R::KeyO => 'o',
            R::KeyP => 'p',
            R::KeyQ => 'q',
            R::KeyR => 'r',
            R::KeyS => 's',
            R::KeyT => 't',
            R::KeyU => 'u',
            R::KeyV => 'v',
            R::KeyW => 'w',
            R::KeyX => 'x',
            R::KeyY => 'y',
            R::KeyZ => 'z',
            R::Num0 | R::Kp0 => '0',
            R::Num1 | R::Kp1 => '1',
            R::Num2 | R::Kp2 => '2',
            R::Num3 | R::Kp3 => '3',
            R::Num4 | R::Kp4 => '4',
            R::Num5 | R::Kp5 => '5',
            R::Num6 | R::Kp6 => '6',
            R::Num7 | R::Kp7 => '7',
            R::Num8 | R::Kp8 => '8',
            R::Num9 | R::Kp9 => '9',
            R::Minus | R::KpMinus => '-',
            R::Equal => '=',
            R::KpPlus => '+',
            R::KpMultiply => '*',
            R::KpDivide | R::Slash => '/',
            R::LeftBracket => '[',
            R::RightBracket => ']',
            R::SemiColon => ';',
            R::Quote => '\'',
            R::BackSlash | R::IntlBackslash => '\\',
            R::BackQuote => '`',
            R::Comma => ',',
            R::Dot => '.',
            _ => return None,
        })
    }

    /// Translates rdev events on the listener thread.
    struct Translator {
        mods: Modifiers,
        x: f64,
        y: f64,
    }

    impl Translator {
        fn translate(&mut self, ev: &rdev::Event, at: Instant) -> Option<Msg> {
            use rdev::EventType as E;
            let raw = match ev.event_type {
                E::MouseMove { x, y } => {
                    (self.x, self.y) = (x, y);
                    return Some(Msg::Move);
                }
                E::ButtonPress(b) => RawEvent::Click {
                    x: self.x.round() as i32,
                    y: self.y.round() as i32,
                    button: match b {
                        rdev::Button::Left => MouseButton::Left,
                        rdev::Button::Right => MouseButton::Right,
                        rdev::Button::Middle => MouseButton::Middle,
                        rdev::Button::Unknown(_) => return None,
                    },
                },
                E::ButtonRelease(_) => return None,
                // rdev: positive is up/right; glide: positive dy is down.
                E::Wheel { delta_x, delta_y } => RawEvent::Scroll {
                    dx: delta_x.clamp(-50, 50) as i32,
                    dy: (-delta_y).clamp(-50, 50) as i32,
                    x: self.x.round() as i32,
                    y: self.y.round() as i32,
                },
                E::KeyRelease(k) => RawEvent::KeyUp(map_key(k)?),
                E::KeyPress(k) => {
                    let mapped = map_key(k);
                    let chorded = self.mods.ctrl || self.mods.alt || self.mods.meta;
                    let typed = ev
                        .name
                        .as_deref()
                        .and_then(|s| {
                            let mut it = s.chars();
                            match (it.next(), it.next()) {
                                (Some(c), None) if !c.is_control() => Some(c),
                                _ => None,
                            }
                        })
                        .filter(|_| !chorded)
                        .filter(|_| !matches!(mapped, Some(m) if super::is_modifier(m)));
                    match (typed, mapped) {
                        (Some(c), _) => RawEvent::Text(c),
                        (None, Some(m)) => RawEvent::KeyDown(m),
                        (None, None) => return None,
                    }
                }
            };
            self.mods.update(&raw);
            Some(Msg::Event(raw, at))
        }
    }

    /// Why recording failed.
    #[derive(Debug, thiserror::Error)]
    pub enum RecordError {
        #[error("could not listen to input: {0}")]
        Listen(String),
        #[error("screen capture failed: {0}")]
        Capture(String),
    }

    fn capture(
        capturer: &dyn Capturer,
    ) -> Result<(Arc<glide_capture::Frame>, ShotMap), RecordError> {
        let screen = capturer
            .capture_primary()
            .map_err(|e| RecordError::Capture(e.to_string()))?;
        let shot = screen.frame.downscale_to_max(SHOT_MAX_SIDE);
        let map = ShotMap::new(&screen, shot.width, shot.height);
        Ok((Arc::new(shot), map))
    }

    type Shot = (Arc<glide_capture::Frame>, ShotMap);

    struct Shots {
        latest: (Shot, Instant),
        older: Option<(Shot, Instant)>,
    }

    impl Shots {
        /// Recapture when the cached shot is old or predates the last
        /// user-caused change, but only once that change has had
        /// [`SETTLE`] to show on screen.
        fn refresh_if_due(
            &mut self,
            capturer: &dyn Capturer,
            changed_at: Option<Instant>,
        ) -> Result<(), RecordError> {
            let taken = self.latest.1;
            let stale = taken.elapsed() > SHOT_MAX_AGE || changed_at.is_some_and(|c| taken < c);
            let settled = changed_at.is_none_or(|c| c.elapsed() >= SETTLE);
            if stale && settled {
                let started = Instant::now();
                let shot = capture(capturer)?;
                let prev = std::mem::replace(&mut self.latest, (shot, started));
                self.older = Some(prev);
            }
            Ok(())
        }

        /// The newest shot whose capture started before `at`.
        fn before(&self, at: Instant) -> Shot {
            match &self.older {
                Some((older, _)) if self.latest.1 > at => older.clone(),
                _ => self.latest.0.clone(),
            }
        }
    }

    /// Record until the stop hotkey (Ctrl+Alt+End). Clicks carry the
    /// screenshot cached *before* the click (whose capture started before the
    /// click). It is refreshed when input is quiet or the mouse moves, if it
    /// is older than 400 ms or predates the last click/key, once that change
    /// has had 300 ms to show on screen.
    ///
    /// The listener thread cannot be stopped (rdev has no API for it); it is
    /// left running and ends with the process. `on_event` is called after
    /// each recorded step-worthy event (for progress output).
    pub fn record(
        capturer: &dyn Capturer,
        mut on_event: impl FnMut(&RawEvent),
    ) -> Result<Vec<Recorded>, RecordError> {
        let (tx, rx) = mpsc::channel::<Msg>();
        let err_tx = tx.clone();
        std::thread::Builder::new()
            .name("glide-record".into())
            .spawn(move || {
                let mut t = Translator {
                    mods: Modifiers::default(),
                    x: 0.0,
                    y: 0.0,
                };
                let r = rdev::listen(move |ev| {
                    // Stamp here: the main thread may be busy capturing.
                    let at = Instant::now();
                    if let Some(m) = t.translate(&ev, at) {
                        let _ = tx.send(m);
                    }
                });
                if let Err(e) = r {
                    let _ = err_tx.send(Msg::Failed(format!("{e:?}")));
                }
            })
            .map_err(|e| RecordError::Listen(e.to_string()))?;

        let start = Instant::now();
        // Latest "before" shot and when its capture started, plus the one
        // before it (used if the latest was started after the event).
        let mut shots = Shots {
            latest: (capture(capturer)?, start),
            older: None,
        };
        // When the screen last changed because of the user (click or key).
        let mut changed_at: Option<Instant> = None;
        let mut mods = Modifiers::default();
        let mut prev_scroll = false;
        let mut events = Vec::new();
        loop {
            let msg = match rx.recv_timeout(Duration::from_millis(150)) {
                Ok(m) => m,
                Err(mpsc::RecvTimeoutError::Timeout) => Msg::Move,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(RecordError::Listen("the input listener stopped".into()))
                }
            };
            let (ev, at) = match msg {
                Msg::Failed(e) => return Err(RecordError::Listen(e)),
                Msg::Move => {
                    shots.refresh_if_due(capturer, changed_at)?;
                    continue;
                }
                Msg::Event(ev, at) => (ev, at),
            };
            if mods.is_stop(&ev) {
                return Ok(events);
            }
            let is_mod = mods.update(&ev);
            let shot = match ev {
                RawEvent::Click { .. } => Some(shots.before(at)),
                RawEvent::Scroll { .. } if !prev_scroll => Some(shots.before(at)),
                _ => None,
            };
            prev_scroll = matches!(ev, RawEvent::Scroll { .. });
            if !is_mod && !matches!(ev, RawEvent::KeyUp(_)) {
                on_event(&ev);
                changed_at = Some(at);
            }
            events.push(Recorded {
                event: ev,
                at_ms: at.saturating_duration_since(start).as_millis() as u64,
                shot,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Arc<Frame> {
        let (w, h) = (200u32, 120u32);
        let mut rgba = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = ((x * 7 + y * 13) % 251) as u8;
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
        }
        Arc::new(Frame {
            width: w,
            height: h,
            rgba,
        })
    }

    /// Shot is 200x120; the screen is twice as big at origin (0, 0).
    fn shot() -> Option<(Arc<Frame>, ShotMap)> {
        Some((frame(), ShotMap::for_input_space(200, 120, 400, 240)))
    }

    fn ev(event: RawEvent, at_ms: u64) -> Recorded {
        let shot = match event {
            RawEvent::Click { .. } | RawEvent::Scroll { .. } => shot(),
            _ => None,
        };
        Recorded { event, at_ms, shot }
    }

    fn text(s: &str, at: u64) -> Vec<Recorded> {
        s.chars().map(|c| ev(RawEvent::Text(c), at)).collect()
    }

    fn click(x: i32, y: i32, at: u64) -> Recorded {
        ev(
            RawEvent::Click {
                x,
                y,
                button: MouseButton::Left,
            },
            at,
        )
    }

    fn build(events: &[Recorded]) -> Skill {
        skill_from_events("demo", "recorded", events).unwrap()
    }

    #[test]
    fn coalesces_typed_text() {
        let mut evs = vec![ev(RawEvent::KeyDown(Key::Shift), 0)];
        evs.extend(text("H", 1));
        evs.push(ev(RawEvent::KeyUp(Key::Shift), 2));
        evs.extend(text("ello there", 3));
        evs.push(ev(RawEvent::KeyDown(Key::Enter), 4));
        evs.extend(text("x", 5));
        let s = build(&evs);
        let actions: Vec<_> = s.steps.iter().map(|s| s.action.clone()).collect();
        assert_eq!(
            actions,
            vec![
                Action::Type {
                    text: "Hello there".into()
                },
                Action::Key {
                    combo: vec![Key::Enter]
                },
                Action::Type { text: "x".into() },
            ]
        );
    }

    #[test]
    fn typed_double_braces_are_split() {
        let s = build(&text("a{{b", 0));
        let texts: Vec<_> = s
            .steps
            .iter()
            .map(|s| match &s.action {
                Action::Type { text } => text.clone(),
                a => panic!("{a:?}"),
            })
            .collect();
        assert_eq!(texts, vec!["a{", "{b"]);
    }

    #[test]
    fn modifier_plus_key_is_a_combo() {
        let evs = vec![
            ev(RawEvent::KeyDown(Key::Ctrl), 0),
            ev(RawEvent::KeyDown(Key::Shift), 1),
            ev(RawEvent::KeyDown(Key::Char('t')), 2),
            ev(RawEvent::KeyUp(Key::Char('t')), 3),
            ev(RawEvent::KeyUp(Key::Shift), 4),
            ev(RawEvent::KeyDown(Key::Char('s')), 5),
            ev(RawEvent::KeyUp(Key::Ctrl), 6),
            ev(RawEvent::KeyDown(Key::Shift), 7),
            ev(RawEvent::KeyDown(Key::Tab), 8),
            ev(RawEvent::KeyUp(Key::Shift), 9),
        ];
        let s = build(&evs);
        let combos: Vec<_> = s
            .steps
            .iter()
            .map(|s| match &s.action {
                Action::Key { combo } => combo.clone(),
                a => panic!("{a:?}"),
            })
            .collect();
        assert_eq!(
            combos,
            vec![
                vec![Key::Ctrl, Key::Shift, Key::Char('t')],
                vec![Key::Ctrl, Key::Char('s')],
                vec![Key::Shift, Key::Tab],
            ]
        );
        assert_eq!(s.steps[1].intent, "press ctrl+s");
    }

    #[test]
    fn quick_second_click_at_same_spot_is_a_double_click() {
        let s = build(&[click(100, 60, 1000), click(101, 61, 1300)]);
        assert_eq!(s.steps.len(), 1);
        match &s.steps[0].action {
            Action::Click { count, target, .. } => {
                assert_eq!(*count, 2);
                // Screen (100, 60) is shot (50, 30).
                assert_eq!(*target, Target::Point(Point { x: 50, y: 30 }));
            }
            a => panic!("{a:?}"),
        }
        assert!(s.steps[0].target.is_some());
        assert_eq!(s.steps[0].target.as_ref().unwrap().fallback_point, [50, 30]);
    }

    #[test]
    fn slow_or_distant_clicks_stay_separate() {
        let s = build(&[click(100, 60, 1000), click(100, 60, 1401)]);
        assert_eq!(s.steps.len(), 2);
        let s = build(&[click(100, 60, 1000), click(150, 60, 1100)]);
        assert_eq!(s.steps.len(), 2);
        let mut right = click(100, 60, 1100);
        right.event = RawEvent::Click {
            x: 100,
            y: 60,
            button: MouseButton::Right,
        };
        let s = build(&[click(100, 60, 1000), right]);
        assert_eq!(s.steps.len(), 2);
    }

    #[test]
    fn stop_hotkey_ends_the_recording_and_is_not_recorded() {
        let mut evs = text("hi", 0);
        evs.push(ev(RawEvent::KeyDown(Key::Ctrl), 10));
        evs.push(ev(RawEvent::KeyDown(Key::Alt), 11));
        evs.push(ev(RawEvent::KeyDown(Key::End), 12));
        evs.extend(text("after", 13));
        let s = build(&evs);
        assert_eq!(
            s.steps.iter().map(|s| &s.action).collect::<Vec<_>>(),
            vec![&Action::Type { text: "hi".into() }]
        );
        // End alone, or with only one of the modifiers, is an ordinary key.
        let evs = vec![
            ev(RawEvent::KeyDown(Key::Ctrl), 0),
            ev(RawEvent::KeyDown(Key::End), 1),
        ];
        assert_eq!(
            build(&evs).steps[0].action,
            Action::Key {
                combo: vec![Key::Ctrl, Key::End]
            }
        );
    }

    #[test]
    fn scrolls_are_summed_and_mapped() {
        let s = build(&[
            ev(
                RawEvent::Scroll {
                    dx: 0,
                    dy: 1,
                    x: 40,
                    y: 40,
                },
                0,
            ),
            ev(
                RawEvent::Scroll {
                    dx: 0,
                    dy: 1,
                    x: 40,
                    y: 40,
                },
                10,
            ),
            ev(
                RawEvent::Scroll {
                    dx: 0,
                    dy: 1,
                    x: 41,
                    y: 40,
                },
                20,
            ),
        ]);
        assert_eq!(s.steps.len(), 1);
        assert_eq!(
            s.steps[0].action,
            Action::Scroll {
                target: Some(Target::Point(Point { x: 20, y: 20 })),
                dx: 0,
                dy: 3
            }
        );
    }

    #[test]
    fn click_without_shot_or_off_screen_is_an_error() {
        let mut c = click(10, 10, 0);
        c.shot = None;
        assert!(skill_from_events("demo", "", &[c]).is_err());
        let e = skill_from_events("demo", "", &[click(500, 10, 0)]).unwrap_err();
        assert!(e.to_string().contains("primary"), "{e}");
    }

    #[test]
    fn empty_recording_or_bad_name_is_an_error() {
        assert!(skill_from_events("demo", "", &[]).is_err());
        let only_mods = vec![
            ev(RawEvent::KeyDown(Key::Ctrl), 0),
            ev(RawEvent::KeyUp(Key::Ctrl), 1),
        ];
        assert!(skill_from_events("demo", "", &only_mods).is_err());
        assert!(skill_from_events(" ", "", &text("a", 0)).is_err());
    }

    #[test]
    fn result_round_trips_through_yaml() {
        let mut evs = vec![click(100, 60, 0)];
        evs.extend(text("hello", 500));
        let s = build(&evs);
        assert_eq!(crate::parse(&crate::to_yaml(&s).unwrap()).unwrap(), s);
    }
}
