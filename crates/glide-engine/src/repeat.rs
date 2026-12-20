//! Stuck-loop guard: a model proposing the same action again and again while
//! the screen does not change.
//!
//! Each proposal is remembered with a fingerprint of the screenshot it was
//! made on. A proposal counts as a repeat of an earlier one when the action
//! JSON is identical and the screen looks the same (see [`Fingerprint`]); a
//! changed screen means the action had an effect, so it does not count. The
//! [`MAX_REPEATS`]th such proposal within the last [`REPEAT_WINDOW`] steps is
//! refused, which also catches alternation like A,B,A,B,A.
use glide_capture::Frame;
use std::collections::VecDeque;

/// Proposals of the same action on an unchanged screen, within the window,
/// that make the latest one refused.
pub const MAX_REPEATS: usize = 3;
/// Steps the guard looks back over.
pub const REPEAT_WINDOW: usize = 6;

const FP_W: u32 = 32;
const FP_H: u32 = 18;
/// Gray levels a cell may move without counting as changed (noise, caret).
const CELL_TOLERANCE: u8 = 12;
/// Changed cells tolerated before the screen counts as changed.
const MAX_CHANGED_CELLS: usize = 2;

/// A 32x18 grayscale thumbnail of a screenshot (block averages). Compared
/// cell by cell rather than as an average hash, which can't tell two plain
/// screens of different brightness apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint(Vec<u8>);

impl Fingerprint {
    pub fn of(frame: &Frame) -> Fingerprint {
        let (w, h) = (frame.width.max(1), frame.height.max(1));
        let mut sum = vec![0u64; (FP_W * FP_H) as usize];
        let mut n = vec![0u64; (FP_W * FP_H) as usize];
        for y in 0..frame.height {
            let cy = (y as u64 * FP_H as u64 / h as u64) as usize;
            for x in 0..frame.width {
                let cx = (x as u64 * FP_W as u64 / w as u64) as usize;
                let i = ((y * frame.width + x) * 4) as usize;
                let Some(px) = frame.rgba.get(i..i + 3) else {
                    continue;
                };
                // Integer luma (BT.601).
                let gray = (299 * px[0] as u64 + 587 * px[1] as u64 + 114 * px[2] as u64) / 1000;
                let c = cy * FP_W as usize + cx;
                sum[c] += gray;
                n[c] += 1;
            }
        }
        Fingerprint(
            sum.iter()
                .zip(&n)
                .map(|(s, n)| if *n == 0 { 0 } else { (s / n) as u8 })
                .collect(),
        )
    }

    /// Whether two screens look the same: at most a couple of cells moved
    /// more than a few gray levels.
    pub fn same_screen(&self, other: &Fingerprint) -> bool {
        self.0
            .iter()
            .zip(&other.0)
            .filter(|(a, b)| a.abs_diff(**b) > CELL_TOLERANCE)
            .count()
            <= MAX_CHANGED_CELLS
    }
}

/// The last [`REPEAT_WINDOW`] proposals and the screens they were made on.
#[derive(Debug, Default)]
pub struct RepeatGuard {
    recent: VecDeque<(String, Fingerprint)>,
}

impl RepeatGuard {
    /// Record a proposal (`action` as its JSON); true if it is the
    /// [`MAX_REPEATS`]th of the same action on this same screen within the
    /// window.
    pub fn propose(&mut self, action: &str, screen: Fingerprint) -> bool {
        let earlier = self
            .recent
            .iter()
            .filter(|(a, fp)| a == action && fp.same_screen(&screen))
            .count();
        if self.recent.len() == REPEAT_WINDOW - 1 {
            self.recent.pop_front();
        }
        self.recent.push_back((action.to_string(), screen));
        earlier + 1 >= MAX_REPEATS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: u32, h: u32, f: impl Fn(u32, u32) -> u8) -> Frame {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let g = f(x, y);
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
        }
        Frame::new(w, h, rgba).unwrap()
    }

    fn solid(g: u8) -> Fingerprint {
        Fingerprint::of(&frame(320, 180, |_, _| g))
    }

    #[test]
    fn plain_screens_of_different_brightness_differ() {
        assert!(solid(100).same_screen(&solid(100)));
        assert!(solid(100).same_screen(&solid(105)));
        assert!(!solid(100).same_screen(&solid(200)));
    }

    #[test]
    fn a_small_change_is_noise_but_a_new_window_is_not() {
        let base = solid(50);
        // A 4x4 caret in one 10x10 cell barely moves its average.
        let caret = Fingerprint::of(&frame(
            320,
            180,
            |x, y| {
                if x < 4 && y < 4 {
                    255
                } else {
                    50
                }
            },
        ));
        assert!(base.same_screen(&caret));
        // A dialog over the middle third changes many cells.
        let dialog = Fingerprint::of(&frame(320, 180, |x, y| {
            if (100..220).contains(&x) && (60..120).contains(&y) {
                230
            } else {
                50
            }
        }));
        assert!(!base.same_screen(&dialog));
    }

    #[test]
    fn third_repeat_on_an_unchanged_screen_is_refused() {
        let mut g = RepeatGuard::default();
        assert!(!g.propose("A", solid(10)));
        assert!(!g.propose("A", solid(10)));
        assert!(g.propose("A", solid(10)));
    }

    #[test]
    fn a_changing_screen_resets_the_count() {
        let mut g = RepeatGuard::default();
        for i in 0..6 {
            assert!(!g.propose("A", solid(i * 40)), "{i}");
        }
    }

    #[test]
    fn alternation_within_the_window_is_caught() {
        let mut g = RepeatGuard::default();
        let s = || solid(10);
        assert!(!g.propose("A", s()));
        assert!(!g.propose("B", s()));
        assert!(!g.propose("A", s()));
        assert!(!g.propose("B", s()));
        assert!(g.propose("A", s()));
    }

    #[test]
    fn repeats_older_than_the_window_are_forgotten() {
        let mut g = RepeatGuard::default();
        assert!(!g.propose("A", solid(10)));
        for b in ["B", "C", "D", "E", "F"] {
            assert!(!g.propose(b, solid(10)));
        }
        // The first A fell out of the 6-step window.
        assert!(!g.propose("A", solid(10)));
        assert!(!g.propose("A", solid(10)));
        assert!(g.propose("A", solid(10)));
    }
}
