use crate::{CaptureError, Capturer, Frame, Screen};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// Returns a fixed screen, or a scripted sequence of frames. For tests and dry runs.
#[derive(Debug, Clone)]
pub struct FakeCapturer {
    /// The screen returned when no sequence is set (and the sequence's first frame).
    pub screen: Screen,
    /// Frames returned in order; the last one repeats. Empty means "always `screen`".
    sequence: Vec<Frame>,
    /// Shared between clones so a cloned capturer advances the same sequence.
    next: Arc<AtomicUsize>,
}

fn screen_of(frame: Frame) -> Screen {
    Screen {
        frame,
        origin_x: 0,
        origin_y: 0,
        scale_factor: 1.0,
    }
}

impl FakeCapturer {
    pub fn solid(width: u32, height: u32) -> FakeCapturer {
        let frame = Frame::new(width, height, vec![128; (width * height * 4) as usize])
            .expect("solid frame has a matching buffer");
        FakeCapturer::from_frame(frame)
    }

    /// Always returns `frame` (origin 0,0, scale 1).
    pub fn from_frame(frame: Frame) -> FakeCapturer {
        FakeCapturer {
            screen: screen_of(frame),
            sequence: Vec::new(),
            next: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Returns `frames` in order, then repeats the last one.
    ///
    /// # Panics
    /// If `frames` is empty.
    pub fn sequence(frames: Vec<Frame>) -> FakeCapturer {
        let first = frames
            .first()
            .cloned()
            .expect("FakeCapturer::sequence needs at least one frame");
        FakeCapturer {
            screen: screen_of(first),
            sequence: frames,
            next: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl Capturer for FakeCapturer {
    fn capture_primary(&self) -> Result<Screen, CaptureError> {
        if self.sequence.is_empty() {
            return Ok(self.screen.clone());
        }
        let i = self
            .next
            .fetch_add(1, Ordering::Relaxed)
            .min(self.sequence.len() - 1);
        Ok(Screen {
            frame: self.sequence[i].clone(),
            ..self.screen.clone()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tagged(tag: u8) -> Frame {
        Frame::new(2, 1, vec![tag; 8]).unwrap()
    }

    #[test]
    fn from_frame_returns_that_frame() {
        let fake = FakeCapturer::from_frame(tagged(7));
        for _ in 0..2 {
            let s = fake.capture_primary().unwrap();
            assert_eq!(s.frame, tagged(7));
            assert_eq!((s.origin_x, s.origin_y, s.scale_factor), (0, 0, 1.0));
        }
    }

    #[test]
    fn sequence_returns_frames_in_order_then_repeats_last() {
        let fake = FakeCapturer::sequence(vec![tagged(1), tagged(2), tagged(3)]);
        let got: Vec<u8> = (0..5)
            .map(|_| fake.capture_primary().unwrap().frame.rgba[0])
            .collect();
        assert_eq!(got, vec![1, 2, 3, 3, 3]);
    }

    #[test]
    fn fake_returns_its_screen() {
        let fake = FakeCapturer::solid(8, 4);
        let s = fake.capture_primary().unwrap();
        assert_eq!(
            (
                s.frame.width,
                s.frame.height,
                s.origin_x,
                s.origin_y,
                s.scale_factor
            ),
            (8, 4, 0, 0, 1.0)
        );
        assert_eq!(s.frame.rgba.len(), 8 * 4 * 4);
    }
}
