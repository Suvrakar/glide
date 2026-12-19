//! One xdg-desktop-portal RemoteDesktop+ScreenCast session (Linux/Wayland):
//! screen frames via PipeWire and pointer/keyboard input via portal `Notify*`
//! calls. The user approves the desktop's dialog once; a restore token
//! remembers the approval. On other OSes only the pure [`convert`] helpers
//! are compiled.

pub mod convert;

#[cfg(target_os = "linux")]
mod frames;
#[cfg(target_os = "linux")]
mod session;

#[cfg(target_os = "linux")]
pub use session::{PortalError, PortalSession};

#[cfg(target_os = "linux")]
mod wrappers;
#[cfg(target_os = "linux")]
pub use wrappers::{open_portal, PortalCapturer, PortalDriver};
