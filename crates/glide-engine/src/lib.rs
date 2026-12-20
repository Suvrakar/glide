//! Glide's agent loop: prompt, reply parsing, coordinate mapping, execution.
mod agent;
mod coords;
mod grounding;
mod protocol;
mod repeat;
mod space;

pub use agent::{
    Agent, AgentOptions, EngineError, Outcome, StepRecord, DECISION_ALLOWED, DECISION_CONFIRMED,
    REPEAT_FEEDBACK,
};
pub use coords::{map_action, ShotMap};
pub use glide_models::CoordSpace;
pub use grounding::{
    audit_targets, confirm_target_line, describe, element_lines, element_lines_in, element_names,
    element_targets_allowed, resolve_targets, target_note, wayland_session, Touched,
    ELEMENTS_DISABLED, MAX_ANCESTORS, MAX_PROMPT_ELEMENTS, NO_TREE, POLICY_NAME_CHARS,
};
pub use protocol::{
    parse_reply, system_prompt, system_prompt_for, system_prompt_with, AgentStep, ParseError,
    ELEMENT_TARGETS, SELF_TERMINAL_RULE,
};
pub use repeat::{Fingerprint, RepeatGuard, MAX_REPEATS, REPEAT_WINDOW};
pub use space::{
    action_to_model, action_to_shot, parse_reply_in, point_to_model, point_to_shot, ModelStep,
    NORM_MAX,
};
