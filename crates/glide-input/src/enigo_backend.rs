use crate::{InputDriver, InputError};
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Keyboard, Mouse, Settings};
use glide_core::{Action, Key, MouseButton, Point, Target};
use std::{thread, time::Duration};

/// Real mouse/keyboard via the `enigo` crate.
pub struct EnigoDriver {
    enigo: Enigo,
}

pub(crate) fn map_key(k: Key) -> Result<enigo::Key, InputError> {
    use enigo::Key as E;
    Ok(match k {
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
        Key::F(12) => E::F12,
        Key::F(n) => {
            return Err(InputError::Unsupported(format!(
                "function key F{n} (only F1-F12 supported)"
            )))
        }
        Key::Char(c) => E::Unicode(c),
    })
}

/// Keep the first error: `a` wins over `b`.
fn first_err(a: Result<(), InputError>, b: Result<(), InputError>) -> Result<(), InputError> {
    a.and(b)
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
        Ok(EnigoDriver {
            enigo: Enigo::new(&Settings::default()).map_err(be)?,
        })
    }

    fn move_to(&mut self, p: Point) -> Result<(), InputError> {
        self.enigo.move_mouse(p.x, p.y, Coordinate::Abs).map_err(be)
    }
}

impl InputDriver for EnigoDriver {
    fn perform(&mut self, action: &Action) -> Result<(), InputError> {
        match action {
            Action::Click {
                target,
                button,
                count,
            } => {
                self.move_to(point_of(target)?)?;
                for _ in 0..(*count).max(1) {
                    self.enigo
                        .button(map_button(*button), Direction::Click)
                        .map_err(be)?;
                }
            }
            Action::Type { text } => self.enigo.text(text).map_err(be)?,
            Action::Key { combo } => {
                // Map the whole combo first so an invalid key presses nothing.
                let keys = combo
                    .iter()
                    .map(|k| map_key(*k))
                    .collect::<Result<Vec<_>, _>>()?;
                let (last, mods) = keys.split_last().ok_or_else(|| be("empty key combo"))?;
                // Press modifiers one by one, tracking how many are down.
                let mut pressed = 0;
                let mut res = Ok(());
                for m in mods {
                    match self.enigo.key(*m, Direction::Press).map_err(be) {
                        Ok(()) => pressed += 1,
                        Err(e) => {
                            res = Err(e);
                            break;
                        }
                    }
                }
                if res.is_ok() {
                    res = self.enigo.key(*last, Direction::Click).map_err(be);
                }
                // Always try to release every pressed modifier, newest first.
                for m in mods[..pressed].iter().rev() {
                    let r = self.enigo.key(*m, Direction::Release).map_err(be);
                    res = first_err(res, r);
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
                let to = point_of(to)?; // resolve before pressing anything
                self.move_to(point_of(from)?)?;
                self.enigo
                    .button(Button::Left, Direction::Press)
                    .map_err(be)?;
                // The button is down: always release it, then report the first error.
                thread::sleep(Duration::from_millis(50));
                let moved = self.move_to(to);
                let released = self
                    .enigo
                    .button(Button::Left, Direction::Release)
                    .map_err(be);
                first_err(moved, released)?;
            }
            Action::Wait { ms } => thread::sleep(Duration::from_millis(*ms)),
            Action::Done { .. } => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_core::ElementRef;

    #[test]
    fn maps_keys() {
        assert_eq!(map_key(Key::Ctrl).unwrap(), enigo::Key::Control);
        assert_eq!(map_key(Key::Enter).unwrap(), enigo::Key::Return);
        assert_eq!(map_key(Key::Char('s')).unwrap(), enigo::Key::Unicode('s'));
        assert_eq!(map_key(Key::F(4)).unwrap(), enigo::Key::F4);
    }

    #[test]
    fn rejects_out_of_range_function_keys() {
        assert!(matches!(
            map_key(Key::F(0)),
            Err(InputError::Unsupported(_))
        ));
        assert!(matches!(
            map_key(Key::F(13)),
            Err(InputError::Unsupported(_))
        ));
        assert_eq!(map_key(Key::F(1)).unwrap(), enigo::Key::F1);
        assert_eq!(map_key(Key::F(12)).unwrap(), enigo::Key::F12);
    }

    #[test]
    fn first_err_keeps_the_first_error() {
        let e = |m: &str| Err(InputError::Backend(m.into()));
        assert!(first_err(Ok(()), Ok(())).is_ok());
        assert!(matches!(first_err(e("a"), Ok(())), Err(InputError::Backend(m)) if m == "a"));
        assert!(matches!(first_err(Ok(()), e("b")), Err(InputError::Backend(m)) if m == "b"));
        assert!(matches!(first_err(e("a"), e("b")), Err(InputError::Backend(m)) if m == "a"));
    }

    #[test]
    fn maps_buttons() {
        assert_eq!(map_button(MouseButton::Right), Button::Right);
    }

    #[test]
    fn point_targets_resolve_and_elements_are_unsupported_in_phase0() {
        assert_eq!(
            point_of(&Target::Point(Point { x: 1, y: 2 })).unwrap(),
            Point { x: 1, y: 2 }
        );
        let el = Target::Element(ElementRef {
            role: "button".into(),
            name: "OK".into(),
            path: vec![],
        });
        assert!(matches!(point_of(&el), Err(InputError::Unsupported(_))));
    }

    #[test]
    #[ignore = "moves the real mouse"]
    fn moves_real_mouse() {
        let mut d = EnigoDriver::new().unwrap();
        d.perform(&Action::Scroll {
            target: Some(Target::Point(Point { x: 100, y: 100 })),
            dx: 0,
            dy: 0,
        })
        .unwrap();
    }
}
