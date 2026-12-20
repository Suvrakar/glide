//! Picks the screen-capture/input backend: native (X11, Windows, macOS) or the
//! Wayland desktop portal.

use anyhow::Result;
use glide_capture::{Capturer, XcapCapturer};
use glide_input::{EnigoDriver, InputDriver};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    Native,
    Portal,
}

/// Pure selection logic. `override_env` is the value of `GLIDE_BACKEND`.
pub fn choose_backend(
    os_linux: bool,
    session_type: Option<&str>,
    override_env: Option<&str>,
) -> BackendKind {
    match override_env {
        Some("portal") => return BackendKind::Portal,
        Some("x11") | Some("native") => return BackendKind::Native,
        _ => {}
    }
    if os_linux && session_type == Some("wayland") {
        BackendKind::Portal
    } else {
        BackendKind::Native
    }
}

/// Warning for a `GLIDE_BACKEND` value [`choose_backend`] does not know (it
/// then falls back to the automatic choice). Empty counts as unset.
pub fn override_warning(override_env: Option<&str>) -> Option<String> {
    match override_env {
        None | Some("") | Some("portal") | Some("x11") | Some("native") => None,
        Some(v) => Some(format!(
            "glide: ignoring unknown GLIDE_BACKEND={v} (use x11 or portal)"
        )),
    }
}

/// Backend for this process, from the environment.
pub fn detect() -> BackendKind {
    let session = std::env::var("XDG_SESSION_TYPE").ok();
    let over = std::env::var("GLIDE_BACKEND").ok();
    if let Some(w) = override_warning(over.as_deref()) {
        eprintln!("{w}");
    }
    let kind = choose_backend(
        cfg!(target_os = "linux"),
        session.as_deref(),
        over.as_deref(),
    );
    // The portal only exists on Linux; elsewhere fall back to native.
    if cfg!(target_os = "linux") {
        kind
    } else {
        BackendKind::Native
    }
}

#[cfg(target_os = "linux")]
fn open_portal_pair() -> Result<(Box<dyn Capturer>, Box<dyn InputDriver>)> {
    use anyhow::Context;
    eprintln!(
        "glide: Wayland detected — using your desktop's screen-cast/remote-control portal (approve the dialog once; it is remembered)"
    );
    let token = crate::config::dirs().map(|d| d.data_dir().join("portal-restore-token"));
    let (cap, drv) = glide_portal::open_portal(token).context("opening the desktop portal")?;
    Ok((Box::new(cap), Box::new(drv)))
}

/// Opens both halves (capture + input).
pub fn open_backend(kind: BackendKind) -> Result<(Box<dyn Capturer>, Box<dyn InputDriver>)> {
    #[cfg(target_os = "linux")]
    if kind == BackendKind::Portal {
        return open_portal_pair();
    }
    let _ = kind;
    Ok((Box::new(XcapCapturer), Box::new(EnigoDriver::new()?)))
}

/// Opens only the capture half (no input injection set up for native).
pub fn open_capturer(kind: BackendKind) -> Result<Box<dyn Capturer>> {
    #[cfg(target_os = "linux")]
    if kind == BackendKind::Portal {
        return Ok(open_portal_pair()?.0);
    }
    let _ = kind;
    Ok(Box::new(XcapCapturer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use BackendKind::*;

    #[test]
    fn override_portal_wins() {
        assert_eq!(choose_backend(false, None, Some("portal")), Portal);
        assert_eq!(choose_backend(true, Some("x11"), Some("portal")), Portal);
    }

    #[test]
    fn override_x11_or_native_forces_native() {
        assert_eq!(choose_backend(true, Some("wayland"), Some("x11")), Native);
        assert_eq!(
            choose_backend(true, Some("wayland"), Some("native")),
            Native
        );
    }

    #[test]
    fn linux_wayland_is_portal() {
        assert_eq!(choose_backend(true, Some("wayland"), None), Portal);
    }

    #[test]
    fn everything_else_is_native() {
        assert_eq!(choose_backend(true, Some("x11"), None), Native);
        assert_eq!(choose_backend(true, None, None), Native);
        assert_eq!(choose_backend(false, Some("wayland"), None), Native);
        // An unknown override falls back to the auto choice (with a warning).
        assert_eq!(choose_backend(true, Some("wayland"), Some("bogus")), Portal);
    }

    #[test]
    fn unknown_override_warns() {
        assert_eq!(
            override_warning(Some("bogus")).as_deref(),
            Some("glide: ignoring unknown GLIDE_BACKEND=bogus (use x11 or portal)")
        );
        for ok in [None, Some(""), Some("x11"), Some("native"), Some("portal")] {
            assert_eq!(override_warning(ok), None, "{ok:?}");
        }
    }
}
