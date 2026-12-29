//! Glide's desktop app (`glide gui`): do a task and watch it step by step,
//! confirm risky steps in a dialog, replay skills, edit settings.
//!
//! The binary supplies a [`Host`] (config, backends, model, audit log); this
//! crate owns the UI, the run threads and the in-app [`GuiConfirmer`].
mod app;
pub mod confirm;
pub mod guard;
pub mod host;
mod notify;
pub mod run;
pub mod settings;
pub mod skills;
pub mod voice;

pub use app::{confirm_modal, take_modal_keys, ExitSlot, GlideApp, ALLOW_DELAY, ALLOW_RECT_ID};
pub use confirm::{ConfirmPrompt, ConfirmRequest, GuiConfirmer};
pub use host::{
    Host, KeyInput, ModelNeed, ProviderKind, RunKit, RunNeeds, Settings, SettingsUpdate,
};
pub use run::{RunEnd, RunEvent, RunState, StepView, WINDOW_NOTE};
pub use voice::VoiceSetup;

use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long closing the window waits for a run's current step to finish.
pub const EXIT_JOIN: Duration = Duration::from_secs(5);

/// Opens the window and runs until it is closed. A run still going is
/// stopped and its thread gets [`EXIT_JOIN`] to finish the current step (so
/// keys and buttons are released) before the process exits.
pub fn run(host: Arc<dyn Host>) -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Glide")
            .with_app_id("glide")
            .with_inner_size([820.0, 680.0])
            .with_min_inner_size([520.0, 420.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    let exit: ExitSlot = Arc::new(Mutex::new(Vec::new()));
    let slot = exit.clone();
    let result = eframe::run_native(
        "Glide",
        options,
        Box::new(move |cc| Ok(Box::new(GlideApp::new(&cc.egui_ctx, host, slot)))),
    )
    .map_err(|e| e.to_string());
    let threads = std::mem::take(&mut *exit.lock().unwrap_or_else(|p| p.into_inner()));
    for t in threads {
        if !guard::join_with_timeout(t, EXIT_JOIN) {
            eprintln!("glide: the run didn't stop within {EXIT_JOIN:?}; exiting anyway");
        }
    }
    result
}
