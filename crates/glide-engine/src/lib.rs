//! Glide's agent loop: prompt, reply parsing, coordinate mapping, execution.
mod coords;
mod protocol;

pub use coords::{map_action, ShotMap};
pub use protocol::{parse_reply, system_prompt, AgentStep, ParseError};
