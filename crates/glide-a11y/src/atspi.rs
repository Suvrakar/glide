//! Linux backend: AT-SPI2 over D-Bus, using zbus directly.
//!
//! The `atspi` crate is built on zbus 5 while ashpd (Wayland portal) already
//! brings zbus 6, so this talks to the few AT-SPI interfaces it needs itself.
//! It runs on a [`crate::ThreadedProvider`] thread and drives zbus with
//! `zbus::block_on`, never inside another async runtime.
use crate::{cap_text, A11yError, Backend, Element, ElementTree, MAX_TEXT_CHARS};
use glide_core::Rect;
use std::time::{Duration, Instant};
use zbus::{Connection, OwnedObjectPath};

/// An accessible object: (bus name, object path).
type Ref = (String, OwnedObjectPath);

const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const COMPONENT: &str = "org.a11y.atspi.Component";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const REGISTRY: &str = "org.a11y.atspi.Registry";
const ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
/// `ATSPI_COORD_TYPE_SCREEN`.
const COORD_SCREEN: u32 = 0;

const CALL_TIMEOUT: Duration = Duration::from_millis(500);
const DEADLINE: Duration = Duration::from_secs(2);
const MAX_NODES: usize = 4000;
const MAX_DEPTH: usize = 64;
const MAX_APPS: usize = 200;
const MAX_WINDOWS_PER_APP: usize = 50;
/// Children read per node (huge lists and tables are cut).
const MAX_CHILDREN: usize = 500;

const ROLE_TEXT: u32 = 61;
const ROLE_TABLE_CELL: u32 = 56;

/// AT-SPI role name for the roles Glide treats as interactive.
pub(crate) fn role_name(role: u32) -> Option<&'static str> {
    Some(match role {
        7 => "check box",
        8 => "check menu item",
        11 => "combo box",
        32 => "list item",
        33 => "menu",
        35 => "menu item",
        37 => "page tab",
        40 => "password text",
        43 => "push button",
        44 => "radio button",
        45 => "radio menu item",
        51 => "slider",
        52 => "spin button",
        56 => "table cell",
        59 => "tearoff menu item",
        61 => "text",
        62 => "toggle button",
        79 => "entry",
        88 => "link",
        91 => "tree item",
        129 => "push button menu",
        _ => return None,
    })
}

/// AT-SPI state set (the two 32-bit words `GetState` returns).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct StateSet(u64);

impl StateSet {
    pub(crate) fn from_words(words: &[u32]) -> StateSet {
        let lo = words.first().copied().unwrap_or(0) as u64;
        let hi = words.get(1).copied().unwrap_or(0) as u64;
        StateSet(lo | (hi << 32))
    }
    fn bit(&self, n: u32) -> bool {
        self.0 & (1u64 << n) != 0
    }
    pub(crate) fn active(&self) -> bool {
        self.bit(1)
    }
    pub(crate) fn enabled(&self) -> bool {
        self.bit(8)
    }
    pub(crate) fn focusable(&self) -> bool {
        self.bit(11)
    }
    pub(crate) fn focused(&self) -> bool {
        self.bit(12)
    }
    pub(crate) fn sensitive(&self) -> bool {
        self.bit(24)
    }
    pub(crate) fn showing(&self) -> bool {
        self.bit(25)
    }
    pub(crate) fn visible(&self) -> bool {
        self.bit(30)
    }
    pub(crate) fn manages_descendants(&self) -> bool {
        self.bit(31)
    }
}

/// Whether to report an element: an interactive role (plain text and table
/// cells only when focusable), or any focusable element with a name. It must
/// be showing and visible.
pub(crate) fn keep(role: u32, states: &StateSet, name: &str) -> bool {
    if !states.showing() || !states.visible() {
        return false;
    }
    match role_name(role) {
        Some(_) if role == ROLE_TEXT || role == ROLE_TABLE_CELL => states.focusable(),
        Some(_) => true,
        None => states.focusable() && !name.trim().is_empty(),
    }
}

/// `GetExtents` result → bounds; rejects empty or negative sizes.
pub(crate) fn rect_from_extents((x, y, w, h): (i32, i32, i32, i32)) -> Option<Rect> {
    if w <= 0 || h <= 0 {
        return None;
    }
    Some(Rect {
        x,
        y,
        w: w as u32,
        h: h as u32,
    })
}

fn unavailable(e: zbus::Error) -> A11yError {
    A11yError::Unavailable(format!("AT-SPI: {e}"))
}

fn backend(e: zbus::Error) -> A11yError {
    A11yError::Backend(format!("AT-SPI: {e}"))
}

pub(crate) struct AtspiBackend {
    conn: Connection,
}

impl AtspiBackend {
    /// Connects to the accessibility bus (address from `org.a11y.Bus`).
    pub(crate) fn connect() -> Result<AtspiBackend, A11yError> {
        zbus::block_on(async {
            let session = zbus::connection::Builder::session()
                .method_timeout(CALL_TIMEOUT)
                .build()
                .await
                .map_err(unavailable)?;
            let reply = session
                .call_method(
                    Some("org.a11y.Bus"),
                    "/org/a11y/bus",
                    Some("org.a11y.Bus"),
                    "GetAddress",
                    &(),
                )
                .await
                .map_err(unavailable)?;
            let address: String = reply.body().deserialize().map_err(unavailable)?;
            let conn = zbus::connection::Builder::address(address.as_str())
                .method_timeout(CALL_TIMEOUT)
                .build()
                .await
                .map_err(unavailable)?;
            Ok(AtspiBackend { conn })
        })
    }

    async fn call<B, R>(&self, node: &Ref, iface: &str, method: &str, body: &B) -> zbus::Result<R>
    where
        B: serde::Serialize + zbus::DynamicType,
        R: for<'d> serde::Deserialize<'d> + zbus::Type,
    {
        let reply = self
            .conn
            .call_method(
                Some(node.0.as_str()),
                node.1.as_str(),
                Some(iface),
                method,
                body,
            )
            .await?;
        reply.body().deserialize()
    }

    async fn children(&self, node: &Ref) -> zbus::Result<Vec<Ref>> {
        let mut c: Vec<Ref> = self.call(node, ACCESSIBLE, "GetChildren", &()).await?;
        c.truncate(MAX_CHILDREN);
        Ok(c)
    }

    async fn states(&self, node: &Ref) -> zbus::Result<StateSet> {
        let words: Vec<u32> = self.call(node, ACCESSIBLE, "GetState", &()).await?;
        Ok(StateSet::from_words(&words))
    }

    async fn role(&self, node: &Ref) -> zbus::Result<u32> {
        self.call(node, ACCESSIBLE, "GetRole", &()).await
    }

    async fn role_name_of(&self, node: &Ref) -> zbus::Result<String> {
        self.call(node, ACCESSIBLE, "GetRoleName", &()).await
    }

    async fn name(&self, node: &Ref) -> zbus::Result<String> {
        let reply = self
            .conn
            .call_method(
                Some(node.0.as_str()),
                node.1.as_str(),
                Some(PROPERTIES),
                "Get",
                &(ACCESSIBLE, "Name"),
            )
            .await?;
        let body = reply.body();
        let v: zbus::Variant<'_> = body.deserialize()?;
        String::try_from(&v).map(|n| cap_text(n, MAX_TEXT_CHARS))
    }

    async fn extents(&self, node: &Ref) -> zbus::Result<(i32, i32, i32, i32)> {
        self.call(node, COMPONENT, "GetExtents", &(COORD_SCREEN,))
            .await
    }

    /// The first top-level window of any app that has the ACTIVE state.
    async fn active_window(&self, deadline: Instant) -> Result<(Ref, String), A11yError> {
        let late =
            || A11yError::Backend("AT-SPI: no active window found before the deadline".into());
        let root: Ref = (
            REGISTRY.to_string(),
            OwnedObjectPath::try_from(ROOT_PATH).map_err(backend)?,
        );
        let apps = self.children(&root).await.map_err(backend)?;
        for app in apps.iter().take(MAX_APPS) {
            if Instant::now() > deadline {
                return Err(late());
            }
            let Ok(windows) = self.children(app).await else {
                continue;
            };
            for w in windows.iter().take(MAX_WINDOWS_PER_APP) {
                if Instant::now() > deadline {
                    return Err(late());
                }
                if self.states(w).await.is_ok_and(|s| s.active()) {
                    let name = self.name(w).await.unwrap_or_default();
                    return Ok((w.clone(), name));
                }
            }
        }
        Err(A11yError::Backend(
            "AT-SPI: no active window (the focused app may not expose accessibility)".into(),
        ))
    }

    async fn walk(&self, max_elements: usize) -> Result<ElementTree, A11yError> {
        let deadline = Instant::now() + DEADLINE;
        let (window, app) = self.active_window(deadline).await?;
        let mut tree = ElementTree {
            app,
            ..ElementTree::default()
        };
        let mut visited = 0usize;
        let mut stack: Vec<(Ref, Vec<usize>)> = vec![(window, Vec::new())];
        while let Some((node, path)) = stack.pop() {
            if tree.elements.len() >= max_elements
                || visited >= MAX_NODES
                || Instant::now() > deadline
            {
                tree.truncated = true;
                break;
            }
            visited += 1;
            let Ok(states) = self.states(&node).await else {
                continue;
            };
            let is_window = path.is_empty();
            if !is_window {
                if !states.showing() {
                    continue;
                }
                self.consider(&node, &path, states, &mut tree).await;
            }
            if states.manages_descendants() {
                continue;
            }
            if path.len() >= MAX_DEPTH {
                tree.truncated = true;
                continue;
            }
            if Instant::now() > deadline {
                tree.truncated = true;
                break;
            }
            let children = self.children(&node).await.unwrap_or_default();
            for (i, child) in children.into_iter().enumerate().rev() {
                let mut p = path.clone();
                p.push(i);
                stack.push((child, p));
            }
        }
        Ok(tree)
    }

    /// Adds `node` to the tree if it is an element worth reporting.
    async fn consider(&self, node: &Ref, path: &[usize], states: StateSet, tree: &mut ElementTree) {
        let role = self.role(node).await.unwrap_or(0);
        if role_name(role).is_none() && !states.focusable() {
            return;
        }
        let name = self.name(node).await.unwrap_or_default();
        if !keep(role, &states, &name) {
            return;
        }
        let Some(bounds) = self.extents(node).await.ok().and_then(rect_from_extents) else {
            return;
        };
        let role = match role_name(role) {
            Some(r) => r.to_string(),
            None => self
                .role_name_of(node)
                .await
                .map(|r| cap_text(r, MAX_TEXT_CHARS))
                .unwrap_or_else(|_| "unknown".into()),
        };
        tree.elements.push(Element {
            role,
            name,
            bounds,
            path: path.to_vec(),
            focusable: states.focusable(),
            enabled: states.enabled() && states.sensitive(),
            focused: states.focused(),
        });
    }
}

impl Backend for AtspiBackend {
    fn snapshot(&mut self, max_elements: usize) -> Result<ElementTree, A11yError> {
        zbus::block_on(self.walk(max_elements))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn states(bits: &[u32]) -> StateSet {
        let mut words = [0u32; 2];
        for b in bits {
            words[(*b / 32) as usize] |= 1 << (b % 32);
        }
        StateSet::from_words(&words)
    }

    const SHOWN: [u32; 2] = [25, 30];

    #[test]
    fn state_bits_follow_atspi_numbering() {
        let s = states(&[1, 8, 11, 12, 24, 25, 30, 31]);
        assert!(s.active() && s.enabled() && s.focusable() && s.focused());
        assert!(s.sensitive() && s.showing() && s.visible() && s.manages_descendants());
        let none = StateSet::from_words(&[]);
        assert!(!none.active() && !none.showing());
        // Bits in the second word are kept, not mistaken for the first.
        let high = StateSet::from_words(&[0, 1]);
        assert!(!high.active() && high.bit(32));
    }

    #[test]
    fn interactive_roles_are_named() {
        assert_eq!(role_name(43), Some("push button"));
        assert_eq!(role_name(79), Some("entry"));
        assert_eq!(role_name(88), Some("link"));
        assert_eq!(role_name(29), None); // label
        assert_eq!(role_name(39), None); // panel
    }

    #[test]
    fn keep_needs_showing_and_visible() {
        assert!(keep(43, &states(&SHOWN), ""));
        assert!(!keep(43, &states(&[25]), "OK"));
        assert!(!keep(43, &states(&[30]), "OK"));
    }

    #[test]
    fn keep_text_and_cells_only_when_focusable() {
        assert!(!keep(ROLE_TEXT, &states(&SHOWN), "Body"));
        assert!(keep(ROLE_TEXT, &states(&[25, 30, 11]), "Body"));
        assert!(!keep(ROLE_TABLE_CELL, &states(&SHOWN), "A1"));
    }

    #[test]
    fn keep_named_focusable_unknown_roles() {
        assert!(keep(39, &states(&[25, 30, 11]), "Sidebar"));
        assert!(!keep(39, &states(&[25, 30, 11]), "  "));
        assert!(!keep(39, &states(&SHOWN), "Sidebar"));
    }

    #[test]
    fn extents_reject_empty_rects() {
        assert_eq!(
            rect_from_extents((10, 20, 30, 40)),
            Some(Rect {
                x: 10,
                y: 20,
                w: 30,
                h: 40
            })
        );
        assert_eq!(rect_from_extents((0, 0, 0, 10)), None);
        assert_eq!(rect_from_extents((0, 0, 10, -1)), None);
    }

    /// Reads the real accessibility tree (read-only). Needs a desktop session.
    #[test]
    #[ignore]
    fn snapshot_real_desktop() {
        let mut b = AtspiBackend::connect().expect("a11y bus");
        let t = b.snapshot(60).expect("snapshot");
        eprintln!("{}: {} elements", t.app, t.elements.len());
        for e in &t.elements {
            eprintln!("{:?}", e);
        }
    }
}
