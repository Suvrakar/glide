use crate::{CaptureError, Capturer, Frame};

/// Captures the primary monitor using the `xcap` crate
/// (X11 on Linux; native Wayland is not yet supported, DXGI/GDI on Windows, CoreGraphics on macOS).
pub struct XcapCapturer;

const WAYLAND_HINT: &str =
    " (Wayland session detected: v0.1 screen capture needs an X11 session; Wayland support is planned)";

fn backend_error(msg: String, wayland: bool) -> CaptureError {
    if wayland {
        CaptureError::Backend(format!("{msg}{WAYLAND_HINT}"))
    } else {
        CaptureError::Backend(msg)
    }
}

fn wayland_session() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some()
}

impl Capturer for XcapCapturer {
    fn capture_primary(&self) -> Result<Frame, CaptureError> {
        let wayland = wayland_session();
        let monitors = xcap::Monitor::all().map_err(|e| backend_error(e.to_string(), wayland))?;
        let monitor = monitors
            .iter()
            .find(|m| m.is_primary().unwrap_or(false))
            .or_else(|| monitors.first())
            .ok_or(CaptureError::NoMonitor)?;
        let img = monitor
            .capture_image()
            .map_err(|e| backend_error(e.to_string(), wayland))?;
        let (w, h) = img.dimensions();
        Frame::new(w, h, img.into_raw())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_error_adds_wayland_hint() {
        let e = backend_error("boom".into(), true).to_string();
        assert!(e.contains("boom"));
        assert!(e.contains("Wayland session detected"));
    }

    #[test]
    fn backend_error_plain_without_wayland() {
        let e = backend_error("boom".into(), false).to_string();
        assert!(e.contains("boom"));
        assert!(!e.contains("Wayland"));
    }

    #[test]
    #[ignore = "needs a real display"]
    fn captures_primary_monitor() {
        let f = XcapCapturer.capture_primary().unwrap();
        assert!(f.width > 0 && f.height > 0);
    }
}
