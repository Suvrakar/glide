//! Glide's agent loop: prompt, reply parsing, coordinate mapping, execution.
mod agent;
mod coords;
mod protocol;

pub use agent::{Agent, AgentOptions, EngineError, Outcome, StepRecord};
pub use coords::{map_action, ShotMap};
pub use protocol::{parse_reply, system_prompt, AgentStep, ParseError};
