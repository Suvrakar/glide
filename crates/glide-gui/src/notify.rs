//! "Glide needs your approval" as a desktop notification (Linux,
//! freedesktop Notifications over D-Bus). Best effort: failures are ignored.
//! Only fixed text is sent, never model text.

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const SUMMARY: &str = "Glide needs your approval";
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const BODY: &str = "A risky step is waiting for you in the Glide window.";

#[cfg(target_os = "linux")]
pub fn approval_needed() {
    let _ = std::thread::Builder::new()
        .name("glide-notify".into())
        .spawn(|| {
            let _ = zbus::block_on(async {
                let conn = zbus::Connection::session().await?;
                let hints: std::collections::HashMap<&str, zbus::OwnedVariant> =
                    std::collections::HashMap::new();
                conn.call_method(
                    Some("org.freedesktop.Notifications"),
                    "/org/freedesktop/Notifications",
                    Some("org.freedesktop.Notifications"),
                    "Notify",
                    &(
                        "Glide",
                        0u32,
                        "dialog-warning",
                        SUMMARY,
                        BODY,
                        Vec::<&str>::new(),
                        hints,
                        -1i32,
                    ),
                )
                .await?;
                Ok::<(), zbus::Error>(())
            });
        });
}

#[cfg(not(target_os = "linux"))]
pub fn approval_needed() {}
