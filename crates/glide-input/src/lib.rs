//! Mouse/keyboard input for Glide.
mod enigo_backend;
mod recording;

pub use enigo_backend::EnigoDriver;
pub use recording::RecordingDriver;

use glide_core::Action;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum InputError {
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("input backend error: {0}")]
    Backend(String),
}

/// Executes `Action`s against some desktop (real or fake).
pub trait InputDriver {
    fn perform(&mut self, action: &Action) -> Result<(), InputError>;
}
