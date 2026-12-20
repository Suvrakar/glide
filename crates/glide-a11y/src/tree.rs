use glide_core::{ElementRef, Point, Rect};
use serde::Serialize;
use std::cell::Cell;
use thiserror::Error;

/// One interactive UI element of the focused window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Element {
    /// Toolkit role in lower case, e.g. "push button" (AT-SPI) or "button" (UIA).
    pub role: String,
    /// Accessible name as reported by the app (untrusted text).
    pub name: String,
    /// Bounds in screen pixels (the OS's global desktop coordinates).
    pub bounds: Rect,
    /// Child indices from the window root to this element.
    pub path: Vec<usize>,
    pub focusable: bool,
    pub enabled: bool,
    pub focused: bool,
}

/// Flattened interactive elements of the focused window, in tree order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ElementTree {
    /// Name of the focused window or app (untrusted text).
    pub app: String,
    pub elements: Vec<Element>,
    /// True when a limit (elements, nodes, depth, time) cut the walk short.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum A11yError {
    #[error("accessibility unavailable: {0}")]
    Unavailable(String),
    #[error("accessibility backend error: {0}")]
    Backend(String),
    #[error("accessibility snapshot timed out")]
    Timeout,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ResolveError {
    #[error("no matching element")]
    NotFound,
    #[error("{0} elements match; give the element's path")]
    Ambiguous(usize),
}

fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

fn role_matches(wanted: &str, actual: &str) -> bool {
    wanted.trim().is_empty() || same_name(wanted, actual)
}

impl ElementTree {
    /// Finds the element an `ElementRef` names: the element at `path` if its
    /// name matches, else the single element with that role and name.
    pub fn resolve(&self, r: &ElementRef) -> Result<&Element, ResolveError> {
        self.resolve_by(r, &|s| s.to_string())
    }

    /// Like [`ElementTree::resolve`], but a name also matches when it equals
    /// `display(element name)`, the form the model was shown (cleaned and
    /// truncated), with or without a trailing "…".
    pub fn resolve_by(
        &self,
        r: &ElementRef,
        display: &dyn Fn(&str) -> String,
    ) -> Result<&Element, ResolveError> {
        let name_ok = |e: &Element| {
            if same_name(&e.name, &r.name) {
                return true;
            }
            let shown = display(&e.name);
            same_name(&shown, &r.name)
                || shown
                    .strip_suffix('…')
                    .is_some_and(|s| same_name(s, &r.name))
        };
        if !r.path.is_empty() {
            if let Some(e) = self
                .elements
                .iter()
                .find(|e| e.path == r.path && name_ok(e))
            {
                return Ok(e);
            }
        }
        let matches: Vec<&Element> = self
            .elements
            .iter()
            .filter(|e| name_ok(e) && role_matches(&r.role, &e.role))
            .collect();
        match matches.len() {
            0 => Err(ResolveError::NotFound),
            1 => Ok(matches[0]),
            n => Err(ResolveError::Ambiguous(n)),
        }
    }

    /// Up to `max` elements whose path is a strict prefix of `e`'s path
    /// (its interactive ancestors in the tree), nearest first.
    pub fn ancestors(&self, e: &Element, max: usize) -> Vec<&Element> {
        let mut out: Vec<&Element> = self
            .elements
            .iter()
            .filter(|a| a.path.len() < e.path.len() && e.path.starts_with(&a.path))
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.path.len()));
        out.truncate(max);
        out
    }

    /// The smallest element whose bounds contain `p` (screen pixels).
    pub fn element_at(&self, p: Point) -> Option<&Element> {
        self.elements
            .iter()
            .filter(|e| e.bounds.contains(p))
            .min_by_key(|e| e.bounds.w as u64 * e.bounds.h as u64)
    }
}

/// Reads the accessibility tree of the focused window.
pub trait A11yProvider {
    /// Interactive elements of the focused window, at most `max_elements`.
    fn snapshot(&self, max_elements: usize) -> Result<ElementTree, A11yError>;
}

/// No accessibility support: every snapshot is `Unavailable`.
pub struct NullProvider;

impl A11yProvider for NullProvider {
    fn snapshot(&self, _max_elements: usize) -> Result<ElementTree, A11yError> {
        Err(A11yError::Unavailable(
            "not supported on this platform".into(),
        ))
    }
}

/// A fixed tree, for tests.
pub struct FakeProvider {
    tree: Option<ElementTree>,
    calls: Cell<u32>,
}

impl FakeProvider {
    pub fn new(tree: ElementTree) -> FakeProvider {
        FakeProvider {
            tree: Some(tree),
            calls: Cell::new(0),
        }
    }

    /// A provider whose every snapshot fails.
    pub fn failing() -> FakeProvider {
        FakeProvider {
            tree: None,
            calls: Cell::new(0),
        }
    }

    pub fn calls(&self) -> u32 {
        self.calls.get()
    }
}

impl A11yProvider for FakeProvider {
    fn snapshot(&self, max_elements: usize) -> Result<ElementTree, A11yError> {
        self.calls.set(self.calls.get() + 1);
        let mut t = self
            .tree
            .clone()
            .ok_or_else(|| A11yError::Backend("fake failure".into()))?;
        if t.elements.len() > max_elements {
            t.elements.truncate(max_elements);
            t.truncated = true;
        }
        Ok(t)
    }
}

/// Most chars kept of a name or role read from an app.
pub const MAX_TEXT_CHARS: usize = 1024;

/// `s` cut to at most `max` chars (backends use it on app-supplied text).
pub fn cap_text(s: String, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => s[..i].to_string(),
        None => s,
    }
}

/// Test helper: an enabled element with the given role, name, bounds and path.
pub fn element(role: &str, name: &str, bounds: Rect, path: &[usize]) -> Element {
    Element {
        role: role.into(),
        name: name.into(),
        bounds,
        path: path.to_vec(),
        focusable: true,
        enabled: true,
        focused: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: i32, y: i32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }

    fn tree() -> ElementTree {
        ElementTree {
            app: "Editor".into(),
            elements: vec![
                element("push button", "OK", r(10, 10, 50, 20), &[0, 1]),
                element("push button", "Cancel", r(70, 10, 50, 20), &[0, 2]),
                element("list item", "Row", r(0, 100, 300, 30), &[1, 0]),
                element("push button", "Delete", r(250, 105, 40, 20), &[1, 0, 3]),
                element("list item", "Row", r(0, 130, 300, 30), &[1, 1]),
            ],
            truncated: false,
        }
    }

    fn eref(role: &str, name: &str, path: &[usize]) -> ElementRef {
        ElementRef {
            role: role.into(),
            name: name.into(),
            path: path.to_vec(),
        }
    }

    #[test]
    fn resolves_unique_role_and_name_case_insensitively() {
        let t = tree();
        assert_eq!(
            t.resolve(&eref("Push Button", " ok ", &[])).unwrap().path,
            vec![0, 1]
        );
    }

    #[test]
    fn empty_role_matches_any_role() {
        let t = tree();
        assert_eq!(
            t.resolve(&eref("", "Cancel", &[])).unwrap().path,
            vec![0, 2]
        );
    }

    #[test]
    fn role_mismatch_is_not_found() {
        let t = tree();
        assert_eq!(
            t.resolve(&eref("check box", "OK", &[])),
            Err(ResolveError::NotFound)
        );
        assert_eq!(
            t.resolve(&eref("push button", "Nope", &[])),
            Err(ResolveError::NotFound)
        );
    }

    #[test]
    fn path_disambiguates_duplicates() {
        let t = tree();
        assert_eq!(
            t.resolve(&eref("list item", "Row", &[])),
            Err(ResolveError::Ambiguous(2))
        );
        assert_eq!(
            t.resolve(&eref("list item", "Row", &[1, 1]))
                .unwrap()
                .bounds,
            r(0, 130, 300, 30)
        );
    }

    #[test]
    fn path_with_a_different_name_does_not_win() {
        // The path points at "OK" but the model named "Cancel": the name decides,
        // because the name is what the safety policy checks.
        let t = tree();
        assert_eq!(
            t.resolve(&eref("push button", "Cancel", &[0, 1]))
                .unwrap()
                .path,
            vec![0, 2]
        );
    }

    #[test]
    fn resolves_by_the_displayed_form_of_a_name() {
        let long = format!("Export {} now", "x".repeat(80));
        let t = ElementTree {
            app: "a".into(),
            elements: vec![
                element("push button", &long, r(0, 0, 10, 10), &[0]),
                element("link", "Say \"hi\"", r(20, 0, 10, 10), &[1]),
            ],
            truncated: false,
        };
        let shown = |s: &str| {
            let mut c: String = s.replace('"', "'").chars().take(60).collect();
            if s.chars().count() > 60 {
                c.push('…');
            }
            c
        };
        let cut: String = long.chars().take(60).collect();
        for name in [format!("{cut}…"), cut.clone(), long.clone()] {
            assert_eq!(
                t.resolve_by(&eref("push button", &name, &[]), &shown)
                    .unwrap()
                    .path,
                vec![0]
            );
        }
        assert_eq!(
            t.resolve_by(&eref("link", "Say 'hi'", &[]), &shown)
                .unwrap()
                .path,
            vec![1]
        );
        // Plain resolve only takes the real name.
        assert!(t.resolve(&eref("link", "Say 'hi'", &[])).is_err());
    }

    #[test]
    fn ancestors_are_path_prefixes_nearest_first() {
        let t = ElementTree {
            app: "a".into(),
            elements: vec![
                element("menu", "Edit", r(0, 0, 100, 100), &[0]),
                element("menu item", "Delete", r(0, 0, 100, 20), &[0, 3]),
                element("push button", "", r(2, 2, 10, 10), &[0, 3, 0]),
                element("menu item", "Other", r(0, 20, 100, 20), &[0, 4]),
            ],
            truncated: false,
        };
        let icon = &t.elements[2];
        let names: Vec<&str> = t
            .ancestors(icon, 2)
            .iter()
            .map(|a| a.name.as_str())
            .collect();
        assert_eq!(names, vec!["Delete", "Edit"]);
        assert_eq!(t.ancestors(icon, 1).len(), 1);
        assert!(t.ancestors(&t.elements[0], 2).is_empty());
    }

    #[test]
    fn cap_text_counts_chars() {
        assert_eq!(cap_text("ééé".into(), 2), "éé");
        assert_eq!(cap_text("ab".into(), 5), "ab");
    }

    #[test]
    fn element_at_picks_the_innermost() {
        let t = tree();
        assert_eq!(
            t.element_at(Point { x: 260, y: 110 }).unwrap().name,
            "Delete"
        );
        assert_eq!(
            t.element_at(Point { x: 5, y: 110 }).unwrap().path,
            vec![1, 0]
        );
        assert!(t.element_at(Point { x: 500, y: 500 }).is_none());
    }

    #[test]
    fn fake_truncates_and_counts() {
        let p = FakeProvider::new(tree());
        let t = p.snapshot(2).unwrap();
        assert_eq!(t.elements.len(), 2);
        assert!(t.truncated);
        assert!(!p.snapshot(10).unwrap().truncated);
        assert_eq!(p.calls(), 2);
        assert!(FakeProvider::failing().snapshot(10).is_err());
        assert!(matches!(
            NullProvider.snapshot(10),
            Err(A11yError::Unavailable(_))
        ));
    }
}
