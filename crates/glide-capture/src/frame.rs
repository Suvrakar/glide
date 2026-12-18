use crate::CaptureError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

use image::{imageops::FilterType, ImageFormat, RgbaImage};
use std::io::Cursor;

impl Frame {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Frame, CaptureError> {
        let expected = width as usize * height as usize * 4;
        if rgba.len() != expected {
            return Err(CaptureError::BadBuffer {
                expected,
                got: rgba.len(),
            });
        }
        Ok(Frame {
            width,
            height,
            rgba,
        })
    }

    pub fn downscale_to_max(&self, max_side: u32) -> Frame {
        let longest = self.width.max(self.height);
        if longest <= max_side {
            return self.clone();
        }
        let scale = max_side as f64 / longest as f64;
        let w = ((self.width as f64 * scale).round() as u32).max(1);
        let h = ((self.height as f64 * scale).round() as u32).max(1);
        let img = self.as_image();
        let resized = image::imageops::resize(&img, w, h, FilterType::Triangle);
        Frame {
            width: w,
            height: h,
            rgba: resized.into_raw(),
        }
    }

    pub fn to_png(&self) -> Result<Vec<u8>, CaptureError> {
        let mut out = Cursor::new(Vec::new());
        self.as_image()
            .write_to(&mut out, ImageFormat::Png)
            .map_err(|e| CaptureError::Encode(e.to_string()))?;
        Ok(out.into_inner())
    }

    fn as_image(&self) -> RgbaImage {
        RgbaImage::from_raw(self.width, self.height, self.rgba.clone())
            .expect("Frame invariant: buffer length matches dimensions")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32) -> Frame {
        Frame::new(w, h, vec![200; (w * h * 4) as usize]).unwrap()
    }

    #[test]
    fn new_rejects_wrong_buffer_length() {
        let err = Frame::new(2, 2, vec![0; 15]).unwrap_err();
        assert!(matches!(
            err,
            CaptureError::BadBuffer {
                expected: 16,
                got: 15
            }
        ));
    }

    #[test]
    fn downscale_keeps_aspect_ratio() {
        let f = solid(400, 200).downscale_to_max(100);
        assert_eq!((f.width, f.height), (100, 50));
        assert_eq!(f.rgba.len(), 100 * 50 * 4);
    }

    #[test]
    fn downscale_is_noop_when_small() {
        let f = solid(80, 60);
        assert_eq!(f.downscale_to_max(100), f);
    }

    #[test]
    fn png_has_signature() {
        let png = solid(4, 4).to_png().unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    }
}
