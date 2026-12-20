//! Glide's agent loop: prompt, reply parsing, coordinate mapping, execution.
mod agent;
mod coords;
mod grounding;
mod protocol;

pub use agent::{
    Agent, AgentOptions, EngineError, Outcome, StepRecord, DECISION_ALLOWED, DECISION_CONFIRMED,
};
pub use coords::{map_action, ShotMap};
pub use grounding::{
    audit_targets, confirm_target_line, describe, element_lines, element_names,
    element_targets_allowed, resolve_targets, target_note, wayland_session, Touched,
    ELEMENTS_DISABLED, MAX_ANCESTORS, MAX_PROMPT_ELEMENTS, NO_TREE, POLICY_NAME_CHARS,
};
pub use protocol::{
    parse_reply, system_prompt, system_prompt_with, AgentStep, ParseError, ELEMENT_TARGETS,
};
