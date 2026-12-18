//! Screen capture for Glide.
mod frame;
mod xcap_backend;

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

/// Anything that can produce a screenshot of the primary monitor.
pub trait Capturer {
    fn capture_primary(&self) -> Result<Frame, CaptureError>;
}
