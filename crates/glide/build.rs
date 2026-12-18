//! Embeds a Windows application manifest declaring per-monitor (v2) DPI
//! awareness, so screen captures and mouse coordinates use physical pixels at
//! any display scaling. A no-op on other platforms.
fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        use embed_manifest::manifest::DpiAwareness;
        use embed_manifest::{embed_manifest, new_manifest};
        embed_manifest(new_manifest("Glide.Glide").dpi_awareness(DpiAwareness::PerMonitorV2Only))
            .expect("unable to embed the Windows manifest");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
