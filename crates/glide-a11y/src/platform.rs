//! The accessibility provider for the platform Glide runs on.
use crate::A11yProvider;
#[cfg(any(target_os = "linux", windows))]
use std::time::Duration;

/// How long one snapshot may take before the provider gives up for good.
#[cfg(any(target_os = "linux", windows))]
const SNAPSHOT_TIMEOUT: Duration = Duration::from_millis(2500);

/// The platform's provider: AT-SPI on Linux. `None` where Glide has no
/// backend. Connecting happens on the provider's thread, so this never blocks;
/// if the backend can't start, its first snapshot says why and it stays off.
pub fn platform_provider() -> Option<Box<dyn A11yProvider>> {
    #[cfg(target_os = "linux")]
    {
        Some(Box::new(crate::ThreadedProvider::spawn(
            "atspi",
            SNAPSHOT_TIMEOUT,
            crate::atspi::AtspiBackend::connect,
        )))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}
