//! Core, OS-independent types shared by all Glide crates.
mod action;
mod error;
mod geometry;
mod key;

pub use action::{Action, ElementRef, MouseButton, Target};
pub use error::CoreError;
pub use geometry::{Point, Rect};
pub use key::{parse_combo, Key};
