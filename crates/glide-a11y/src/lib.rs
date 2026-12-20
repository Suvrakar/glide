//! Accessibility-tree snapshots of the focused window, so Glide can target
//! real UI elements (role + name) and check what a click lands on.
mod tree;

pub use tree::{
    element, A11yError, A11yProvider, Element, ElementTree, FakeProvider, NullProvider,
    ResolveError,
};
