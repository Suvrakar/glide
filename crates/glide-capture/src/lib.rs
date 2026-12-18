//! Screen capture for Glide.
mod fake;
mod frame;
mod xcap_backend;

pub use fake::FakeCapturer;
pub use frame::Frame;
pub use xcap_backend::XcapCapturer;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("rgba buffer has {got} bytes, expected {expected}")]
    BadBuffer { expected: usize, got: usize },
    #[error("no monitor found")]
    NoMonitor,
    #[error("capture backend error: {0}")]
    Backend(String),
    #[error("image encode error: {0}")]
    Encode(String),
}

/// One captured monitor: pixels plus where it sits in the global desktop.
#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub frame: Frame,
    /// Top-left of the monitor in the OS's global coordinate space.
    pub origin_x: i32,
    pub origin_y: i32,
    /// Physical pixels per logical point (2.0 on Retina / 200% scaling).
    pub scale_factor: f32,
}

/// Anything that can produce a screenshot of the primary monitor.
pub trait Capturer {
    fn capture_primary(&self) -> Result<Screen, CaptureError>;
}
