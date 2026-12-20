//! Glide's agent loop: prompt, reply parsing, coordinate mapping, execution.
mod agent;
mod coords;
mod grounding;
mod protocol;

pub use agent::{Agent, AgentOptions, EngineError, Outcome, StepRecord};
pub use coords::{map_action, ShotMap};
pub use grounding::{
    describe, element_lines, resolve_targets, target_note, Touched, MAX_PROMPT_ELEMENTS, NO_TREE,
};
pub use protocol::{
    parse_reply, system_prompt, system_prompt_with, AgentStep, ParseError, ELEMENT_TARGETS,
};
