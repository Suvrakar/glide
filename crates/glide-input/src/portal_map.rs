//! Pure mapping from `Action` to xdg-desktop-portal RemoteDesktop commands.
//! No OS dependencies; compiled on every platform.
use crate::InputError;
use glide_core::{Action, Key};

use glide_core::{MouseButton, Target};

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
        Key::F(n) => {
            return Err(InputError::Unsupported(format!(
                "function key F{n} (only F1-F12 supported)"
            )))
        }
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
        Target::Point(p) => Ok(PortalCmd::Motion {
            x: p.x as f64,
            y: p.y as f64,
        }),
        Target::Element(e) => Err(InputError::Unsupported(format!(
            "element targets need glide-a11y (Phase 4): {} {:?}",
            e.role, e.name
        ))),
    }
}

pub fn to_portal_cmds(action: &Action) -> Result<Vec<PortalCmd>, InputError> {
    let mut v = Vec::new();
    match action {
        Action::Click {
            target,
            button,
            count,
        } => {
            v.push(motion(target)?);
            let code = button_code(*button);
            for i in 0..(*count).max(1) {
                if i > 0 {
                    v.push(PortalCmd::Sleep { ms: 40 });
                }
                v.push(PortalCmd::Button {
                    code,
                    pressed: true,
                });
                v.push(PortalCmd::Button {
                    code,
                    pressed: false,
                });
            }
        }
        Action::Type { text } => {
            let mut prev = None;
            for c in text.chars() {
                // "\r\n" is one line break: press Return once.
                let crlf = c == '\n' && prev == Some('\r');
                prev = Some(c);
                if crlf {
                    continue;
                }
                let sym = keysym_for_char(c);
                v.push(PortalCmd::Keysym { sym, pressed: true });
                v.push(PortalCmd::Keysym {
                    sym,
                    pressed: false,
                });
            }
        }
        Action::Key { combo } => {
            let syms = combo
                .iter()
                .map(|k| keysym_for_key(*k))
                .collect::<Result<Vec<_>, _>>()?;
            v.extend(
                syms.iter()
                    .map(|&sym| PortalCmd::Keysym { sym, pressed: true }),
            );
            v.extend(syms.iter().rev().map(|&sym| PortalCmd::Keysym {
                sym,
                pressed: false,
            }));
        }
        Action::Scroll { target, dx, dy } => {
            if let Some(t) = target {
                v.push(motion(t)?);
            }
            if *dy != 0 {
                v.push(PortalCmd::Axis {
                    vertical: true,
                    steps: *dy,
                });
            }
            if *dx != 0 {
                v.push(PortalCmd::Axis {
                    vertical: false,
                    steps: *dx,
                });
            }
        }
        Action::Drag { from, to } => {
            let (a, b) = (motion(from)?, motion(to)?);
            v.push(a);
            v.push(PortalCmd::Button {
                code: 0x110,
                pressed: true,
            });
            v.push(PortalCmd::Sleep { ms: 50 });
            v.push(b);
            v.push(PortalCmd::Button {
                code: 0x110,
                pressed: false,
            });
        }
        Action::Wait { .. } | Action::Done { .. } => {}
    }
    Ok(v)
}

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

    fn keysyms(text: &str) -> Vec<i32> {
        to_portal_cmds(&Action::Type { text: text.into() })
            .unwrap()
            .into_iter()
            .filter_map(|c| match c {
                PortalCmd::Keysym { sym, pressed: true } => Some(sym),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn type_newline_presses_return() {
        assert_eq!(keysyms("a\nb"), vec![0x61, 0xff0d, 0x62]);
    }

    #[test]
    fn type_crlf_presses_one_return() {
        assert_eq!(keysyms("a\r\nb"), vec![0x61, 0xff0d, 0x62]);
        assert_eq!(keysyms("\r\r\n"), vec![0xff0d, 0xff0d]);
        assert_eq!(keysyms("\n\n"), vec![0xff0d, 0xff0d]);
    }

    #[test]
    fn double_right_click() {
        let a = Action::Click {
            target: Target::Point(Point { x: 10, y: 20 }),
            button: MouseButton::Right,
            count: 2,
        };
        assert_eq!(
            to_portal_cmds(&a).unwrap(),
            vec![
                PortalCmd::Motion { x: 10.0, y: 20.0 },
                PortalCmd::Button {
                    code: 0x111,
                    pressed: true
                },
                PortalCmd::Button {
                    code: 0x111,
                    pressed: false
                },
                PortalCmd::Sleep { ms: 40 },
                PortalCmd::Button {
                    code: 0x111,
                    pressed: true
                },
                PortalCmd::Button {
                    code: 0x111,
                    pressed: false
                },
            ]
        );
    }

    #[test]
    fn combo_presses_then_releases_in_reverse() {
        let a = Action::Key {
            combo: vec![Key::Ctrl, Key::Char('s')],
        };
        assert_eq!(
            to_portal_cmds(&a).unwrap(),
            vec![
                PortalCmd::Keysym {
                    sym: 0xffe3,
                    pressed: true
                },
                PortalCmd::Keysym {
                    sym: 0x73,
                    pressed: true
                },
                PortalCmd::Keysym {
                    sym: 0x73,
                    pressed: false
                },
                PortalCmd::Keysym {
                    sym: 0xffe3,
                    pressed: false
                },
            ]
        );
    }

    #[test]
    fn type_and_scroll_and_drag() {
        let t = to_portal_cmds(&Action::Type { text: "hi".into() }).unwrap();
        assert_eq!(t.len(), 4);
        let s = to_portal_cmds(&Action::Scroll {
            target: None,
            dx: 2,
            dy: -3,
        })
        .unwrap();
        assert_eq!(
            s,
            vec![
                PortalCmd::Axis {
                    vertical: true,
                    steps: -3
                },
                PortalCmd::Axis {
                    vertical: false,
                    steps: 2
                }
            ]
        );
        let d = to_portal_cmds(&Action::Drag {
            from: Target::Point(Point { x: 1, y: 2 }),
            to: Target::Point(Point { x: 3, y: 4 }),
        })
        .unwrap();
        assert_eq!(d[0], PortalCmd::Motion { x: 1.0, y: 2.0 });
        assert_eq!(
            d.last(),
            Some(&PortalCmd::Button {
                code: 0x110,
                pressed: false
            })
        );
    }

    #[test]
    fn wait_done_empty_and_elements_unsupported() {
        assert!(to_portal_cmds(&Action::Wait { ms: 5 }).unwrap().is_empty());
        let el = Target::Element(ElementRef {
            role: "button".into(),
            name: "OK".into(),
            path: vec![],
        });
        let a = Action::Click {
            target: el,
            button: MouseButton::Left,
            count: 1,
        };
        assert!(matches!(
            to_portal_cmds(&a),
            Err(InputError::Unsupported(_))
        ));
    }
}
