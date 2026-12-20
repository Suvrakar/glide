//! What the agent may do, asking the user, and recording what happened.
mod audit;
mod confirm;
mod dialog;
mod policy;
mod sanitize;

pub use audit::{AuditEntry, AuditLog};
pub use confirm::{Confirmer, ScriptedConfirmer, TerminalConfirmer};
pub use dialog::{dialog_command, DialogCmd, DialogConfirmer};
pub use policy::{Policy, Risk};
pub use sanitize::{sanitize, strip_invisible};
