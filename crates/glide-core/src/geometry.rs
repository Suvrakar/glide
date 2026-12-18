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
        let clamp = |v: i64| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        Point {
            x: clamp(self.x as i64 + (self.w / 2) as i64),
            y: clamp(self.y as i64 + (self.h / 2) as i64),
        }
    }
    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x
            && p.y >= self.y
            && (p.x as i64) < self.x as i64 + self.w as i64
            && (p.y as i64) < self.y as i64 + self.h as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn center_of_rect() {
        let r = Rect {
            x: 10,
            y: 20,
            w: 100,
            h: 50,
        };
        assert_eq!(r.center(), Point { x: 60, y: 45 });
    }

    #[test]
    fn center_does_not_overflow_on_extreme_rects() {
        let r = Rect {
            x: i32::MAX,
            y: i32::MIN,
            w: u32::MAX,
            h: u32::MAX,
        };
        assert_eq!(
            r.center(),
            Point {
                x: i32::MAX,
                y: (i32::MIN as i64 + (u32::MAX / 2) as i64) as i32
            }
        );
    }

    #[test]
    fn contains_is_inclusive_start_exclusive_end() {
        let r = Rect {
            x: 0,
            y: 0,
            w: 10,
            h: 10,
        };
        assert!(r.contains(Point { x: 0, y: 0 }));
        assert!(r.contains(Point { x: 9, y: 9 }));
        assert!(!r.contains(Point { x: 10, y: 5 }));
        assert!(!r.contains(Point { x: -1, y: 5 }));
    }
}
