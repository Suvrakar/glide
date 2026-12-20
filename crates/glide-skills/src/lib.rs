//! Skills: a task learned once, saved as YAML, and replayed with zero model calls.
//!
//! A skill file is **untrusted input**: replaying one goes through the same
//! validation, policy and confirmation path as model-proposed actions.
mod build;
mod format;
mod locate;
mod prescan;
pub mod record;
mod replay;

pub use build::skill_from_trace;
pub use format::{
    load, parse, save, to_yaml, ParamSpec, Skill, SkillError, Step, StepTarget,
    MAX_DESCRIPTION_CHARS, MAX_INTENT_CHARS, MAX_NAME_CHARS, MAX_PARAMS, MAX_PARAM_NAME,
    MAX_SHOT_SIDE, MAX_STEPS,
};
pub use locate::{decode_template, encode_template, locate, make_target, Gray, Located};
pub use prescan::{MAX_FLOW_DEPTH, MAX_INDENT, MAX_LINE_INDICATORS, MAX_YAML_BYTES};
pub use record::{skill_from_events, RawEvent, Recorded, Shot};
pub use replay::{
    locate_step, needs_screen, ReplayError, ReplayOptions, ReplayReport, Replayer, StepOutcome,
};
