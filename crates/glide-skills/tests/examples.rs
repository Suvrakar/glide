//! Every example in `skills/examples/` loads, validates, binds with its
//! defaults, and is portable: key, type and wait steps only, no templates.
use glide_core::Action;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn examples() -> Vec<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../skills/examples");
    let mut out: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "yaml"))
        .collect();
    out.sort();
    out
}

#[test]
fn examples_load_validate_and_are_portable() {
    let files = examples();
    assert!(files.len() >= 2, "expected example skills, found {files:?}");
    for path in files {
        let skill = glide_skills::load(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        // Params without a default get a sample value.
        let args: BTreeMap<String, String> = skill
            .params
            .iter()
            .filter(|(_, spec)| spec.default.is_none())
            .map(|(k, _)| (k.clone(), "sample".to_string()))
            .collect();
        let bound = skill
            .bind(&args)
            .unwrap_or_else(|e| panic!("{}: binding: {e}", path.display()));
        bound.validate_bound().unwrap();
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        assert_eq!(
            skill.name,
            stem,
            "{}: name should match the file name",
            path.display()
        );
        for (i, step) in skill.steps.iter().enumerate() {
            assert!(
                matches!(
                    step.action,
                    Action::Key { .. } | Action::Type { .. } | Action::Wait { .. }
                ),
                "{} step {}: examples use key, type and wait only",
                path.display(),
                i + 1
            );
            assert!(step.target.is_none(), "{} step {}", path.display(), i + 1);
        }
    }
}
