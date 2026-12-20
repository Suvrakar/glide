//! The YAML skill format.
//!
//! Templating: `{{name}}` (optionally `{{ name }}`), names are `[a-z0-9_]+`.
//! It applies only to step intents and `type` action text. There is no other
//! syntax, and in v0.4 a literal `{{` cannot be escaped.
use glide_core::Action;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SkillError {
    #[error("skill I/O error: {0}")]
    Io(String),
    #[error("skill YAML error: {0}")]
    Yaml(String),
    #[error("invalid skill: {0}")]
    Invalid(String),
    #[error("missing value for parameter `{0}`")]
    MissingParam(String),
    #[error("unknown parameter `{0}`")]
    UnknownParam(String),
}

fn version_1() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Skill {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub params: BTreeMap<String, ParamSpec>,
    pub steps: Vec<Step>,
    #[serde(default = "version_1")]
    pub version: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParamSpec {
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub default: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub intent: String,
    pub action: Action,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<StepTarget>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepTarget {
    /// base64 PNG, grayscale, <= 64x64, cropped from the shot-space image.
    pub template: String,
    /// Where the action's point lies inside the template (pixels).
    pub anchor: [u32; 2],
    /// Shot-space point used when the template can't be found and healing is off/fails.
    pub fallback_point: [i32; 2],
    /// Shot-space size the skill was recorded at (for scaling fallback_point).
    pub shot_size: [u32; 2],
}

/// Most steps a skill may have.
pub const MAX_STEPS: usize = 500;

/// Parse and validate a skill.
pub fn parse(yaml: &str) -> Result<Skill, SkillError> {
    let skill: Skill = serde_norway::from_str(yaml).map_err(|e| SkillError::Yaml(e.to_string()))?;
    skill.validate()?;
    Ok(skill)
}

pub fn to_yaml(skill: &Skill) -> Result<String, SkillError> {
    serde_norway::to_string(skill).map_err(|e| SkillError::Yaml(e.to_string()))
}

/// Read, parse and validate a skill file.
pub fn load(path: &Path) -> Result<Skill, SkillError> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| SkillError::Io(format!("{}: {e}", path.display())))?;
    parse(&text)
}

/// Validate and write a skill atomically: write `<path>.tmp`, sync, rename.
pub fn save(skill: &Skill, path: &Path) -> Result<(), SkillError> {
    use std::io::Write;
    skill.validate()?;
    let yaml = to_yaml(skill)?;
    let mut tmp_name = path
        .file_name()
        .ok_or_else(|| SkillError::Io(format!("{}: not a file path", path.display())))?
        .to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    let io = |e: std::io::Error| SkillError::Io(format!("{}: {e}", path.display()));
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(yaml.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(io)
}

/// Walk `s`, replacing every `{{ name }}` with `f(name)`. Substituted values
/// are not rescanned. A `{{` that doesn't start a well-formed placeholder is
/// an error (there is no escape syntax in v0.4).
fn render(
    s: &str,
    mut f: impl FnMut(&str) -> Result<String, SkillError>,
) -> Result<String, SkillError> {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("{{") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let close = after
            .find("}}")
            .ok_or_else(|| SkillError::Invalid(format!("unclosed `{{{{` in {s:?}")))?;
        let name = after[..close].trim_matches(|c| c == ' ' || c == '\t');
        let well_formed = !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !well_formed {
            return Err(SkillError::Invalid(format!(
                "bad placeholder `{{{{{}}}}}` in {s:?} (names are [a-z0-9_]+)",
                &after[..close]
            )));
        }
        out.push_str(&f(name)?);
        rest = &after[close + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Apply `f` to every templated string of a step: the intent and `type` text.
fn render_step(
    step: &Step,
    mut f: impl FnMut(&str) -> Result<String, SkillError>,
) -> Result<Step, SkillError> {
    let mut out = step.clone();
    out.intent = render(&step.intent, &mut f)?;
    if let Action::Type { text } = &step.action {
        out.action = Action::Type {
            text: render(text, &mut f)?,
        };
    }
    Ok(out)
}

impl Skill {
    /// Structural checks: version 1, non-empty name, 1..=500 steps, every
    /// placeholder declared, and every action valid once defaults are bound.
    pub fn validate(&self) -> Result<(), SkillError> {
        let bad = |m: String| Err(SkillError::Invalid(m));
        if self.version != 1 {
            return bad(format!("unsupported skill version {}", self.version));
        }
        if self.name.trim().is_empty() {
            return bad("skill name is empty".into());
        }
        if self.steps.is_empty() {
            return bad("skill has no steps".into());
        }
        if self.steps.len() > MAX_STEPS {
            return bad(format!("skill has more than {MAX_STEPS} steps"));
        }
        for (i, step) in self.steps.iter().enumerate() {
            // Bind defaults; params without one keep their placeholder text.
            let bound = render_step(step, |name| match self.params.get(name) {
                None => Err(SkillError::Invalid(format!(
                    "step {}: `{{{{{name}}}}}` is not a declared param",
                    i + 1
                ))),
                Some(ParamSpec {
                    default: Some(d), ..
                }) => Ok(d.clone()),
                Some(_) => Ok(format!("{{{{{name}}}}}")),
            })?;
            bound
                .action
                .validate()
                .map_err(|e| SkillError::Invalid(format!("step {}: {e}", i + 1)))?;
        }
        Ok(())
    }

    /// Substitute params (args, else defaults) and re-validate the result.
    pub fn bind(&self, args: &BTreeMap<String, String>) -> Result<Skill, SkillError> {
        if let Some(unknown) = args.keys().find(|k| !self.params.contains_key(*k)) {
            return Err(SkillError::UnknownParam(unknown.clone()));
        }
        let mut values = BTreeMap::new();
        for (name, spec) in &self.params {
            let v = args
                .get(name)
                .or(spec.default.as_ref())
                .ok_or_else(|| SkillError::MissingParam(name.clone()))?;
            values.insert(name.as_str(), v.clone());
        }
        let lookup = |name: &str| {
            values.get(name).cloned().ok_or_else(|| {
                SkillError::Invalid(format!("`{{{{{name}}}}}` is not a declared param"))
            })
        };
        let steps = self
            .steps
            .iter()
            .map(|s| render_step(s, lookup))
            .collect::<Result<Vec<_>, _>>()?;
        let bound = Skill {
            steps,
            ..self.clone()
        };
        bound.validate()?;
        Ok(bound)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_core::{Key, MouseButton, Point, Target};

    const EXAMPLE: &str = r#"version: 1
name: new-text-note
description: Open a new note in the focused text editor and type a title
params:
  title: { description: "Note title", default: "Untitled" }
steps:
  - intent: "Create a new document"
    action: { type: key, combo: "ctrl+n" }
  - intent: "Wait for the new document"
    action: { type: wait, ms: 500 }
  - intent: "Type the title"
    action: { type: type, text: "{{title}}" }
"#;

    fn args(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn step(intent: &str, action: Action) -> Step {
        Step {
            intent: intent.into(),
            action,
            target: None,
        }
    }

    fn rich_skill() -> Skill {
        let mut params = BTreeMap::new();
        params.insert(
            "who".to_string(),
            ParamSpec {
                description: "Recipient".into(),
                default: None,
            },
        );
        params.insert(
            "greeting".to_string(),
            ParamSpec {
                description: String::new(),
                default: Some("Hello".into()),
            },
        );
        Skill {
            name: "greet".into(),
            description: "Say hi".into(),
            params,
            steps: vec![
                Step {
                    intent: "Click the message box".into(),
                    action: Action::Click {
                        target: Target::Point(Point { x: 10, y: 20 }),
                        button: MouseButton::Left,
                        count: 1,
                    },
                    target: Some(StepTarget {
                        template: "iVBORw0KGgo=".into(),
                        anchor: [5, 6],
                        fallback_point: [10, 20],
                        shot_size: [1280, 720],
                    }),
                },
                step(
                    "Type a greeting for {{ who }}",
                    Action::Type {
                        text: "{{greeting}}, {{who}}!".into(),
                    },
                ),
                step(
                    "Send",
                    Action::Key {
                        combo: vec![Key::Ctrl, Key::Enter],
                    },
                ),
            ],
            version: 1,
        }
    }

    #[test]
    fn round_trips_through_yaml() {
        let s = rich_skill();
        let yaml = to_yaml(&s).unwrap();
        assert_eq!(parse(&yaml).unwrap(), s);
    }

    #[test]
    fn appendix_example_parses() {
        let s = parse(EXAMPLE).unwrap();
        assert_eq!(s.name, "new-text-note");
        assert_eq!(s.steps.len(), 3);
        assert_eq!(
            s.steps[0].action,
            Action::Key {
                combo: vec![Key::Ctrl, Key::Char('n')]
            }
        );
        assert_eq!(s.params["title"].default.as_deref(), Some("Untitled"));
    }

    #[test]
    fn bind_substitutes_params_and_defaults() {
        let bound = rich_skill().bind(&args(&[("who", "Ada")])).unwrap();
        assert_eq!(bound.steps[1].intent, "Type a greeting for Ada");
        assert_eq!(
            bound.steps[1].action,
            Action::Type {
                text: "Hello, Ada!".into()
            }
        );
        let bound = rich_skill()
            .bind(&args(&[("who", "Bo"), ("greeting", "Hi")]))
            .unwrap();
        assert_eq!(
            bound.steps[1].action,
            Action::Type {
                text: "Hi, Bo!".into()
            }
        );
        let ex = parse(EXAMPLE).unwrap().bind(&BTreeMap::new()).unwrap();
        assert_eq!(
            ex.steps[2].action,
            Action::Type {
                text: "Untitled".into()
            }
        );
    }

    #[test]
    fn bind_missing_param_errors() {
        let err = rich_skill().bind(&BTreeMap::new()).unwrap_err();
        assert_eq!(err, SkillError::MissingParam("who".into()));
    }

    #[test]
    fn bind_unknown_arg_errors() {
        let err = rich_skill()
            .bind(&args(&[("who", "Ada"), ("nope", "x")]))
            .unwrap_err();
        assert_eq!(err, SkillError::UnknownParam("nope".into()));
    }

    #[test]
    fn bind_revalidates_length_after_substitution() {
        let long = "x".repeat(glide_core::MAX_TYPE_CHARS);
        let err = rich_skill()
            .bind(&args(&[("who", long.as_str())]))
            .unwrap_err();
        assert!(matches!(err, SkillError::Invalid(_)), "{err:?}");
    }

    #[test]
    fn undeclared_placeholder_fails_validate() {
        let mut s = rich_skill();
        s.steps[2].intent = "Send to {{ channel }}".into();
        assert!(matches!(s.validate(), Err(SkillError::Invalid(_))));
        let yaml = EXAMPLE.replace("{{title}}", "{{name}}");
        assert!(matches!(parse(&yaml), Err(SkillError::Invalid(_))));
    }

    #[test]
    fn malformed_placeholder_fails_validate() {
        for bad in ["{{Title}}", "{{ }}", "{{title", "{{ti-tle}}"] {
            let yaml = EXAMPLE.replace("{{title}}", bad);
            assert!(matches!(parse(&yaml), Err(SkillError::Invalid(_))), "{bad}");
        }
    }

    #[test]
    fn yaml_output_is_readable() {
        let yaml = to_yaml(&parse(EXAMPLE).unwrap()).unwrap();
        assert!(yaml.contains("type: key"), "{yaml}");
        assert!(yaml.contains("text: '{{title}}'"), "{yaml}");
    }

    #[test]
    fn version_2_fails() {
        let yaml = EXAMPLE.replace("version: 1", "version: 2");
        assert!(matches!(parse(&yaml), Err(SkillError::Invalid(_))));
    }

    #[test]
    fn zero_steps_fails() {
        let mut s = rich_skill();
        s.steps.clear();
        assert!(matches!(s.validate(), Err(SkillError::Invalid(_))));
    }

    #[test]
    fn too_many_steps_fails() {
        let mut s = rich_skill();
        s.steps = vec![step("Wait", Action::Wait { ms: 1 }); 501];
        assert!(matches!(s.validate(), Err(SkillError::Invalid(_))));
    }

    #[test]
    fn empty_name_fails() {
        let mut s = rich_skill();
        s.name = "  ".into();
        assert!(matches!(s.validate(), Err(SkillError::Invalid(_))));
    }

    #[test]
    fn invalid_action_fails() {
        let yaml = EXAMPLE.replace("ms: 500", "ms: 20000");
        assert!(matches!(parse(&yaml), Err(SkillError::Invalid(_))));
    }

    #[test]
    fn malformed_yaml_is_yaml_error() {
        assert!(matches!(parse("name: [unclosed"), Err(SkillError::Yaml(_))));
    }

    #[test]
    fn save_then_load_leaves_no_tmp() {
        let dir = std::env::temp_dir().join(format!(
            "glide-skills-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("greet.yaml");
        let s = rich_skill();
        save(&s, &path).unwrap();
        assert_eq!(load(&path).unwrap(), s);
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["greet.yaml".to_string()]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn load_missing_file_is_io_error() {
        let err = load(Path::new("/definitely/not/here.yaml")).unwrap_err();
        assert!(matches!(err, SkillError::Io(_)));
    }
}
