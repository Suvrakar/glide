use crate::{CaptureError, Capturer, Frame, Screen};

/// Captures the primary monitor using the `xcap` crate
/// (X11 and Wayland on Linux, DXGI/GDI on Windows, CoreGraphics on macOS).
pub struct XcapCapturer;

const WAYLAND_HINT: &str =
    " (Wayland: glide uses the desktop portal by default; this X11/xcap path was forced or failed)";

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
    fn capture_primary(&self) -> Result<Screen, CaptureError> {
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
        let frame = Frame::new(w, h, img.into_raw())?;
        Ok(Screen {
            frame,
            origin_x: monitor.x().unwrap_or(0),
            origin_y: monitor.y().unwrap_or(0),
            scale_factor: monitor.scale_factor().unwrap_or(1.0),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_error_adds_wayland_hint() {
        let e = backend_error("boom".into(), true).to_string();
        assert!(e.contains("boom"));
        assert!(
            e.contains("(Wayland: glide uses the desktop portal by default; this X11/xcap path was forced or failed)"),
            "{e}"
        );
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
        let s = XcapCapturer.capture_primary().unwrap();
        assert!(s.frame.width > 0 && s.frame.height > 0);
    }
}
