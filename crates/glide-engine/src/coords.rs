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
        let input_scale = if cfg!(target_os = "macos") {
            screen.scale_factor.max(0.1)
        } else {
            1.0
        };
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

    /// Map for a driver with its own coordinate space (see
    /// `InputDriver::input_space`), such as the Wayland portal, whose pointer
    /// moves in the stream's logical `space_w` x `space_h` units with the
    /// origin at the stream's top-left. Screenshot pixels are scaled straight
    /// into that space: no monitor origin and no extra display scale
    /// (`input_scale` 1.0), because the driver already works in logical units.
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

    /// Inverse of [`ShotMap::to_screen`]: an input-space point to shot pixels
    /// (within ±1 px of the original), clamped into the shot.
    pub fn to_shot(&self, p: Point) -> Point {
        let scale = self.input_scale as f64;
        let phys_x = (p.x - self.origin_x) as f64 * scale;
        let phys_y = (p.y - self.origin_y) as f64 * scale;
        let sx = (phys_x * self.shot_w as f64 / self.phys_w.max(1) as f64).round() as i64;
        let sy = (phys_y * self.shot_h as f64 / self.phys_h.max(1) as f64).round() as i64;
        Point {
            x: sx.clamp(0, self.shot_w as i64 - 1) as i32,
            y: sy.clamp(0, self.shot_h as i64 - 1) as i32,
        }
    }

    /// Whether an input-space point lies on the screen this map covers.
    pub fn contains_screen(&self, p: Point) -> bool {
        let scale = self.input_scale as f64;
        let phys_x = (p.x as f64 - self.origin_x as f64) * scale;
        let phys_y = (p.y as f64 - self.origin_y as f64) * scale;
        phys_x >= 0.0 && phys_y >= 0.0 && phys_x < self.phys_w as f64 && phys_y < self.phys_h as f64
    }
}

impl ShotMap {
    /// Inverse of [`ShotMap::to_screen`]: a screen/input point to screenshot
    /// pixels, or `None` if it falls outside the screenshot.
    pub fn from_screen(&self, p: Point) -> Option<Point> {
        let scale = self.input_scale as f64;
        let phys_x = (p.x as f64 - self.origin_x as f64) * scale;
        let phys_y = (p.y as f64 - self.origin_y as f64) * scale;
        let sx = phys_x * self.shot_w as f64 / self.phys_w.max(1) as f64;
        let sy = phys_y * self.shot_h as f64 / self.phys_h.max(1) as f64;
        if sx < 0.0 || sy < 0.0 || sx >= self.shot_w as f64 || sy >= self.shot_h as f64 {
            return None;
        }
        Some(Point {
            x: (sx.round() as i32).min(self.shot_w as i32 - 1),
            y: (sy.round() as i32).min(self.shot_h as i32 - 1),
        })
    }
}

pub fn map_action(action: &Action, map: &ShotMap) -> Action {
    let t = |target: &Target| match target {
        Target::Point(p) => Target::Point(map.to_screen(*p)),
        other => other.clone(),
    };
    match action {
        Action::Click {
            target,
            button,
            count,
        } => Action::Click {
            target: t(target),
            button: *button,
            count: *count,
        },
        Action::Scroll { target, dx, dy } => Action::Scroll {
            target: target.as_ref().map(t),
            dx: *dx,
            dy: *dy,
        },
        Action::Drag { from, to } => Action::Drag {
            from: t(from),
            to: t(to),
        },
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_core::{ElementRef, MouseButton};

    fn map(shot: (u32, u32), phys: (u32, u32), origin: (i32, i32), scale: f32) -> ShotMap {
        ShotMap {
            shot_w: shot.0,
            shot_h: shot.1,
            phys_w: phys.0,
            phys_h: phys.1,
            origin_x: origin.0,
            origin_y: origin.1,
            input_scale: scale,
        }
    }

    #[test]
    fn identity_when_not_downscaled() {
        let m = map((1280, 720), (1280, 720), (0, 0), 1.0);
        assert_eq!(
            m.to_screen(Point { x: 100, y: 50 }),
            Point { x: 100, y: 50 }
        );
    }

    #[test]
    fn scales_up_from_downscaled_shot() {
        let m = map((1280, 720), (2560, 1440), (0, 0), 1.0);
        assert_eq!(
            m.to_screen(Point { x: 640, y: 360 }),
            Point { x: 1280, y: 720 }
        );
    }

    #[test]
    fn applies_origin_and_input_scale() {
        // Retina-like: physical 2560 wide, input in points (scale 2), monitor at x=-1440.
        let m = map((1280, 800), (2560, 1600), (-1440, 0), 2.0);
        assert_eq!(
            m.to_screen(Point { x: 1280 / 2, y: 0 }),
            Point {
                x: -1440 + 640,
                y: 0
            }
        );
    }

    #[test]
    fn clamps_out_of_bounds_points_into_the_shot() {
        let m = map((100, 100), (100, 100), (0, 0), 1.0);
        assert_eq!(m.to_screen(Point { x: -5, y: 500 }), Point { x: 0, y: 99 });
    }

    #[test]
    fn map_action_maps_points_only() {
        let m = map((100, 100), (200, 200), (0, 0), 1.0);
        let click = Action::Click {
            target: Target::Point(Point { x: 10, y: 20 }),
            button: MouseButton::Left,
            count: 1,
        };
        assert_eq!(
            map_action(&click, &m),
            Action::Click {
                target: Target::Point(Point { x: 20, y: 40 }),
                button: MouseButton::Left,
                count: 1
            }
        );
        let el = Target::Element(ElementRef {
            role: "button".into(),
            name: "OK".into(),
            path: vec![],
        });
        let drag = Action::Drag {
            from: Target::Point(Point { x: 1, y: 1 }),
            to: el.clone(),
        };
        assert_eq!(
            map_action(&drag, &m),
            Action::Drag {
                from: Target::Point(Point { x: 2, y: 2 }),
                to: el
            }
        );
        let scroll = Action::Scroll {
            target: None,
            dx: 0,
            dy: 3,
        };
        assert_eq!(map_action(&scroll, &m), scroll);
    }

    #[test]
    fn for_input_space_maps_into_driver_space() {
        let m = ShotMap::for_input_space(1280, 720, 1920, 1080);
        assert_eq!(
            m.to_screen(Point { x: 640, y: 360 }),
            Point { x: 960, y: 540 }
        );
        // x clamps to 1279; 1279 * 1920 / 1280 = 1918.5, which rounds half away from zero to 1919.
        assert_eq!(
            m.to_screen(Point { x: 5000, y: -3 }),
            Point { x: 1919, y: 0 }
        );
    }

    #[test]
    fn to_shot_inverts_to_screen() {
        let maps = [
            map((1280, 720), (1280, 720), (0, 0), 1.0),
            map((1280, 720), (2560, 1440), (0, 0), 1.0),
            map((1280, 800), (2560, 1600), (-1440, 0), 2.0),
            map((1280, 853), (3000, 2000), (100, -50), 1.5),
            ShotMap::for_input_space(1280, 720, 1920, 1080),
        ];
        for m in maps {
            for (x, y) in [
                (0, 0),
                (1, 1),
                (17, 300),
                (640, 360),
                (1279, 719),
                (1000, 5),
            ] {
                let p = Point {
                    x: x.min(m.shot_w as i32 - 1),
                    y: y.min(m.shot_h as i32 - 1),
                };
                let back = m.to_shot(m.to_screen(p));
                assert!(
                    (back.x - p.x).abs() <= 1 && (back.y - p.y).abs() <= 1,
                    "{m:?}: {p:?} -> {back:?}"
                );
            }
        }
        // Points off the screen clamp into the shot.
        let m = map((100, 100), (200, 200), (10, 10), 1.0);
        assert_eq!(m.to_shot(Point { x: 0, y: 9999 }), Point { x: 0, y: 99 });
        assert!(m.contains_screen(Point { x: 10, y: 209 }));
        assert!(!m.contains_screen(Point { x: 9, y: 50 }));
        assert!(!m.contains_screen(Point { x: 50, y: 210 }));
    }

    #[test]
    fn from_screen_inverts_to_screen() {
        let m = map((1280, 800), (2560, 1600), (-1440, 0), 2.0);
        let shot = Point { x: 640, y: 400 };
        assert_eq!(m.from_screen(m.to_screen(shot)), Some(shot));
        let m = map((1280, 720), (2560, 1440), (100, 50), 1.0);
        assert_eq!(
            m.from_screen(Point {
                x: 100 + 1280,
                y: 50 + 720
            }),
            Some(Point { x: 640, y: 360 })
        );
        assert_eq!(m.from_screen(Point { x: 99, y: 60 }), None);
        assert_eq!(
            m.from_screen(Point {
                x: 100 + 2560,
                y: 60
            }),
            None
        );
        assert_eq!(
            m.from_screen(Point {
                x: 100 + 2559,
                y: 50 + 1439
            }),
            Some(Point { x: 1279, y: 719 })
        );
    }

    #[test]
    fn new_reads_screen() {
        let screen = glide_capture::FakeCapturer::solid(2560, 1440).screen;
        let m = ShotMap::new(&screen, 1280, 720);
        assert_eq!(
            (m.phys_w, m.phys_h, m.shot_w, m.shot_h),
            (2560, 1440, 1280, 720)
        );
    }
}
