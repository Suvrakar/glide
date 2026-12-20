//! Glide's desktop app (`glide gui`): do a task and watch it step by step,
//! confirm risky steps in a dialog, replay skills, edit settings.
//!
//! The binary supplies a [`Host`] (config, backends, model, audit log); this
//! crate owns the UI, the run threads and the in-app [`GuiConfirmer`].
mod app;
pub mod confirm;
pub mod host;
pub mod run;
pub mod settings;
pub mod skills;

pub use app::{confirm_modal, take_modal_keys, GlideApp, ALLOW_DELAY};
pub use confirm::{ConfirmPrompt, ConfirmRequest, GuiConfirmer};
pub use host::{
    Host, KeyInput, ModelNeed, ProviderKind, RunKit, RunNeeds, Settings, SettingsUpdate,
};
pub use run::{RunEnd, RunEvent, RunState, StepView, WINDOW_NOTE};

use std::sync::Arc;

/// Opens the window and runs until it is closed.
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
    eframe::run_native(
        "Glide",
        options,
        Box::new(move |cc| Ok(Box::new(GlideApp::new(&cc.egui_ctx, host)))),
    )
    .map_err(|e| e.to_string())
}
