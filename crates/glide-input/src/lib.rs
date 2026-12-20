//! Mouse/keyboard input for Glide.
mod enigo_backend;
mod portal_map;
mod recording;

pub use enigo_backend::EnigoDriver;
pub use portal_map::{keysym_for_char, keysym_for_key, to_portal_cmds, PortalCmd};
pub use recording::RecordingDriver;

use glide_core::Action;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum InputError {
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("input backend error: {0}")]
    Backend(String),
    /// Not performed on purpose (e.g. a safety check); the text says why.
    #[error("{0}")]
    Refused(String),
}

/// Executes `Action`s against some desktop (real or fake).
pub trait InputDriver {
    fn perform(&mut self, action: &Action) -> Result<(), InputError>;
    /// Coordinate space for absolute pointer moves, if it differs from screen pixels
    /// (e.g. a Wayland portal stream). Origin = captured monitor's top-left.
    fn input_space(&self) -> Option<(u32, u32)> {
        None
    }
}
