//! Glide's agent loop: prompt, reply parsing, coordinate mapping, execution.
mod agent;
mod coords;
mod protocol;

pub use agent::{
    Agent, AgentOptions, EngineError, Outcome, StepRecord, DECISION_ALLOWED, DECISION_CONFIRMED,
};
pub use coords::{map_action, ShotMap};
pub use protocol::{parse_reply, system_prompt, AgentStep, ParseError};
