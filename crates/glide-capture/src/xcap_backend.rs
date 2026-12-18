use crate::{CaptureError, Capturer, Frame};

/// Captures the primary monitor using the `xcap` crate
/// (X11/Wayland on Linux, DXGI/GDI on Windows, CoreGraphics on macOS).
pub struct XcapCapturer;

impl Capturer for XcapCapturer {
    fn capture_primary(&self) -> Result<Frame, CaptureError> {
        let monitors = xcap::Monitor::all().map_err(|e| CaptureError::Backend(e.to_string()))?;
        let monitor = monitors
            .iter()
            .find(|m| m.is_primary().unwrap_or(false))
            .or_else(|| monitors.first())
            .ok_or(CaptureError::NoMonitor)?;
        let img = monitor
            .capture_image()
            .map_err(|e| CaptureError::Backend(e.to_string()))?;
        let (w, h) = img.dimensions();
        Frame::new(w, h, img.into_raw())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs a real display"]
    fn captures_primary_monitor() {
        let f = XcapCapturer.capture_primary().unwrap();
        assert!(f.width > 0 && f.height > 0);
    }
}
