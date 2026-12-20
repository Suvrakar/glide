//! The accessibility provider for the platform Glide runs on.
use crate::A11yProvider;
#[cfg(any(target_os = "linux", windows))]
use std::time::Duration;

/// How long one snapshot may take before the provider gives up for good.
#[cfg(any(target_os = "linux", windows))]
const SNAPSHOT_TIMEOUT: Duration = Duration::from_millis(2500);

/// UI Automation control types (lower-case `ControlType` names) that Glide
/// treats as interactive. Pure, so it is tested on every OS.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn windows_interactive(control_type: &str) -> bool {
    matches!(
        control_type,
        "button"
            | "checkbox"
            | "combobox"
            | "edit"
            | "hyperlink"
            | "listitem"
            | "menuitem"
            | "radiobutton"
            | "slider"
            | "spinner"
            | "tabitem"
            | "treeitem"
            | "dataitem"
            | "splitbutton"
    )
}

/// The platform's provider: AT-SPI on Linux, UI Automation on Windows, `None`
/// elsewhere. Connecting happens on the provider's thread, so this never
/// blocks; if the backend can't start, its first snapshot says why and the
/// provider stays off.
///
/// TODO(macOS): AXUIElement. The `accessibility` crate's safe API has no
/// element position/size (that needs unsafe `AXValueGetValue`), so macOS has
/// no provider until a safe binding exists.
pub fn platform_provider() -> Option<Box<dyn A11yProvider>> {
    #[cfg(target_os = "linux")]
    {
        Some(Box::new(crate::ThreadedProvider::spawn(
            "atspi",
            SNAPSHOT_TIMEOUT,
            crate::atspi::AtspiBackend::connect,
        )))
    }
    #[cfg(windows)]
    {
        Some(Box::new(crate::ThreadedProvider::spawn(
            "uia",
            SNAPSHOT_TIMEOUT,
            crate::uia::UiaBackend::connect,
        )))
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_control_types() {
        for t in ["button", "edit", "hyperlink", "menuitem", "tabitem"] {
            assert!(windows_interactive(t), "{t}");
        }
        for t in ["pane", "group", "text", "window", "Button"] {
            assert!(!windows_interactive(t), "{t}");
        }
    }
}
