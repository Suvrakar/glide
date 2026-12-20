//! One xdg-desktop-portal session (Linux/Wayland): screen frames via PipeWire
//! and, in control mode (RemoteDesktop+ScreenCast), pointer/keyboard input via
//! portal `Notify*` calls. A control session can be remembered with a restore
//! token; a capture-only (plain ScreenCast) session never is. On other OSes
//! only the pure [`convert`] helpers are compiled.

pub mod convert;

#[cfg(target_os = "linux")]
mod frames;
#[cfg(target_os = "linux")]
mod session;

#[cfg(target_os = "linux")]
pub use session::{take_stale_token_notice, PortalError, PortalSession, SessionMode};

#[cfg(target_os = "linux")]
mod wrappers;
#[cfg(target_os = "linux")]
pub use wrappers::{open_portal, PortalCapturer, PortalDriver};
