//! Finding skill files and filling in their parameters.
use glide_safety::sanitize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// A parameter of a skill, for the form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamField {
    pub name: String,
    pub description: String,
    pub default: Option<String>,
}

/// One skill file found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillEntry {
    pub path: PathBuf,
    /// The skill's name (or the file name if it can't be loaded).
    pub name: String,
    pub description: String,
    pub params: Vec<ParamField>,
    pub steps: usize,
    /// Why the file can't be used, if it can't.
    pub error: Option<String>,
}

fn is_skill_file(p: &Path) -> bool {
    p.is_file()
        && p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("yaml") || e.eq_ignore_ascii_case("yml"))
}

fn entry(path: PathBuf) -> SkillEntry {
    let file_name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    match glide_skills::load(&path) {
        Ok(skill) => SkillEntry {
            name: sanitize(&skill.name, 100),
            description: sanitize(&skill.description, 500),
            params: skill
                .params
                .iter()
                .map(|(name, spec)| ParamField {
                    name: sanitize(name, 100),
                    description: sanitize(&spec.description, 300),
                    default: spec.default.clone(),
                })
                .collect(),
            steps: skill.steps.len(),
            error: None,
            path,
        },
        Err(e) => SkillEntry {
            name: sanitize(&file_name, 100),
            description: String::new(),
            params: Vec::new(),
            steps: 0,
            error: Some(sanitize(&e.to_string(), 300)),
            path,
        },
    }
}

/// The `*.yaml` / `*.yml` files directly in each directory, in directory
/// order, sorted by file name within one; missing directories are skipped and
/// a file reached twice is listed once. Unusable files are listed with an error.
pub fn discover(dirs: &[PathBuf]) -> Vec<SkillEntry> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| is_skill_file(p))
            .collect();
        files.sort();
        for f in files {
            let key = std::fs::canonicalize(&f).unwrap_or_else(|_| f.clone());
            if seen.insert(key) {
                out.push(entry(f));
            }
        }
    }
    out
}

/// The form's starting values: each parameter's default, or empty.
pub fn initial_values(e: &SkillEntry) -> BTreeMap<String, String> {
    e.params
        .iter()
        .map(|p| (p.name.clone(), p.default.clone().unwrap_or_default()))
        .collect()
}

/// The `--param` values for a run. An empty field means "use the default";
/// a parameter with no default must be filled in.
pub fn build_args(
    e: &SkillEntry,
    values: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, String> {
    let mut args = BTreeMap::new();
    let mut missing = Vec::new();
    for p in &e.params {
        match values.get(&p.name).filter(|v| !v.is_empty()) {
            Some(v) => {
                args.insert(p.name.clone(), v.clone());
            }
            None if p.default.is_some() => {}
            None => missing.push(p.name.clone()),
        }
    }
    if missing.is_empty() {
        Ok(args)
    } else {
        Err(format!("please fill in: {}", missing.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SKILL: &str = "version: 1\nname: note\ndescription: write a note\nparams:\n  title:\n    description: the title\n  body:\n    description: the text\n    default: hello\nsteps:\n  - intent: type the title\n    action: { type: type, text: \"{{title}} {{body}}\" }\n";

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("glide-gui-skills-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn discovers_sorted_dedups_and_reports_bad_files() {
        let a = tmp("a");
        let b = tmp("b");
        std::fs::write(a.join("z.yaml"), SKILL).unwrap();
        std::fs::write(a.join("b.yml"), SKILL).unwrap();
        std::fs::write(a.join("broken.yaml"), "not: [a skill").unwrap();
        std::fs::write(a.join("readme.txt"), "x").unwrap();
        std::fs::create_dir(a.join("dir.yaml")).unwrap();
        std::fs::write(b.join("c.yaml"), SKILL).unwrap();
        let missing = a.join("nope");
        let found = discover(&[a.clone(), missing, b.clone(), a.clone()]);
        let names: Vec<_> = found
            .iter()
            .map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["b.yml", "broken.yaml", "z.yaml", "c.yaml"]);
        assert!(found[1].error.is_some());
        let ok = &found[0];
        assert_eq!(ok.error, None);
        assert_eq!(ok.name, "note");
        assert_eq!(ok.steps, 1);
        assert_eq!(ok.params.len(), 2);
        std::fs::remove_dir_all(&a).unwrap();
        std::fs::remove_dir_all(&b).unwrap();
    }

    #[test]
    fn args_use_defaults_and_require_the_rest() {
        let d = tmp("args");
        let p = d.join("note.yaml");
        std::fs::write(&p, SKILL).unwrap();
        let e = discover(std::slice::from_ref(&d)).remove(0);
        let mut v = initial_values(&e);
        assert_eq!(v["body"], "hello");
        assert_eq!(v["title"], "");
        assert_eq!(build_args(&e, &v).unwrap_err(), "please fill in: title");
        v.insert("title".into(), "Hi".into());
        v.insert("body".into(), String::new());
        let args = build_args(&e, &v).unwrap();
        assert_eq!(args.len(), 1, "empty body falls back to the default");
        let skill = glide_skills::load(&p).unwrap().bind(&args).unwrap();
        assert!(format!("{:?}", skill.steps[0].action).contains("Hi hello"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
