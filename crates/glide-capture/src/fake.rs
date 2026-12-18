use crate::{CaptureError, Capturer, Frame, Screen};

/// Returns a fixed screen. For tests and dry runs.
#[derive(Debug, Clone)]
pub struct FakeCapturer {
    pub screen: Screen,
}

impl FakeCapturer {
    pub fn solid(width: u32, height: u32) -> FakeCapturer {
        let frame = Frame::new(width, height, vec![128; (width * height * 4) as usize])
            .expect("solid frame has a matching buffer");
        FakeCapturer {
            screen: Screen {
                frame,
                origin_x: 0,
                origin_y: 0,
                scale_factor: 1.0,
            },
        }
    }
}

impl Capturer for FakeCapturer {
    fn capture_primary(&self) -> Result<Screen, CaptureError> {
        Ok(self.screen.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
