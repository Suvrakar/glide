//! The YAML skill format.
//!
//! Templating: `{{name}}` (optionally `{{ name }}`), names are `[a-z0-9_]+`.
//! It applies only to step intents and `type` action text. There is no other
//! syntax, and in v0.4 a literal `{{` cannot be escaped in a skill file.
//! Values passed to [`Skill::bind`] are inserted verbatim (never rescanned),
//! so an argument may contain `{{`.
//!
//! Skill files are untrusted: input size, nesting and YAML aliases are
//! bounded before parsing (see `prescan`), unknown fields are rejected, and
//! every string, count and coordinate is capped by [`Skill::validate`].
use glide_core::{Action, Target};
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
#[serde(deny_unknown_fields)]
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
#[serde(deny_unknown_fields)]
pub struct ParamSpec {
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub default: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub intent: String,
    pub action: Action,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<StepTarget>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
/// Most params a skill may declare.
pub const MAX_PARAMS: usize = 32;
/// Longest skill name, in chars.
pub const MAX_NAME_CHARS: usize = 100;
/// Longest skill or param description, in chars.
pub const MAX_DESCRIPTION_CHARS: usize = 1000;
/// Longest step intent, in chars (after binding).
pub const MAX_INTENT_CHARS: usize = 500;
/// Longest param name, in bytes.
pub const MAX_PARAM_NAME: usize = 64;
/// Largest recorded shot side.
pub const MAX_SHOT_SIDE: u32 = 8192;

/// Parse and validate a skill.
pub fn parse(yaml: &str) -> Result<Skill, SkillError> {
    crate::prescan::check(yaml)?;
    let skill: Skill = serde_norway::from_str(yaml).map_err(|e| SkillError::Yaml(e.to_string()))?;
    skill.validate()?;
    Ok(skill)
}

pub fn to_yaml(skill: &Skill) -> Result<String, SkillError> {
    serde_norway::to_string(skill).map_err(|e| SkillError::Yaml(e.to_string()))
}

/// Read, parse and validate a skill file (at most 2 MiB).
pub fn load(path: &Path) -> Result<Skill, SkillError> {
    use std::io::Read;
    let io = |e: std::io::Error| SkillError::Io(format!("{}: {e}", path.display()));
    let too_big =
        || SkillError::Invalid(format!("{}: skill file larger than 2 MiB", path.display()));
    let f = std::fs::File::open(path).map_err(io)?;
    if f.metadata().map_err(io)?.len() > crate::MAX_YAML_BYTES as u64 {
        return Err(too_big());
    }
    // Bounded read: the file may grow between the metadata check and here.
    let mut bytes = Vec::new();
    f.take(crate::MAX_YAML_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() > crate::MAX_YAML_BYTES {
        return Err(too_big());
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| SkillError::Io(format!("{}: not UTF-8", path.display())))?;
    parse(&text)
}

/// Validate and write a skill atomically: write a uniquely named temp file
/// next to `path` (created with `create_new`, so nothing existing is
/// followed or clobbered), sync it, then rename it over `path`.
pub fn save(skill: &Skill, path: &Path) -> Result<(), SkillError> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    skill.validate()?;
    let yaml = to_yaml(skill)?;
    let io = |e: std::io::Error| SkillError::Io(format!("{}: {e}", path.display()));
    let file_name = path
        .file_name()
        .ok_or_else(|| SkillError::Io(format!("{}: not a file path", path.display())))?
        .to_string_lossy()
        .into_owned();
    let (tmp, mut f) = {
        let mut attempt = 0;
        loop {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let tmp = path.with_file_name(format!(
                ".{file_name}.{}-{nanos}-{}.tmp",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            // Skills can hold typed secrets: owner-only from the start.
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
            match opts.open(&tmp) {
                Ok(f) => break (tmp, f),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt < 8 => {
                    attempt += 1;
                }
                Err(e) => return Err(io(e)),
            }
        }
    };
    let result = f
        .write_all(yaml.as_bytes())
        .and_then(|_| f.sync_all())
        .and_then(|_| {
            drop(f);
            std::fs::rename(&tmp, path)
        });
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(io)
}

fn is_param_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_PARAM_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn validate_target(t: &StepTarget) -> Result<(), String> {
    let g = crate::decode_template(&t.template).map_err(|e| e.to_string())?;
    if t.anchor[0] >= g.w() || t.anchor[1] >= g.h() {
        return Err(format!(
            "anchor {:?} is outside the {}x{} template",
            t.anchor,
            g.w(),
            g.h()
        ));
    }
    let [sw, sh] = t.shot_size;
    if !(1..=MAX_SHOT_SIDE).contains(&sw) || !(1..=MAX_SHOT_SIDE).contains(&sh) {
        return Err(format!("shot_size {:?} must be 1..=8192", t.shot_size));
    }
    let [fx, fy] = t.fallback_point;
    if fx < 0 || fy < 0 || fx as u32 >= sw || fy as u32 >= sh {
        return Err(format!(
            "fallback_point {:?} is outside shot_size {:?}",
            t.fallback_point, t.shot_size
        ));
    }
    Ok(())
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

/// Whether any target of `a` is an accessibility element (skills replay
/// points only).
fn has_element_target(a: &Action) -> bool {
    let el = |t: &Target| matches!(t, Target::Element(_));
    match a {
        Action::Click { target, .. } => el(target),
        Action::Scroll { target, .. } => target.as_ref().is_some_and(el),
        Action::Drag { from, to } => el(from) || el(to),
        _ => false,
    }
}

/// Caps that apply to a concrete (bound) step: intent length and action.
fn check_concrete_step(i: usize, step: &Step) -> Result<(), SkillError> {
    let bad = |m: String| Err(SkillError::Invalid(format!("step {}: {m}", i + 1)));
    if step.intent.chars().count() > MAX_INTENT_CHARS {
        return bad(format!("intent longer than {MAX_INTENT_CHARS} chars"));
    }
    if let Err(e) = step.action.validate() {
        return bad(e.to_string());
    }
    if has_element_target(&step.action) {
        return bad("element targets are not supported in skills; use a point".into());
    }
    if let Some(t) = &step.target {
        if let Err(m) = validate_target(t) {
            return bad(format!("target: {m}"));
        }
    }
    Ok(())
}

impl Skill {
    /// Checks independent of templating: version, name, description, params,
    /// step count.
    fn validate_header(&self) -> Result<(), SkillError> {
        let bad = |m: String| Err(SkillError::Invalid(m));
        if self.version != 1 {
            return bad(format!("unsupported skill version {}", self.version));
        }
        if self.name.trim().is_empty() {
            return bad("skill name is empty".into());
        }
        if self.name.chars().count() > MAX_NAME_CHARS {
            return bad(format!("skill name longer than {MAX_NAME_CHARS} chars"));
        }
        if self.description.chars().count() > MAX_DESCRIPTION_CHARS {
            return bad(format!(
                "description longer than {MAX_DESCRIPTION_CHARS} chars"
            ));
        }
        if self.params.len() > MAX_PARAMS {
            return bad(format!("more than {MAX_PARAMS} params"));
        }
        for (name, spec) in &self.params {
            if !is_param_name(name) {
                return bad(format!("bad param name {name:?} (use [a-z0-9_]{{1,64}})"));
            }
            if spec.description.chars().count() > MAX_DESCRIPTION_CHARS {
                return bad(format!("param `{name}`: description too long"));
            }
            if spec
                .default
                .as_ref()
                .is_some_and(|d| d.chars().count() > glide_core::MAX_TYPE_CHARS)
            {
                return bad(format!("param `{name}`: default too long"));
            }
        }
        if self.steps.is_empty() {
            return bad("skill has no steps".into());
        }
        if self.steps.len() > MAX_STEPS {
            return bad(format!("skill has more than {MAX_STEPS} steps"));
        }
        Ok(())
    }

    /// Full check of a skill *template* (as loaded from a file): the header
    /// caps, every `{{x}}` well-formed and declared, every target sane, and
    /// every step valid once defaults are bound (params without a default
    /// keep their placeholder text for this check).
    pub fn validate(&self) -> Result<(), SkillError> {
        self.validate_header()?;
        for (i, step) in self.steps.iter().enumerate() {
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
            check_concrete_step(i, &bound)?;
        }
        Ok(())
    }

    /// Check of a *bound* skill (the output of [`Skill::bind`]): the same caps
    /// as [`Skill::validate`], but strings are taken literally — no template
    /// syntax is parsed, so substituted values may contain `{{`.
    pub fn validate_bound(&self) -> Result<(), SkillError> {
        self.validate_header()?;
        if !self.params.is_empty() {
            return Err(SkillError::Invalid(
                "a bound skill has no params".to_string(),
            ));
        }
        for (i, step) in self.steps.iter().enumerate() {
            check_concrete_step(i, step)?;
        }
        Ok(())
    }

    /// Substitute params (args, else defaults) into intents and `type` text.
    ///
    /// The result is a concrete skill: `params` is empty, values are inserted
    /// verbatim, and it has been checked with [`Skill::validate_bound`] (use
    /// that, not `validate`, to re-check it).
    pub fn bind(&self, args: &BTreeMap<String, String>) -> Result<Skill, SkillError> {
        self.validate()?;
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
            params: BTreeMap::new(),
            ..self.clone()
        };
        bound.validate_bound()?;
        Ok(bound)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_core::{ElementRef, Key, MouseButton, Point};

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

    fn tiny_template() -> String {
        let px = (0..16 * 12).map(|i| (i * 37 % 251) as u8).collect();
        crate::encode_template(&crate::Gray::new(16, 12, px).unwrap())
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "glide-skills-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn invalid(r: Result<Skill, SkillError>) -> bool {
        matches!(r, Err(SkillError::Invalid(_)))
    }

    fn step(intent: &str, action: Action) -> Step {
        Step {
            intent: intent.into(),
            action,
            target: None,
        }
    }

    #[test]
    fn element_targets_are_rejected() {
        let mut s = rich_skill();
        s.steps[0].action = Action::Click {
            target: Target::Element(ElementRef {
                role: "button".into(),
                name: "Send".into(),
                path: vec![],
            }),
            button: MouseButton::Left,
            count: 1,
        };
        s.steps[0].target = None;
        let e = s.validate().unwrap_err().to_string();
        assert!(e.contains("element targets"), "{e}");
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
                        template: tiny_template(),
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

    #[cfg(unix)]
    #[test]
    fn saved_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "glide-skills-mode-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("secret.yaml");
        save(&rich_skill(), &path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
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

    // ---- Fix round 1 ----

    #[test]
    fn parse_rejects_deep_nesting_fast() {
        let start = std::time::Instant::now();
        let deep = format!("name: {}", "[".repeat(200_000));
        assert!(invalid(parse(&deep)));
        let mut block = String::new();
        for i in 0..1500 {
            block.push_str(&" ".repeat(i));
            block.push_str("a:\n");
        }
        assert!(invalid(parse(&block)));
        assert!(start.elapsed() < std::time::Duration::from_millis(100));
    }

    #[test]
    fn parse_rejects_oversize_and_anchors() {
        let big = format!("{EXAMPLE}#{}\n", "a".repeat(crate::MAX_YAML_BYTES));
        assert!(invalid(parse(&big)));
        let aliased = EXAMPLE.replace(
            "action: { type: wait, ms: 500 }",
            "action: &w { type: wait, ms: 500 }",
        );
        assert!(invalid(parse(&aliased)));
    }

    #[test]
    fn load_rejects_oversize_file() {
        let dir = temp_dir("big");
        let path = dir.join("big.yaml");
        let mut text = EXAMPLE.to_string();
        text.push('#');
        text.push_str(&"a".repeat(crate::MAX_YAML_BYTES));
        std::fs::write(&path, text).unwrap();
        assert!(matches!(load(&path), Err(SkillError::Invalid(_))));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tricky_strings_round_trip() {
        let mut s = rich_skill();
        let texts = [
            "*bold*",
            "&amp; x",
            "a & b",
            "* item",
            "& x",
            "multi\nline\n- *x\n  &y: *z",
            "it's \"quoted\" *x",
            "[a, *b] {c: &d}",
            "# not a comment *a",
            "key: *value",
            "- *a",
            "  leading spaces *a",
            "trailing newline\n",
        ];
        s.steps = texts
            .iter()
            .map(|t| {
                step(
                    &format!("Type {t}"),
                    Action::Type {
                        text: t.to_string(),
                    },
                )
            })
            .collect();
        s.params.clear();
        let yaml = to_yaml(&s).unwrap();
        assert_eq!(parse(&yaml).unwrap(), s, "{yaml}");
    }

    #[test]
    fn bind_takes_values_verbatim() {
        let bound = rich_skill()
            .bind(&args(&[("who", "{{ghost}}"), ("greeting", "{{")]))
            .unwrap();
        assert_eq!(
            bound.steps[1].action,
            Action::Type {
                text: "{{, {{ghost}}!".into()
            }
        );
        assert_eq!(bound.steps[1].intent, "Type a greeting for {{ghost}}");
    }

    #[test]
    fn bind_caps_apply_to_substituted_text() {
        let long = "x".repeat(4990);
        let err = rich_skill()
            .bind(&args(&[("who", long.as_str())]))
            .unwrap_err();
        assert!(matches!(err, SkillError::Invalid(_)), "{err:?}");
        // Intent cap (500) applies after substitution too.
        let mut s = rich_skill();
        s.steps[1].action = Action::Type { text: "hi".into() };
        let err = s
            .bind(&args(&[("who", "y".repeat(490).as_str())]))
            .unwrap_err();
        assert!(matches!(err, SkillError::Invalid(_)), "{err:?}");
    }

    fn with_target(f: impl FnOnce(&mut StepTarget)) -> Skill {
        let mut s = rich_skill();
        f(s.steps[0].target.as_mut().unwrap());
        s
    }

    #[test]
    fn step_target_is_validated() {
        assert!(rich_skill().validate().is_ok());
        let cases: Vec<(&str, Skill)> = vec![
            (
                "long template",
                with_target(|t| t.template = "A".repeat(16 * 1024 + 4)),
            ),
            (
                "garbage template",
                with_target(|t| t.template = "!!!".into()),
            ),
            (
                "oversized template",
                with_target(|t| {
                    let g = crate::Gray::new(65, 2, vec![9; 130]).unwrap();
                    t.template = crate::encode_template(&g);
                }),
            ),
            ("anchor x outside", with_target(|t| t.anchor = [16, 0])),
            ("anchor y outside", with_target(|t| t.anchor = [0, 12])),
            ("shot w zero", with_target(|t| t.shot_size = [0, 720])),
            ("shot h huge", with_target(|t| t.shot_size = [1280, 8193])),
            (
                "fallback negative",
                with_target(|t| t.fallback_point = [-1, 5]),
            ),
            (
                "fallback x outside",
                with_target(|t| t.fallback_point = [1280, 5]),
            ),
            (
                "fallback y outside",
                with_target(|t| t.fallback_point = [5, 720]),
            ),
        ];
        for (what, s) in cases {
            assert!(
                matches!(s.validate(), Err(SkillError::Invalid(_))),
                "{what}"
            );
        }
        assert!(with_target(|t| t.shot_size = [8192, 8192])
            .validate()
            .is_ok());
    }

    #[test]
    fn caps_on_sizes_and_counts() {
        let mut s = rich_skill();
        s.name = "n".repeat(101);
        assert!(invalid(s.validate().map(|_| s.clone())));
        let mut s = rich_skill();
        s.description = "d".repeat(1001);
        assert!(invalid(s.validate().map(|_| s.clone())));
        let mut s = rich_skill();
        s.steps[2].intent = "i".repeat(501);
        assert!(invalid(s.validate().map(|_| s.clone())));
        let mut s = rich_skill();
        for i in 0..31 {
            s.params.insert(
                format!("p{i}"),
                ParamSpec {
                    description: String::new(),
                    default: Some("v".into()),
                },
            );
        }
        assert_eq!(s.params.len(), 33);
        assert!(invalid(s.validate().map(|_| s.clone())));
        let mut s = rich_skill();
        s.params.insert(
            "Bad-Name".into(),
            ParamSpec {
                description: String::new(),
                default: None,
            },
        );
        assert!(invalid(s.validate().map(|_| s.clone())));
        let mut s = rich_skill();
        s.name = "n".repeat(100);
        s.description = "d".repeat(1000);
        s.steps[2].intent = "i".repeat(500);
        assert!(s.validate().is_ok());
    }

    #[test]
    fn unknown_fields_are_rejected() {
        for (from, to) in [
            ("version: 1\n", "version: 1\nextra: 1\n"),
            (
                "  - intent: \"Wait for the new document\"\n",
                "  - intent: \"Wait for the new document\"\n    bogus: 1\n",
            ),
            (
                "{ description: \"Note title\", default: \"Untitled\" }",
                "{ description: \"Note title\", default: \"Untitled\", x: 1 }",
            ),
        ] {
            let yaml = EXAMPLE.replace(from, to);
            assert_ne!(yaml, EXAMPLE);
            assert!(matches!(parse(&yaml), Err(SkillError::Yaml(_))), "{to}");
        }
        let s = rich_skill();
        let yaml = to_yaml(&s)
            .unwrap()
            .replace("  shot_size:", "  extra: 1\n    shot_size:");
        assert!(yaml.contains("extra"), "{yaml}");
        assert!(matches!(parse(&yaml), Err(SkillError::Yaml(_))), "{yaml}");
    }

    #[test]
    fn save_does_not_touch_a_stale_tmp_file() {
        let dir = temp_dir("stale");
        let path = dir.join("greet.yaml");
        let stale = dir.join("greet.yaml.tmp");
        std::fs::write(&stale, "stale").unwrap();
        save(&rich_skill(), &path).unwrap();
        assert_eq!(std::fs::read_to_string(&stale).unwrap(), "stale");
        assert_eq!(load(&path).unwrap(), rich_skill());
        let count = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(count, 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
