//! What the agent may do, asking the user, and recording what happened.
mod audit;
mod confirm;
mod dialog;
mod policy;
mod sanitize;

pub use audit::{AuditEntry, AuditLog};
pub use confirm::{flush_tty_input, Confirmer, ScriptedConfirmer, TerminalConfirmer};
pub use dialog::{dialog_command, DialogCmd, DialogConfirmer};
pub use policy::{Policy, Risk, SELF_CONFIRM_DENIED};
pub use sanitize::{sanitize, strip_invisible};
