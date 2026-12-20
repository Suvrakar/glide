//! Picks the screen-capture/input backend: native (X11, Windows, macOS) or the
//! Wayland desktop portal.

use std::path::PathBuf;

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

/// Message `glide record` exits with when recording can't work here: the
/// global input hooks it needs exist on X11, Windows and macOS only.
pub const RECORD_UNSUPPORTED: &str =
    "recording needs X11, Windows or macOS; use `glide do --save` on Wayland";
/// `glide --dry-run record` is refused: there is nothing to dry-run.
pub const RECORD_NO_DRY_RUN: &str = "record performs no input; drop --dry-run";
/// Printed when recording is forced on a Wayland session with GLIDE_BACKEND=x11.
pub const RECORD_XWAYLAND_WARNING: &str =
    "glide: warning: GLIDE_BACKEND=x11 on a Wayland session: \
     only X11 (XWayland) apps are seen; input to native Wayland apps won't be captured";

/// Pure check, made before any listener or capture starts. `wayland_display`
/// is whether `WAYLAND_DISPLAY` is set (Linux only); `override_env` is
/// `GLIDE_BACKEND`. `Err(message)`: refuse. `Ok(Some(warning))`: go ahead,
/// but print the warning.
pub fn record_gate(
    dry_run: bool,
    kind: BackendKind,
    wayland_display: bool,
    override_env: Option<&str>,
) -> Result<Option<&'static str>, &'static str> {
    if dry_run {
        return Err(RECORD_NO_DRY_RUN);
    }
    if kind == BackendKind::Portal {
        return Err(RECORD_UNSUPPORTED);
    }
    if wayland_display {
        return match override_env {
            Some("x11") => Ok(Some(RECORD_XWAYLAND_WARNING)),
            _ => Err(RECORD_UNSUPPORTED),
        };
    }
    Ok(None)
}

/// What a portal session is opened for.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortalUse {
    /// `glide shot` and dry runs: screen capture only, never remote control.
    CaptureOnly,
    /// Real input (`glide click/type/...`, `glide do`): capture + remote control.
    Control,
}

/// How to open the portal for one use.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Debug, PartialEq)]
pub struct PortalPlan {
    pub mode: PortalUse,
    /// Restore token file to read and write; `None` = don't persist.
    pub token_file: Option<PathBuf>,
    /// Delete an existing token file first (the user opted out).
    pub delete_token: bool,
    /// Line printed to stderr before the desktop's dialog may appear.
    pub banner: String,
}

/// Pure planning: `remember` is `[safety] remember_portal_permission`;
/// `token_path` is where the restore token lives (`None`: no home directory).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn portal_plan(use_: PortalUse, remember: bool, token_path: Option<PathBuf>) -> PortalPlan {
    match use_ {
        PortalUse::CaptureOnly => PortalPlan {
            mode: use_,
            token_file: None,
            delete_token: false,
            banner: "glide: Wayland portal — screen capture only (approve the screen-share dialog)"
                .into(),
        },
        PortalUse::Control => {
            let delete_token = !remember && token_path.is_some();
            let token_file = token_path.filter(|_| remember);
            let banner = match &token_file {
                Some(p) => format!(
                    "glide: Wayland portal — screen capture + remote control (approve once; permission is remembered until you delete {})",
                    p.display()
                ),
                None => "glide: Wayland portal — screen capture + remote control (approve the dialog; permission is not remembered)".into(),
            };
            PortalPlan {
                mode: use_,
                token_file,
                delete_token,
                banner,
            }
        }
    }
}

/// Where the portal restore token lives:
/// `$XDG_DATA_HOME/glide/portal-restore-token` (`~/.local/share/glide/...`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn portal_token_path() -> Option<PathBuf> {
    crate::config::dirs().map(|d| d.data_dir().join("portal-restore-token"))
}

#[cfg(target_os = "linux")]
fn open_portal_pair(
    use_: PortalUse,
    remember: bool,
) -> Result<(Box<dyn Capturer>, Box<dyn InputDriver>)> {
    use anyhow::Context;
    use glide_portal::SessionMode;
    let plan = portal_plan(use_, remember, portal_token_path());
    if plan.delete_token {
        if let Some(p) = portal_token_path() {
            match std::fs::remove_file(&p) {
                Ok(()) => eprintln!("glide: deleted saved portal permission {}", p.display()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => eprintln!(
                    "glide: warning: could not delete saved portal permission {}: {e}",
                    p.display()
                ),
            }
        }
    }
    eprintln!("{}", plan.banner);
    let mode = match plan.mode {
        PortalUse::CaptureOnly => SessionMode::CaptureOnly,
        PortalUse::Control => SessionMode::Control,
    };
    let (cap, drv) =
        glide_portal::open_portal(mode, plan.token_file).context("opening the desktop portal")?;
    Ok((Box::new(cap), Box::new(drv)))
}

/// Opens both halves (capture + input) for real input. On the portal this is
/// a remote-control session; `remember_portal_permission` decides whether the
/// approval is saved.
pub fn open_backend(
    kind: BackendKind,
    remember_portal_permission: bool,
) -> Result<(Box<dyn Capturer>, Box<dyn InputDriver>)> {
    #[cfg(target_os = "linux")]
    if kind == BackendKind::Portal {
        return open_portal_pair(PortalUse::Control, remember_portal_permission);
    }
    let _ = (kind, remember_portal_permission);
    Ok((Box::new(XcapCapturer), Box::new(EnigoDriver::new()?)))
}

/// Opens only the capture half (`glide shot`, dry runs). On the portal this
/// is a capture-only session that never grants or stores remote control.
pub fn open_capturer(kind: BackendKind) -> Result<Box<dyn Capturer>> {
    #[cfg(target_os = "linux")]
    if kind == BackendKind::Portal {
        return Ok(open_portal_pair(PortalUse::CaptureOnly, false)?.0);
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
    fn capture_only_commands_never_get_remote_control() {
        let tok = std::path::PathBuf::from("/home/u/.local/share/glide/portal-restore-token");
        for remember in [true, false] {
            let p = portal_plan(PortalUse::CaptureOnly, remember, Some(tok.clone()));
            assert_eq!(p.mode, PortalUse::CaptureOnly);
            assert_eq!(p.token_file, None);
            assert!(!p.delete_token);
            assert_eq!(
                p.banner,
                "glide: Wayland portal — screen capture only (approve the screen-share dialog)"
            );
        }
    }

    #[test]
    fn control_remembers_permission_by_default() {
        let tok = std::path::PathBuf::from("/home/u/.local/share/glide/portal-restore-token");
        let p = portal_plan(PortalUse::Control, true, Some(tok.clone()));
        assert_eq!(p.mode, PortalUse::Control);
        assert_eq!(p.token_file, Some(tok));
        assert!(!p.delete_token);
        assert_eq!(
            p.banner,
            "glide: Wayland portal — screen capture + remote control (approve once; permission is remembered until you delete /home/u/.local/share/glide/portal-restore-token)"
        );
        assert!(!p.banner.contains("detected"));
    }

    #[test]
    fn control_opt_out_drops_and_deletes_token() {
        let tok = std::path::PathBuf::from("/t/portal-restore-token");
        let p = portal_plan(PortalUse::Control, false, Some(tok));
        assert_eq!(p.mode, PortalUse::Control);
        assert_eq!(p.token_file, None);
        assert!(p.delete_token);
        assert!(p.banner.contains("not remembered"), "{}", p.banner);
        // No home directory: nothing to remember or delete.
        let p = portal_plan(PortalUse::Control, true, None);
        assert_eq!((p.token_file, p.delete_token), (None, false));
        assert!(p.banner.contains("not remembered"), "{}", p.banner);
    }

    #[test]
    fn record_gate_refuses_wayland_and_dry_run() {
        assert_eq!(
            record_gate(false, Portal, true, None),
            Err("recording needs X11, Windows or macOS; use `glide do --save` on Wayland")
        );
        // GLIDE_BACKEND=portal on X11 is still the portal.
        assert_eq!(
            record_gate(false, Portal, false, Some("portal")),
            Err(RECORD_UNSUPPORTED)
        );
        // WAYLAND_DISPLAY set but XDG_SESSION_TYPE missing: still refused.
        assert_eq!(
            record_gate(false, Native, true, None),
            Err(RECORD_UNSUPPORTED)
        );
        assert_eq!(
            record_gate(false, Native, true, Some("native")),
            Err(RECORD_UNSUPPORTED)
        );
        // Forced X11 on Wayland: allowed with a warning.
        assert_eq!(
            record_gate(false, Native, true, Some("x11")),
            Ok(Some(RECORD_XWAYLAND_WARNING))
        );
        assert_eq!(record_gate(false, Native, false, None), Ok(None));
        for kind in [Native, Portal] {
            assert_eq!(
                record_gate(true, kind, false, None),
                Err("record performs no input; drop --dry-run")
            );
        }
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
