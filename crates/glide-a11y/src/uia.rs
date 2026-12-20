//! Windows backend: UI Automation through the `uiautomation` crate's safe API.
//!
//! Runs on a [`crate::ThreadedProvider`] thread: `UIAutomation::new()`
//! initialises COM (multithreaded) on that thread and the COM objects never
//! leave it.
use crate::{cap_text, A11yError, Backend, Element, ElementTree, MAX_TEXT_CHARS};
use glide_core::Rect;
use std::time::{Duration, Instant};
use uiautomation::{UIAutomation, UIElement, UITreeWalker};

const DEADLINE: Duration = Duration::from_secs(2);
const MAX_NODES: usize = 4000;
const MAX_DEPTH: usize = 64;
const MAX_CHILDREN: usize = 500;

fn unavailable(e: uiautomation::Error) -> A11yError {
    A11yError::Unavailable(format!("UI Automation: {e}"))
}

fn backend(e: uiautomation::Error) -> A11yError {
    A11yError::Backend(format!("UI Automation: {e}"))
}

pub(crate) struct UiaBackend {
    automation: UIAutomation,
    walker: UITreeWalker,
}

impl UiaBackend {
    pub(crate) fn connect() -> Result<UiaBackend, A11yError> {
        let automation = UIAutomation::new().map_err(unavailable)?;
        let walker = automation.get_control_view_walker().map_err(unavailable)?;
        Ok(UiaBackend { automation, walker })
    }

    /// The top-level window that contains the focused element.
    fn top_window(&self) -> Result<UIElement, A11yError> {
        let root = self.automation.get_root_element().map_err(backend)?;
        let mut el = self.automation.get_focused_element().map_err(backend)?;
        if self
            .automation
            .compare_elements(&el, &root)
            .map_err(backend)?
        {
            return Err(A11yError::Backend(
                "UI Automation: no focused window".into(),
            ));
        }
        for _ in 0..MAX_DEPTH {
            let Ok(parent) = self.walker.get_parent(&el) else {
                break;
            };
            if self
                .automation
                .compare_elements(&parent, &root)
                .map_err(backend)?
            {
                break;
            }
            el = parent;
        }
        Ok(el)
    }

    fn children(&self, el: &UIElement) -> Vec<UIElement> {
        let mut out = Vec::new();
        let Ok(mut child) = self.walker.get_first_child(el) else {
            return out;
        };
        loop {
            let next = self.walker.get_next_sibling(&child);
            out.push(child);
            if out.len() >= MAX_CHILDREN {
                break;
            }
            match next {
                Ok(n) => child = n,
                Err(_) => break,
            }
        }
        out
    }

    fn element(&self, el: &UIElement, path: &[usize]) -> Option<Element> {
        let role = format!("{:?}", el.get_control_type().ok()?).to_lowercase();
        let name = cap_text(el.get_name().unwrap_or_default(), MAX_TEXT_CHARS);
        let focusable = el.is_keyboard_focusable().unwrap_or(false);
        if !crate::platform::windows_interactive(&role) && !(focusable && !name.trim().is_empty()) {
            return None;
        }
        let r = el.get_bounding_rectangle().ok()?;
        let w = r.get_right().checked_sub(r.get_left())?;
        let h = r.get_bottom().checked_sub(r.get_top())?;
        if w <= 0 || h <= 0 {
            return None;
        }
        Some(Element {
            role,
            name,
            bounds: Rect {
                x: r.get_left(),
                y: r.get_top(),
                w: w as u32,
                h: h as u32,
            },
            path: path.to_vec(),
            focusable,
            enabled: el.is_enabled().unwrap_or(false),
            focused: el.has_keyboard_focus().unwrap_or(false),
        })
    }
}

impl Backend for UiaBackend {
    fn snapshot(&mut self, max_elements: usize) -> Result<ElementTree, A11yError> {
        let deadline = Instant::now() + DEADLINE;
        let window = self.top_window()?;
        let mut tree = ElementTree {
            app: cap_text(window.get_name().unwrap_or_default(), MAX_TEXT_CHARS),
            ..ElementTree::default()
        };
        let mut visited = 0usize;
        let mut stack: Vec<(UIElement, Vec<usize>)> = vec![(window, Vec::new())];
        while let Some((el, path)) = stack.pop() {
            if tree.elements.len() >= max_elements
                || visited >= MAX_NODES
                || Instant::now() > deadline
            {
                tree.truncated = true;
                break;
            }
            visited += 1;
            if el.is_offscreen().unwrap_or(false) {
                continue;
            }
            if !path.is_empty() {
                if let Some(e) = self.element(&el, &path) {
                    tree.elements.push(e);
                }
            }
            if path.len() >= MAX_DEPTH {
                tree.truncated = true;
                continue;
            }
            if Instant::now() > deadline {
                tree.truncated = true;
                break;
            }
            for (i, child) in self.children(&el).into_iter().enumerate().rev() {
                let mut p = path.clone();
                p.push(i);
                stack.push((child, p));
            }
        }
        Ok(tree)
    }
}
