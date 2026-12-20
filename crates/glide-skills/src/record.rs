//! Teach by demonstrating: turn a recording of the user's own mouse and
//! keyboard into a skill.
//!
//! Everything here except [`listen`] is pure and always compiled: the
//! [`Translator`] (platform-neutral input events to [`RawEvent`]s), the
//! [`ShotCache`] that picks a "before" screenshot for a click, and the
//! builder [`skill_from_events`]. The live listener ([`listen::record`],
//! feature `record`) uses `rdev` global input hooks, which exist on X11,
//! Windows and macOS but not on Wayland.
//!
//! Recording rules:
//! - consecutive typed characters become one `type` step; text typed with
//!   AltGr (or Option on macOS) is text, not a combo;
//! - a modifier (ctrl/alt/meta, or shift with a non-character key) held while
//!   a key goes down becomes a `key` combo;
//! - a second (or third) click of the same button within
//!   [`DOUBLE_CLICK_MS`] at the same spot raises the previous click's count;
//! - consecutive scrolls at the same spot are summed into one step;
//! - a click or scroll gets a template only from a screenshot taken after the
//!   previous change (click, key, text or scroll) and before the event;
//!   otherwise its step has no template and says so in its intent;
//! - the stop hotkey **Ctrl+Alt+End** (Ctrl+Option+fn+Right on a Mac
//!   keyboard) ends the recording and is not recorded;
//! - modifier+click, clicks before any mouse movement and ambiguous AltGr
//!   input are refused: the recording fails rather than guess.
use crate::{make_target, Gray, Skill, SkillError, Step, MAX_NAME_CHARS};
use glide_core::{Action, Key, MouseButton, Point, Target, MAX_SCROLL, MAX_TYPE_CHARS};
use glide_engine::ShotMap;
use std::sync::Arc;

/// Longest gap between two clicks that still makes a double click.
pub const DOUBLE_CLICK_MS: u64 = 400;
/// Furthest apart (input units, per axis) two clicks of a double click may be.
pub const DOUBLE_CLICK_SLOP: i32 = 4;
/// Intent note for a click or scroll recorded without a template.
pub const NO_TEMPLATE_NOTE: &str = "no template (screen was changing)";

/// One input event as the recorder saw it. Coordinates are in input space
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
    /// A printable character typed as text (no ctrl/alt/meta combo).
    Text(char),
    Scroll {
        dx: i32,
        dy: i32,
        x: i32,
        y: i32,
    },
    /// Input the recorder refuses to guess about; building fails on it.
    Unsupported(&'static str),
}

impl RawEvent {
    /// Whether the event may change the screen (so older shots are stale).
    pub fn is_change(&self) -> bool {
        matches!(
            self,
            RawEvent::Click { .. }
                | RawEvent::KeyDown(_)
                | RawEvent::Text(_)
                | RawEvent::Scroll { .. }
        ) && !matches!(self, RawEvent::KeyDown(k) if is_modifier(*k))
    }
}

/// A grayscale shot-space screenshot and when its capture started.
#[derive(Debug, Clone)]
pub struct Shot {
    pub gray: Arc<Gray>,
    /// Milliseconds since the recording started.
    pub started_ms: u64,
}

/// A recorded event with when it happened. Clicks and scrolls carry the map
/// between shot and input space and, if one is fresh, the "before" shot.
#[derive(Debug, Clone)]
pub struct Recorded {
    pub event: RawEvent,
    /// Milliseconds since the recording started.
    pub at_ms: u64,
    pub shot: Option<Shot>,
    pub map: Option<ShotMap>,
}

/// The latest two screenshots, for picking the one taken before an event.
#[derive(Debug, Clone)]
pub struct ShotCache<T: Clone> {
    latest: Option<(T, u64)>,
    older: Option<(T, u64)>,
}

impl<T: Clone> Default for ShotCache<T> {
    fn default() -> Self {
        ShotCache {
            latest: None,
            older: None,
        }
    }
}

impl<T: Clone> ShotCache<T> {
    /// Add a shot whose capture started at `started_ms`.
    pub fn push(&mut self, shot: T, started_ms: u64) {
        self.older = self.latest.replace((shot, started_ms));
    }

    /// When the latest capture started.
    pub fn latest_started(&self) -> Option<u64> {
        self.latest.as_ref().map(|(_, t)| *t)
    }

    /// The newest shot whose capture started at or before `at_ms`, if it
    /// also started after `last_change_ms` (the last change before the
    /// event); otherwise `None`.
    pub fn before(&self, at_ms: u64, last_change_ms: Option<u64>) -> Option<(T, u64)> {
        let newest = [&self.latest, &self.older]
            .into_iter()
            .flatten()
            .find(|(_, started)| *started <= at_ms)?;
        match last_change_ms {
            Some(c) if newest.1 <= c => None,
            _ => Some(newest.clone()),
        }
    }
}

fn is_modifier(k: Key) -> bool {
    matches!(k, Key::Ctrl | Key::Shift | Key::Alt | Key::Meta)
}

/// Modifier keys currently held, as the builder sees them.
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

/// A physical key, with left/right modifiers kept apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhysKey {
    CtrlLeft,
    CtrlRight,
    ShiftLeft,
    ShiftRight,
    /// Left Alt (Option on macOS).
    Alt,
    /// Right Alt / AltGr (right Option on macOS).
    AltGr,
    MetaLeft,
    MetaRight,
    /// Any other key glide can name (letters as their US-layout character).
    Key(Key),
    Unknown,
}

/// Platform-neutral input, as the listener receives it.
#[derive(Debug, Clone, PartialEq)]
pub enum InputEvent {
    Move {
        x: f64,
        y: f64,
    },
    /// `None`: a button glide doesn't know (ignored).
    ButtonPress(Option<MouseButton>),
    /// Positive `dy` scrolls down.
    Wheel {
        dx: i32,
        dy: i32,
    },
    /// `name` is the text the OS says the key produced, if any.
    KeyPress {
        key: PhysKey,
        name: Option<String>,
    },
    KeyRelease(PhysKey),
}

/// What one input event became.
#[derive(Debug, Clone, PartialEq)]
pub enum Translated {
    /// The pointer moved (a chance to refresh the cached shot).
    Moved,
    Event(RawEvent),
    Nothing,
}

/// Turns [`InputEvent`]s into [`RawEvent`]s. Pure; runs on the listener thread.
#[derive(Debug, Default, Clone)]
pub struct Translator {
    /// macOS: Option+key that types a character is text.
    macos: bool,
    ctrl_l: bool,
    ctrl_r: bool,
    shift_l: bool,
    shift_r: bool,
    alt: bool,
    altgr: bool,
    meta_l: bool,
    meta_r: bool,
    pos: Option<(f64, f64)>,
}

impl Translator {
    pub fn new(macos: bool) -> Translator {
        Translator {
            macos,
            ..Translator::default()
        }
    }

    fn ctrl(&self) -> bool {
        self.ctrl_l || self.ctrl_r
    }

    fn shift(&self) -> bool {
        self.shift_l || self.shift_r
    }

    fn meta(&self) -> bool {
        self.meta_l || self.meta_r
    }

    /// Alt as the builder sees it: either Alt key.
    fn any_alt(&self) -> bool {
        self.alt || self.altgr
    }

    fn any_modifier(&self) -> bool {
        self.ctrl() || self.shift() || self.any_alt() || self.meta()
    }

    /// Update a modifier; returns the builder-level KeyDown/KeyUp when the
    /// logical modifier changed.
    fn modifier(&mut self, key: PhysKey, down: bool) -> Option<Translated> {
        let before = (self.ctrl(), self.shift(), self.any_alt(), self.meta());
        match key {
            PhysKey::CtrlLeft => self.ctrl_l = down,
            PhysKey::CtrlRight => self.ctrl_r = down,
            PhysKey::ShiftLeft => self.shift_l = down,
            PhysKey::ShiftRight => self.shift_r = down,
            PhysKey::Alt => self.alt = down,
            PhysKey::AltGr => self.altgr = down,
            PhysKey::MetaLeft => self.meta_l = down,
            PhysKey::MetaRight => self.meta_r = down,
            _ => return None,
        }
        let after = (self.ctrl(), self.shift(), self.any_alt(), self.meta());
        let ev = |k: Key| {
            Translated::Event(if down {
                RawEvent::KeyDown(k)
            } else {
                RawEvent::KeyUp(k)
            })
        };
        Some(if before.0 != after.0 {
            ev(Key::Ctrl)
        } else if before.1 != after.1 {
            ev(Key::Shift)
        } else if before.2 != after.2 {
            ev(Key::Alt)
        } else if before.3 != after.3 {
            ev(Key::Meta)
        } else {
            Translated::Nothing
        })
    }

    fn pointer(&self) -> Option<(i32, i32)> {
        self.pos.map(|(x, y)| (x.round() as i32, y.round() as i32))
    }

    pub fn translate(&mut self, ev: &InputEvent) -> Translated {
        use RawEvent::Unsupported;
        let raw = match ev {
            InputEvent::Move { x, y } => {
                self.pos = Some((*x, *y));
                return Translated::Moved;
            }
            InputEvent::ButtonPress(None) => return Translated::Nothing,
            InputEvent::ButtonPress(Some(button)) => match self.pointer() {
                None => Unsupported("click before any mouse movement; move the mouse first"),
                Some(_) if self.any_modifier() => Unsupported(
                    "modifier+click isn't supported yet (if no modifier is held, one may be \
                     stuck: press and release Shift, Ctrl, Alt and Super)",
                ),
                Some((x, y)) => RawEvent::Click {
                    x,
                    y,
                    button: *button,
                },
            },
            InputEvent::Wheel { dx, dy } => match self.pointer() {
                None => Unsupported("scroll before any mouse movement; move the mouse first"),
                Some((x, y)) => RawEvent::Scroll {
                    dx: (*dx).clamp(-MAX_SCROLL, MAX_SCROLL),
                    dy: (*dy).clamp(-MAX_SCROLL, MAX_SCROLL),
                    x,
                    y,
                },
            },
            InputEvent::KeyRelease(k) => {
                return match self.modifier(*k, false) {
                    Some(t) => t,
                    None => match k {
                        PhysKey::Key(k) => Translated::Event(RawEvent::KeyUp(*k)),
                        _ => Translated::Nothing,
                    },
                }
            }
            InputEvent::KeyPress { key, name } => {
                if let Some(t) = self.modifier(*key, true) {
                    return t;
                }
                match self.key_press(*key, name.as_deref()) {
                    Some(raw) => raw,
                    None => return Translated::Nothing,
                }
            }
        };
        Translated::Event(raw)
    }

    fn key_press(&self, key: PhysKey, name: Option<&str>) -> Option<RawEvent> {
        use RawEvent::{KeyDown, Text, Unsupported};
        let typed = name.and_then(|s| {
            let mut it = s.chars();
            match (it.next(), it.next()) {
                (Some(c), None) if !c.is_control() => Some(c),
                _ => None,
            }
        });
        let mapped = match key {
            PhysKey::Key(k) => Some(k),
            _ => None,
        };
        let ctrl = self.ctrl();
        // The stop hotkey, with either Alt key.
        if mapped == Some(Key::End) && ctrl && self.any_alt() {
            return Some(KeyDown(Key::End));
        }
        if self.altgr {
            // Windows reports AltGr as left Ctrl + right Alt, so left Ctrl
            // belongs to AltGr; anything more is ambiguous.
            if self.alt || self.meta() || self.ctrl_r {
                return Some(Unsupported(
                    "AltGr held with other modifiers isn't supported",
                ));
            }
            if let Some(c) = typed {
                return Some(Text(c));
            }
            if self.macos && !self.ctrl_l {
                return mapped.map(KeyDown);
            }
            return Some(Unsupported(
                "AltGr with a key that types no character isn't supported; use left Alt for shortcuts",
            ));
        }
        if self.macos && self.alt && !ctrl && !self.meta() {
            // Option+key types characters on a Mac (Option+2 is ™).
            return match (typed, mapped) {
                (Some(c), _) => Some(Text(c)),
                (None, Some(k)) => Some(KeyDown(k)),
                (None, None) => None,
            };
        }
        if ctrl || self.alt || self.meta() {
            return Some(match mapped {
                Some(k) => KeyDown(k),
                None => Unsupported("a key combo with a key glide can't name"),
            });
        }
        match (typed, mapped) {
            (Some(c), _) => Some(Text(c)),
            (None, Some(k)) => Some(KeyDown(k)),
            (None, None) => None,
        }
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

fn click_intent(count: u8, b: MouseButton, p: Point, templated: bool) -> String {
    let kind = match count {
        1 => "click",
        2 => "double click",
        _ => "triple click",
    };
    let note = if templated {
        String::new()
    } else {
        format!(" ({NO_TEMPLATE_NOTE})")
    };
    format!("{kind} {} at ({}, {}){note}", button_name(b), p.x, p.y)
}

/// The shot-space point and, if the shot is fresh, a template for an
/// input-space point.
fn place(
    r: &Recorded,
    n: usize,
    x: i32,
    y: i32,
    what: &str,
    last_change: Option<u64>,
) -> Result<(Point, Option<crate::StepTarget>), SkillError> {
    let Some(map) = &r.map else {
        return Err(SkillError::Invalid(format!(
            "event {n} ({what} at ({x}, {y})) has no screen mapping"
        )));
    };
    let screen = Point { x, y };
    if !map.contains_screen(screen) {
        return Err(SkillError::Invalid(format!(
            "event {n}: {what} at ({x}, {y}) is outside the primary screen; \
             only the primary monitor can be recorded"
        )));
    }
    let p = map.to_shot(screen);
    let fresh = r
        .shot
        .as_ref()
        .filter(|s| s.started_ms <= r.at_ms && last_change.is_none_or(|c| s.started_ms > c));
    let target =
        match fresh {
            Some(s) => Some(make_target(&s.gray, p).map_err(|e| {
                SkillError::Invalid(format!("event {n} ({what} at ({x}, {y})): {e}"))
            })?),
            None => None,
        };
    Ok((p, target))
}

/// Build a skill from a recording. Events after the stop hotkey are ignored.
/// Errors name the 1-based event they come from.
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
    let mut last_change: Option<u64> = None;
    for (i, r) in events.iter().enumerate() {
        let n = i + 1;
        if mods.is_stop(&r.event) {
            break;
        }
        let change_before = last_change;
        if r.event.is_change() {
            last_change = Some(r.at_ms);
        }
        if mods.update(&r.event) {
            continue;
        }
        match r.event {
            RawEvent::Unsupported(why) => {
                return Err(SkillError::Invalid(format!("event {n}: {why}")));
            }
            RawEvent::KeyUp(_) => {}
            RawEvent::Text(c) => {
                if !c.is_control() {
                    b.push_text(c);
                }
            }
            RawEvent::KeyDown(k) => {
                b.break_runs();
                let combo = mods.combo(k);
                let names: Vec<String> = combo.iter().map(|k| k.name()).collect();
                b.steps.push(Step {
                    intent: format!("press {}", names.join("+")),
                    action: Action::Key { combo },
                    target: None,
                });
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
                        let templated = b.steps[step].target.is_some();
                        if let Action::Click {
                            count,
                            target: Target::Point(p),
                            ..
                        } = &mut b.steps[step].action
                        {
                            if *count < 3 {
                                *count += 1;
                                b.steps[step].intent = click_intent(*count, button, *p, templated);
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
                let (p, target) = place(r, n, x, y, "click", change_before)?;
                b.last_click = Some(LastClick {
                    step: b.steps.len(),
                    at_ms: r.at_ms,
                    x,
                    y,
                    button,
                });
                b.steps.push(Step {
                    intent: click_intent(1, button, p, target.is_some()),
                    action: Action::Click {
                        target: Target::Point(p),
                        button,
                        count: 1,
                    },
                    target,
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
                let (p, target) = place(r, n, x, y, "scroll", change_before)?;
                let note = if target.is_some() {
                    String::new()
                } else {
                    format!(" ({NO_TEMPLATE_NOTE})")
                };
                b.last_scroll = Some(LastScroll {
                    step: b.steps.len(),
                    x,
                    y,
                });
                b.steps.push(Step {
                    intent: format!("scroll at ({}, {}){note}", p.x, p.y),
                    action: Action::Scroll {
                        target: Some(Target::Point(p)),
                        dx: dx.clamp(-MAX_SCROLL, MAX_SCROLL),
                        dy: dy.clamp(-MAX_SCROLL, MAX_SCROLL),
                    },
                    target,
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

#[cfg(feature = "record")]
pub mod listen {
    //! The live recorder: `rdev` global hooks on their own thread, events over
    //! a channel. Never run in tests.
    use super::{
        InputEvent, Modifiers, PhysKey, RawEvent, Recorded, Shot, ShotCache, Translated, Translator,
    };
    use crate::Gray;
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
    const SHOT_MAX_AGE_MS: u64 = 400;
    /// How long after a change (click, key, scroll) the screen is given to
    /// update before the next "before" shot is taken.
    const SETTLE_MS: u64 = 300;

    enum Msg {
        /// A translated input and when the listener saw it (ms since start).
        Input(Translated, u64),
        Failed(String),
    }

    fn phys_key(k: rdev::Key) -> PhysKey {
        use rdev::Key as R;
        let key = match k {
            R::ControlLeft => return PhysKey::CtrlLeft,
            R::ControlRight => return PhysKey::CtrlRight,
            R::ShiftLeft => return PhysKey::ShiftLeft,
            R::ShiftRight => return PhysKey::ShiftRight,
            R::Alt => return PhysKey::Alt,
            R::AltGr => return PhysKey::AltGr,
            R::MetaLeft => return PhysKey::MetaLeft,
            R::MetaRight => return PhysKey::MetaRight,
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
            other => match us_char(other) {
                Some(c) => Key::Char(c),
                None => return PhysKey::Unknown,
            },
        };
        PhysKey::Key(key)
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

    fn input_event(ev: &rdev::Event) -> InputEvent {
        use rdev::EventType as E;
        match ev.event_type {
            E::MouseMove { x, y } => InputEvent::Move { x, y },
            E::ButtonPress(b) => InputEvent::ButtonPress(match b {
                rdev::Button::Left => Some(MouseButton::Left),
                rdev::Button::Right => Some(MouseButton::Right),
                rdev::Button::Middle => Some(MouseButton::Middle),
                rdev::Button::Unknown(_) => None,
            }),
            // Mouse releases carry nothing glide records.
            E::ButtonRelease(_) => InputEvent::ButtonPress(None),
            // rdev: positive is up/right; glide: positive dy is down.
            E::Wheel { delta_x, delta_y } => InputEvent::Wheel {
                dx: delta_x.clamp(-50, 50) as i32,
                dy: (-delta_y).clamp(-50, 50) as i32,
            },
            E::KeyPress(k) => InputEvent::KeyPress {
                key: phys_key(k),
                name: ev.name.clone(),
            },
            E::KeyRelease(k) => InputEvent::KeyRelease(phys_key(k)),
        }
    }

    /// Why recording failed.
    #[derive(Debug, thiserror::Error)]
    pub enum RecordError {
        #[error("could not listen to input: {0}")]
        Listen(String),
        #[error("screen capture failed: {0}")]
        Capture(String),
        #[error("event {index}: {why}; nothing was saved")]
        Unsupported { index: usize, why: &'static str },
    }

    fn capture(capturer: &dyn Capturer) -> Result<(Arc<Gray>, ShotMap), RecordError> {
        let screen = capturer
            .capture_primary()
            .map_err(|e| RecordError::Capture(e.to_string()))?;
        let shot = screen.frame.downscale_to_max(SHOT_MAX_SIDE);
        let map = ShotMap::new(&screen, shot.width, shot.height);
        Ok((Arc::new(Gray::from_rgba(&shot)), map))
    }

    /// Record until the stop hotkey (Ctrl+Alt+End). Each click and scroll
    /// carries the newest cached shot whose capture started before it and
    /// after the previous change; the cache is refreshed when input is quiet
    /// or the mouse moves, if the shot is older than 400 ms or predates the
    /// last change, once that change has had 300 ms to show on screen.
    ///
    /// Refused input (see [`RawEvent::Unsupported`]) stops the recording with
    /// an error at once. The listener thread cannot be stopped (rdev has no
    /// API for it); it ends with the process. `on_event` is called for each
    /// non-modifier event (for progress output).
    pub fn record(
        capturer: &dyn Capturer,
        mut on_event: impl FnMut(&RawEvent),
    ) -> Result<Vec<Recorded>, RecordError> {
        let start = Instant::now();
        let ms = move || start.elapsed().as_millis() as u64;
        let (tx, rx) = mpsc::channel::<Msg>();
        let err_tx = tx.clone();
        std::thread::Builder::new()
            .name("glide-record".into())
            .spawn(move || {
                let mut t = Translator::new(cfg!(target_os = "macos"));
                let r = rdev::listen(move |ev| {
                    // Stamp here: the main thread may be busy capturing.
                    let at = ms();
                    let tr = t.translate(&input_event(&ev));
                    if tr != Translated::Nothing {
                        let _ = tx.send(Msg::Input(tr, at));
                    }
                });
                if let Err(e) = r {
                    let _ = err_tx.send(Msg::Failed(format!("{e:?}")));
                }
            })
            .map_err(|e| RecordError::Listen(e.to_string()))?;

        let mut cache: ShotCache<Arc<Gray>> = ShotCache::default();
        let started = ms();
        let (gray, mut map) = capture(capturer)?;
        cache.push(gray, started);
        let mut last_change: Option<u64> = None;
        let mut mods = Modifiers::default();
        let mut events = Vec::new();
        loop {
            let msg = match rx.recv_timeout(Duration::from_millis(150)) {
                Ok(m) => m,
                Err(mpsc::RecvTimeoutError::Timeout) => Msg::Input(Translated::Moved, ms()),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(RecordError::Listen("the input listener stopped".into()))
                }
            };
            let (ev, at) = match msg {
                Msg::Failed(e) => return Err(RecordError::Listen(e)),
                Msg::Input(Translated::Nothing, _) => continue,
                Msg::Input(Translated::Moved, _) => {
                    let now = ms();
                    let taken = cache.latest_started().unwrap_or(0);
                    let stale = now.saturating_sub(taken) > SHOT_MAX_AGE_MS
                        || last_change.is_some_and(|c| taken <= c);
                    let settled = last_change.is_none_or(|c| now.saturating_sub(c) >= SETTLE_MS);
                    if stale && settled {
                        let (gray, m) = capture(capturer)?;
                        map = m;
                        cache.push(gray, now);
                    }
                    continue;
                }
                Msg::Input(Translated::Event(ev), at) => (ev, at),
            };
            if let RawEvent::Unsupported(why) = ev {
                return Err(RecordError::Unsupported {
                    index: events.len() + 1,
                    why,
                });
            }
            if mods.is_stop(&ev) {
                return Ok(events);
            }
            let is_mod = mods.update(&ev);
            let pointed = matches!(ev, RawEvent::Click { .. } | RawEvent::Scroll { .. });
            let shot = if pointed {
                cache
                    .before(at, last_change)
                    .map(|(gray, started_ms)| Shot { gray, started_ms })
            } else {
                None
            };
            if !is_mod && !matches!(ev, RawEvent::KeyUp(_)) {
                on_event(&ev);
            }
            if ev.is_change() {
                last_change = Some(at);
            }
            events.push(Recorded {
                event: ev,
                at_ms: at,
                shot,
                map: pointed.then_some(map),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_capture::Frame;

    fn gray() -> Arc<Gray> {
        let (w, h) = (200u32, 120u32);
        let mut rgba = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = ((x * 7 + y * 13) % 251) as u8;
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
        }
        Arc::new(Gray::from_rgba(&Frame {
            width: w,
            height: h,
            rgba,
        }))
    }

    /// Shot is 200x120; the screen is twice as big at origin (0, 0).
    fn map() -> ShotMap {
        ShotMap::for_input_space(200, 120, 400, 240)
    }

    /// A pointed event gets a shot started 1 ms before it.
    fn ev(event: RawEvent, at_ms: u64) -> Recorded {
        let pointed = matches!(event, RawEvent::Click { .. } | RawEvent::Scroll { .. });
        Recorded {
            event,
            at_ms,
            shot: pointed.then(|| Shot {
                gray: gray(),
                started_ms: at_ms.saturating_sub(1),
            }),
            map: pointed.then(map),
        }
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
        assert_eq!(s.steps[0].target.as_ref().unwrap().fallback_point, [50, 30]);
        // Intents use shot-space coordinates.
        assert_eq!(s.steps[0].intent, "double click left at (50, 30)");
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
        // End with only one of the modifiers is an ordinary combo.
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
        assert!(s.steps[0].target.is_some());
    }

    #[test]
    fn every_new_scroll_step_gets_its_own_target() {
        let s = build(&[
            ev(
                RawEvent::Scroll {
                    dx: 0,
                    dy: 2,
                    x: 40,
                    y: 40,
                },
                0,
            ),
            ev(
                RawEvent::Scroll {
                    dx: 0,
                    dy: 2,
                    x: 300,
                    y: 200,
                },
                500,
            ),
        ]);
        assert_eq!(s.steps.len(), 2);
        let a = s.steps[0].target.as_ref().unwrap();
        let b = s.steps[1].target.as_ref().unwrap();
        assert_eq!(a.fallback_point, [20, 20]);
        assert_eq!(b.fallback_point, [150, 100]);
    }

    #[test]
    fn stale_shot_gives_a_step_without_template() {
        // The shot for the second click started before the first click.
        let first = click(100, 60, 1000);
        let mut second = click(300, 200, 1200);
        second.shot.as_mut().unwrap().started_ms = 900;
        let s = build(&[first.clone(), second]);
        assert!(s.steps[0].target.is_some());
        assert!(s.steps[1].target.is_none());
        assert_eq!(
            s.steps[1].action,
            Action::Click {
                target: Target::Point(Point { x: 150, y: 100 }),
                button: MouseButton::Left,
                count: 1
            }
        );
        assert!(
            s.steps[1].intent.contains(NO_TEMPLATE_NOTE),
            "{}",
            s.steps[1].intent
        );
        // A shot started after the event is not used either.
        let mut late = click(100, 60, 1000);
        late.shot.as_mut().unwrap().started_ms = 1001;
        assert!(build(&[late]).steps[0].target.is_none());
        // Typing counts as a change too.
        let mut evs = text("a", 1000);
        let mut c = click(100, 60, 1200);
        c.shot.as_mut().unwrap().started_ms = 1000;
        evs.push(c);
        assert!(build(&evs).steps[1].target.is_none());
        // No shot at all: no template.
        let mut c = click(100, 60, 0);
        c.shot = None;
        assert!(build(&[c]).steps[0].target.is_none());
    }

    #[test]
    fn shot_cache_picks_a_shot_between_last_change_and_event() {
        let mut c: ShotCache<&str> = ShotCache::default();
        assert_eq!(c.before(10, None), None);
        c.push("a", 100);
        c.push("b", 300);
        assert_eq!(c.latest_started(), Some(300));
        assert_eq!(c.before(400, None), Some(("b", 300)));
        assert_eq!(c.before(300, None), Some(("b", 300)));
        // b started after the event: fall back to a.
        assert_eq!(c.before(250, None), Some(("a", 100)));
        assert_eq!(c.before(250, Some(50)), Some(("a", 100)));
        // The newest usable shot predates the last change: none.
        assert_eq!(c.before(250, Some(100)), None);
        assert_eq!(c.before(400, Some(350)), None);
        assert_eq!(c.before(50, None), None);
    }

    #[test]
    fn errors_name_the_event_and_nothing_is_built() {
        let mut c = click(10, 10, 0);
        c.map = None;
        let e = skill_from_events("demo", "", &[c]).unwrap_err();
        assert!(e.to_string().contains("event 1"), "{e}");
        let mut evs = text("ab", 0);
        evs.push(click(500, 10, 5));
        let e = skill_from_events("demo", "", &evs).unwrap_err();
        assert!(e.to_string().contains("event 3"), "{e}");
        assert!(e.to_string().contains("primary"), "{e}");
        let evs = vec![
            ev(RawEvent::Text('a'), 0),
            ev(
                RawEvent::Unsupported("modifier+click isn't supported yet"),
                1,
            ),
        ];
        let e = skill_from_events("demo", "", &evs).unwrap_err();
        assert!(e.to_string().contains("event 2: modifier+click"), "{e}");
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

    // ---- Translator ----

    fn press(key: PhysKey, name: Option<&str>) -> InputEvent {
        InputEvent::KeyPress {
            key,
            name: name.map(String::from),
        }
    }

    fn q() -> PhysKey {
        PhysKey::Key(Key::Char('q'))
    }

    /// Feed events; return the RawEvents produced.
    fn run(t: &mut Translator, evs: &[InputEvent]) -> Vec<RawEvent> {
        evs.iter()
            .filter_map(|e| match t.translate(e) {
                Translated::Event(r) => Some(r),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn altgr_character_is_text() {
        let mut t = Translator::new(false);
        let out = run(
            &mut t,
            &[press(PhysKey::AltGr, None), press(q(), Some("@"))],
        );
        assert_eq!(out.last(), Some(&RawEvent::Text('@')));
        // Through the builder it is text, not a combo.
        let recs: Vec<_> = out.into_iter().map(|e| ev(e, 0)).collect();
        assert_eq!(
            build(&recs).steps[0].action,
            Action::Type { text: "@".into() }
        );
    }

    #[test]
    fn windows_altgr_as_left_ctrl_plus_right_alt_is_text() {
        let mut t = Translator::new(false);
        let out = run(
            &mut t,
            &[
                press(PhysKey::CtrlLeft, None),
                press(PhysKey::AltGr, None),
                press(q(), Some("@")),
            ],
        );
        assert_eq!(out.last(), Some(&RawEvent::Text('@')));
        let recs: Vec<_> = out.into_iter().map(|e| ev(e, 0)).collect();
        assert_eq!(
            build(&recs).steps[0].action,
            Action::Type { text: "@".into() }
        );
    }

    #[test]
    fn real_ctrl_q_is_a_combo() {
        let mut t = Translator::new(false);
        let out = run(
            &mut t,
            &[press(PhysKey::CtrlLeft, None), press(q(), Some("\u{11}"))],
        );
        assert_eq!(
            out,
            vec![
                RawEvent::KeyDown(Key::Ctrl),
                RawEvent::KeyDown(Key::Char('q'))
            ]
        );
        let recs: Vec<_> = out.into_iter().map(|e| ev(e, 0)).collect();
        assert_eq!(
            build(&recs).steps[0].action,
            Action::Key {
                combo: vec![Key::Ctrl, Key::Char('q')]
            }
        );
        // Even when the OS reports a printable name for it.
        let mut t = Translator::new(false);
        let out = run(
            &mut t,
            &[press(PhysKey::CtrlRight, None), press(q(), Some("q"))],
        );
        assert_eq!(out.last(), Some(&RawEvent::KeyDown(Key::Char('q'))));
    }

    #[test]
    fn ambiguous_altgr_is_refused() {
        let mut t = Translator::new(false);
        let out = run(
            &mut t,
            &[
                press(PhysKey::CtrlRight, None),
                press(PhysKey::AltGr, None),
                press(q(), Some("@")),
            ],
        );
        assert!(
            matches!(out.last(), Some(RawEvent::Unsupported(_))),
            "{out:?}"
        );
        let mut t = Translator::new(false);
        let out = run(
            &mut t,
            &[
                press(PhysKey::AltGr, None),
                press(PhysKey::Key(Key::Left), None),
            ],
        );
        assert!(
            matches!(out.last(), Some(RawEvent::Unsupported(m)) if m.contains("left Alt for shortcuts")),
            "{out:?}"
        );
    }

    #[test]
    fn macos_option_character_is_text_but_option_arrow_is_a_combo() {
        let mut t = Translator::new(true);
        let out = run(
            &mut t,
            &[
                press(PhysKey::Alt, None),
                press(PhysKey::Key(Key::Char('2')), Some("™")),
                press(PhysKey::Key(Key::Left), None),
            ],
        );
        assert_eq!(
            out,
            vec![
                RawEvent::KeyDown(Key::Alt),
                RawEvent::Text('™'),
                RawEvent::KeyDown(Key::Left)
            ]
        );
        // Off macOS, Alt+2 is a combo.
        let mut t = Translator::new(false);
        let out = run(
            &mut t,
            &[
                press(PhysKey::Alt, None),
                press(PhysKey::Key(Key::Char('2')), Some("2")),
            ],
        );
        assert_eq!(out.last(), Some(&RawEvent::KeyDown(Key::Char('2'))));
    }

    #[test]
    fn left_and_right_ctrl_are_tracked_separately() {
        let mut t = Translator::new(false);
        let out = run(
            &mut t,
            &[
                press(PhysKey::CtrlLeft, None),
                press(PhysKey::CtrlRight, None),
                InputEvent::KeyRelease(PhysKey::CtrlLeft),
                press(q(), Some("q")),
                InputEvent::KeyRelease(PhysKey::CtrlRight),
                press(q(), Some("q")),
            ],
        );
        assert_eq!(
            out,
            vec![
                RawEvent::KeyDown(Key::Ctrl),
                RawEvent::KeyDown(Key::Char('q')),
                RawEvent::KeyUp(Key::Ctrl),
                RawEvent::Text('q'),
            ]
        );
    }

    #[test]
    fn stop_hotkey_works_with_either_alt() {
        for alt in [PhysKey::Alt, PhysKey::AltGr] {
            let mut t = Translator::new(false);
            let out = run(
                &mut t,
                &[
                    press(PhysKey::CtrlLeft, None),
                    press(alt, None),
                    press(PhysKey::Key(Key::End), None),
                ],
            );
            let mut mods = Modifiers::default();
            let mut stopped = false;
            for e in &out {
                stopped |= mods.is_stop(e);
                mods.update(e);
            }
            assert!(stopped, "{alt:?}: {out:?}");
        }
    }

    #[test]
    fn clicks_need_a_known_pointer_and_no_modifiers() {
        let mut t = Translator::new(false);
        let left = InputEvent::ButtonPress(Some(MouseButton::Left));
        assert!(matches!(
            t.translate(&left),
            Translated::Event(RawEvent::Unsupported(m)) if m.contains("move the mouse")
        ));
        assert_eq!(
            t.translate(&InputEvent::Move { x: 10.4, y: 20.6 }),
            Translated::Moved
        );
        assert_eq!(
            t.translate(&left),
            Translated::Event(RawEvent::Click {
                x: 10,
                y: 21,
                button: MouseButton::Left
            })
        );
        t.translate(&press(PhysKey::ShiftLeft, None));
        assert!(matches!(
            t.translate(&left),
            Translated::Event(RawEvent::Unsupported(m))
                if m.contains("modifier+click") && m.contains("stuck")
        ));
        assert_eq!(
            t.translate(&InputEvent::Wheel { dx: 0, dy: 3 }),
            Translated::Event(RawEvent::Scroll {
                dx: 0,
                dy: 3,
                x: 10,
                y: 21
            })
        );
    }
}
