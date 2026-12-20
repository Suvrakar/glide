//! Skills: a task learned once, saved as YAML, and replayed with zero model calls.
//!
//! A skill file is **untrusted input**: replaying one goes through the same
//! validation, policy and confirmation path as model-proposed actions.
mod format;

pub use format::{load, parse, save, to_yaml, ParamSpec, Skill, SkillError, Step, StepTarget};
