//! Accessibility-tree snapshots of the focused window, so Glide can target
//! real UI elements (role + name) and check what a click lands on.
#[cfg(target_os = "linux")]
mod atspi;
mod platform;
mod threaded;
mod tree;
#[cfg(windows)]
mod uia;

pub use platform::platform_provider;
pub use threaded::{Backend, ThreadedProvider};

pub use tree::{
    cap_text, element, A11yError, A11yProvider, Element, ElementTree, FakeProvider, NullProvider,
    ResolveError, MAX_TEXT_CHARS,
};
