//! The window: Do a task / Skills / Settings, and the confirmation modal.
//! Rendering only; the logic lives in `run`, `confirm`, `skills`, `settings`.
use crate::confirm::ConfirmPrompt;
use crate::host::{Host, ProviderKind, Settings};
use crate::run::{
    controls_enabled, effective_max_steps, start_skill, start_task, steps_hint, stop_enabled,
    Notify, Phase, RunState, SkillRequest, TaskRequest, WindowCmd, WorkerOptions,
    DEFAULT_STEP_LIMIT, RISKY_HINT,
};
use crate::settings::{SettingsForm, MAX_STEPS_LIMIT};
use crate::skills::{build_args, discover, initial_values, SkillEntry};
use crate::voice::{default_deps, mic_button, VoicePhase, VoiceSetup, VoiceState, VOICE_BUILT};
use eframe::egui;
use glide_capture::Frame;
use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Allow can't be clicked until the question has been on screen this long.
pub const ALLOW_DELAY: Duration = Duration::from_millis(600);

/// Where the Allow button was drawn last frame (egui temp data; for tests).
pub const ALLOW_RECT_ID: &str = "glide-allow-rect";

/// Run threads to join after the window closes.
pub type ExitSlot = Arc<Mutex<Vec<std::thread::JoinHandle<()>>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Do,
    Skills,
    Settings,
}

pub struct GlideApp {
    host: Arc<dyn Host>,
    notify: Notify,
    tab: Tab,
    settings: Result<Settings, String>,
    // Do a task
    task: String,
    dry_run: bool,
    custom_steps: bool,
    max_steps: u32,
    start_error: Option<String>,
    /// 🎤 voice input into the task box.
    voice: VoiceState,
    /// `[voice]` settings (refreshed on every 🎤 click and settings reload).
    voice_setup: Result<VoiceSetup, String>,
    run: RunState,
    /// The thumbnail texture and the `RunState::shot_seq` it shows.
    shot_tex: Option<(u64, egui::TextureHandle)>,
    exit: ExitSlot,
    // Skills
    skills: Vec<SkillEntry>,
    selected: Option<usize>,
    param_values: BTreeMap<String, String>,
    skill_dry_run: bool,
    // Settings
    form: Option<SettingsForm>,
    settings_msg: Option<Result<String, String>>,
    testing: Option<Receiver<Result<String, String>>>,
}

impl GlideApp {
    pub fn new(ctx: &egui::Context, host: Arc<dyn Host>, exit: ExitSlot) -> GlideApp {
        let repaint = ctx.clone();
        let notify: Notify = Arc::new(move || repaint.request_repaint());
        let settings = host.settings();
        let skills = discover(&host.skill_dirs());
        let form = settings.as_ref().ok().map(SettingsForm::from_settings);
        let voice_setup = host.voice_setup();
        GlideApp {
            host,
            notify,
            tab: Tab::Do,
            settings,
            task: String::new(),
            dry_run: true,
            custom_steps: false,
            max_steps: DEFAULT_STEP_LIMIT,
            start_error: None,
            voice: VoiceState::default(),
            voice_setup,
            run: RunState::default(),
            shot_tex: None,
            exit,
            skills,
            selected: None,
            param_values: BTreeMap::new(),
            skill_dry_run: true,
            form,
            settings_msg: None,
            testing: None,
        }
    }

    fn window(&self, ctx: &egui::Context, cmd: WindowCmd) {
        match cmd {
            WindowCmd::Minimize => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
            // Never Focus: focus stays where the desktop put it.
            WindowCmd::Restore => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false)),
            WindowCmd::Attention => {
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                    egui::UserAttentionType::Critical,
                ));
                crate::notify::approval_needed();
            }
        }
    }

    fn reload_settings(&mut self) {
        self.settings = self.host.settings();
        self.form = self.settings.as_ref().ok().map(SettingsForm::from_settings);
        self.voice_setup = self.host.voice_setup();
    }

    /// 🎤 clicked: start recording, or stop it.
    fn mic_clicked(&mut self) {
        match self.voice.phase() {
            VoicePhase::Recording => self.voice.stop(),
            VoicePhase::Transcribing | VoicePhase::Cancelling => {}
            VoicePhase::Idle => {
                self.voice_setup = self.host.voice_setup();
                let setup = match &self.voice_setup {
                    Ok(s) => s.clone(),
                    Err(e) => return self.voice.fail(format!("Voice input: {e}")),
                };
                match default_deps() {
                    Some(deps) => self.voice.start(setup, deps, self.notify.clone()),
                    None => self.voice.fail(crate::voice::NO_VOICE_TOOLTIP.into()),
                }
            }
        }
    }

    fn mic_ui(&mut self, ui: &mut egui::Ui) {
        let unlocked = controls_enabled(self.run.phase);
        let b = mic_button(VOICE_BUILT, unlocked, self.voice.phase());
        let mut text = egui::RichText::new(b.label).size(20.0);
        if self.voice.phase() == VoicePhase::Recording {
            text = text.color(egui::Color32::from_rgb(220, 40, 40));
        }
        let resp = ui
            .add_enabled(
                b.enabled,
                egui::Button::new(text).min_size([44.0, 44.0].into()),
            )
            .on_hover_text(b.tooltip)
            .on_disabled_hover_text(b.tooltip);
        if resp.clicked() {
            self.mic_clicked();
        }
    }

    /// The line under the task box: recording / transcribing / an error.
    fn voice_status(&mut self, ui: &mut egui::Ui) {
        match self.voice.phase() {
            VoicePhase::Idle => {
                if let Some(e) = &self.voice.error {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
            }
            phase => {
                ui.horizontal(|ui| {
                    if phase == VoicePhase::Recording {
                        let max = self.voice_setup.as_ref().map_or(30, |s| s.max_seconds);
                        ui.colored_label(
                            egui::Color32::from_rgb(220, 40, 40),
                            format!(
                                "● Recording… click to stop ({} s, stops by itself at {max} s)",
                                self.voice.elapsed_secs()
                            ),
                        );
                    } else if phase == VoicePhase::Cancelling {
                        ui.spinner();
                        ui.label("Cancelling… (the recording is discarded)");
                    } else {
                        ui.spinner();
                        ui.label("Transcribing… (on this computer)");
                    }
                    if phase != VoicePhase::Cancelling && ui.button("Cancel").clicked() {
                        self.voice.cancel();
                    }
                });
            }
        }
    }

    fn start_task(&mut self) {
        self.start_error = None;
        let Ok(settings) = &self.settings else {
            self.start_error = Some("fix the settings first".into());
            return;
        };
        if self.task.trim().is_empty() {
            self.start_error = Some("type a task first".into());
            return;
        }
        let custom = self.custom_steps.then_some(self.max_steps);
        let req = TaskRequest {
            task: self.task.trim().to_string(),
            dry_run: self.dry_run,
            max_steps: effective_max_steps(self.dry_run, custom, settings.max_steps),
            a11y: settings.a11y,
        };
        let handle = start_task(
            self.host.clone(),
            req,
            self.notify.clone(),
            WorkerOptions::default(),
        );
        if self.run.begin(handle).is_err() {
            self.start_error = Some("a run is already going".into());
        }
        self.shot_tex = None;
    }

    fn start_skill(&mut self) {
        self.start_error = None;
        let Some(entry) = self.selected.and_then(|i| self.skills.get(i)) else {
            return;
        };
        let args = match build_args(entry, &self.param_values) {
            Ok(a) => a,
            Err(e) => {
                self.start_error = Some(e);
                return;
            }
        };
        let a11y = self.settings.as_ref().map(|s| s.a11y).unwrap_or(true);
        let req = SkillRequest {
            path: entry.path.clone(),
            args,
            dry_run: self.skill_dry_run,
            a11y,
        };
        let handle = start_skill(
            self.host.clone(),
            req,
            self.notify.clone(),
            WorkerOptions::default(),
        );
        if self.run.begin(handle).is_err() {
            self.start_error = Some("a run is already going".into());
        }
        self.shot_tex = None;
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Glide");
            ui.separator();
            ui.selectable_value(&mut self.tab, Tab::Do, "Do a task");
            ui.selectable_value(&mut self.tab, Tab::Skills, "Skills");
            ui.selectable_value(&mut self.tab, Tab::Settings, "Settings");
        });
    }

    fn model_line(&self, ui: &mut egui::Ui) {
        match &self.settings {
            Ok(s) => {
                let model = if s.model.is_empty() {
                    s.provider.default_model().unwrap_or("(no model set)")
                } else {
                    s.model.as_str()
                };
                let offline = if s.offline { " · offline" } else { "" };
                ui.label(format!("Model: {} / {model}{offline}", s.provider.label()));
            }
            Err(e) => {
                ui.colored_label(ui.visuals().error_fg_color, format!("Config error: {e}"));
            }
        }
    }

    fn run_controls(&mut self, ui: &mut egui::Ui, start: impl FnOnce(&mut GlideApp)) {
        if ui
            .add_enabled(
                controls_enabled(self.run.phase) && !self.voice.active(),
                egui::Button::new("▶ Go").min_size([80.0, 28.0].into()),
            )
            .clicked()
        {
            start(self);
        }
        ui.weak(RISKY_HINT);
        if let Some(e) = &self.start_error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
    }

    /// The one control that works during a run (everything else is locked).
    fn run_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    stop_enabled(self.run.phase),
                    egui::Button::new("■ Stop").min_size([80.0, 28.0].into()),
                )
                .clicked()
            {
                self.run.stop();
            }
            match self.run.phase {
                Phase::Running => {
                    ui.spinner();
                    ui.label("running… (the rest of Glide is locked until it ends)");
                }
                Phase::Confirming => {
                    ui.label("waiting for your answer…");
                }
                Phase::Stopping => {
                    ui.spinner();
                    ui.label("stopping after the current step…");
                }
                Phase::Idle | Phase::Finished => {}
            }
        });
    }

    fn do_tab(&mut self, ui: &mut egui::Ui) {
        self.model_line(ui);
        ui.add_space(4.0);
        ui.label("What should Glide do?");
        ui.horizontal_top(|ui| {
            let w = (ui.available_width() - 56.0).max(120.0);
            ui.add(
                egui::TextEdit::multiline(&mut self.task)
                    .desired_rows(3)
                    .desired_width(w)
                    .hint_text("e.g. open the calculator and compute 12*34"),
            );
            self.mic_ui(ui);
        });
        self.voice_status(ui);
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.dry_run, "Dry run (nothing is clicked or typed)");
            ui.separator();
            ui.checkbox(&mut self.custom_steps, "Limit steps")
                .on_hover_text("Stop after this many steps (tick to choose the number)");
            if self.custom_steps {
                ui.add(egui::DragValue::new(&mut self.max_steps).range(1..=MAX_STEPS_LIMIT));
            }
            let configured = self.settings.as_ref().map_or(1, |s| s.max_steps);
            ui.weak(steps_hint(self.dry_run, self.custom_steps, configured));
        });
        if self.dry_run {
            ui.weak("Dry run: screenshots are still sent to the model.");
        } else {
            ui.weak("While it works Glide is locked (only Stop works) and gets out of the way where the desktop allows; it asks for your attention for risky steps.");
        }
        self.run_controls(ui, GlideApp::start_task);
        ui.separator();
        self.run_view(ui);
    }

    fn run_view(&mut self, ui: &mut egui::Ui) {
        if self.run.phase == Phase::Idle {
            return;
        }
        if !self.run.label.is_empty() {
            ui.strong(&self.run.label);
        }
        for n in &self.run.notes {
            ui.weak(n);
        }
        if let Some(end) = &self.run.end {
            ui.label(egui::RichText::new(end.message()).strong());
        }
        if let Some(note) = self.run.approval_note() {
            ui.label(note);
        }
        let shot = self.run.latest_shot.clone();
        ui.columns(if shot.is_some() { 2 } else { 1 }, |cols| {
            egui::ScrollArea::vertical()
                .id_salt("steps")
                .stick_to_bottom(true)
                .show(&mut cols[0], |ui| {
                    for s in &self.run.steps {
                        ui.group(|ui| {
                            ui.set_width(ui.available_width());
                            ui.strong(format!("Step {}", s.step));
                            ui.label(&s.thought);
                            ui.monospace(&s.action);
                            ui.label(format!("{}: {}", s.decision, s.result));
                        });
                    }
                });
            if let Some((frame, point)) = shot {
                self.thumbnail(&mut cols[1], &frame, point);
            }
        });
    }

    fn thumbnail(&mut self, ui: &mut egui::Ui, frame: &Arc<Frame>, point: Option<(i32, i32)>) {
        let key = self.run.shot_seq;
        if self.shot_tex.as_ref().map(|(k, _)| *k) != Some(key) {
            let img = egui::ColorImage::from_rgba_unmultiplied(
                [frame.width as usize, frame.height as usize],
                &frame.rgba,
            );
            let tex = ui
                .ctx()
                .load_texture("last-shot", img, egui::TextureOptions::LINEAR);
            self.shot_tex = Some((key, tex));
        }
        let Some((_, tex)) = &self.shot_tex else {
            return;
        };
        ui.weak("What the AI saw (latest click target in red):");
        let w = ui.available_width().max(50.0);
        let scale = w / frame.width.max(1) as f32;
        let size = egui::vec2(w, frame.height as f32 * scale);
        let resp = ui.add(egui::Image::new(egui::load::SizedTexture::new(
            tex.id(),
            size,
        )));
        if let Some((x, y)) = point {
            let c = resp.rect.min + egui::vec2(x as f32 * scale, y as f32 * scale);
            let red = egui::Color32::from_rgb(230, 40, 40);
            ui.painter()
                .circle_stroke(c, 10.0, egui::Stroke::new(2.5, red));
            ui.painter().circle_filled(c, 3.0, red);
        }
    }

    fn skills_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Skills from:");
            if ui.button("↻ Refresh").clicked() {
                self.skills = discover(&self.host.skill_dirs());
                self.selected = None;
            }
        });
        for d in self.host.skill_dirs() {
            let d = std::path::absolute(&d).unwrap_or(d);
            let note = if d.is_dir() { "" } else { "  (not found)" };
            ui.weak(format!("{}{note}", d.display()));
        }
        ui.separator();
        if self.skills.is_empty() {
            ui.label("No skills found. Save one with `glide do \"…\" --save <dir>/name.yaml`.");
        }
        let mut clicked = None;
        egui::ScrollArea::vertical()
            .id_salt("skill-list")
            .max_height(160.0)
            .show(ui, |ui| {
                for (i, s) in self.skills.iter().enumerate() {
                    let label = match &s.error {
                        None => format!("{}  ({} steps)", s.name, s.steps),
                        Some(_) => format!("{}  (can't be used)", s.name),
                    };
                    if ui
                        .selectable_label(self.selected == Some(i), label)
                        .clicked()
                    {
                        clicked = Some(i);
                    }
                }
            });
        if let Some(i) = clicked {
            self.selected = Some(i);
            self.param_values = initial_values(&self.skills[i]);
            self.start_error = None;
        }
        let Some(entry) = self.selected.and_then(|i| self.skills.get(i)).cloned() else {
            return;
        };
        ui.separator();
        ui.strong(&entry.name);
        ui.weak(entry.path.display().to_string());
        if let Some(e) = &entry.error {
            ui.colored_label(ui.visuals().error_fg_color, e);
            return;
        }
        if !entry.description.is_empty() {
            ui.label(&entry.description);
        }
        egui::Grid::new("params").num_columns(2).show(ui, |ui| {
            for p in &entry.params {
                ui.label(&p.name).on_hover_text(&p.description);
                let v = self.param_values.entry(p.name.clone()).or_default();
                let mut edit = egui::TextEdit::singleline(v).desired_width(260.0);
                if p.default.is_none() {
                    edit = edit.hint_text("required");
                }
                ui.add(edit);
                ui.end_row();
            }
        });
        ui.checkbox(
            &mut self.skill_dry_run,
            "Dry run (nothing is clicked or typed)",
        );
        self.run_controls(ui, GlideApp::start_skill);
        ui.separator();
        self.run_view(ui);
    }

    fn settings_tab(&mut self, ui: &mut egui::Ui) {
        if let Ok(Some(p)) = self.settings.as_ref().map(|s| s.config_path.clone()) {
            ui.weak(format!("Config file: {}", p.display()));
        }
        let Some(mut form) = self.form.take() else {
            if let Err(e) = &self.settings {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            if ui.button("Reload").clicked() {
                self.reload_settings();
            }
            return;
        };
        let saved = self.settings_form_ui(ui, &mut form);
        if !saved {
            self.form = Some(form);
        }
        ui.separator();
        self.voice_info(ui);
    }

    /// Read-only: the voice model in use and whether it is installed.
    fn voice_info(&self, ui: &mut egui::Ui) {
        ui.strong("Voice input (🎤)");
        if !VOICE_BUILT {
            ui.weak(crate::voice::NO_VOICE_TOOLTIP);
        }
        match &self.voice_setup {
            Ok(v) => {
                let state = if v.installed {
                    "installed"
                } else {
                    "not installed"
                };
                ui.label(format!("Model: {} ({state})", v.model));
                ui.weak(format!(
                    "Language: {} · max {} s{} · transcribed on this computer, audio is never saved",
                    v.language.as_deref().unwrap_or("auto"),
                    v.max_seconds,
                    if v.auto_stop { " · stops on silence" } else { "" }
                ));
                if !v.installed {
                    ui.label("Install it once (downloads the model) with:");
                    ui.monospace(v.download_command());
                }
            }
            Err(e) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
        }
    }

    /// Draws the form; returns true if it was saved (and the form reloaded).
    fn settings_form_ui(&mut self, ui: &mut egui::Ui, form: &mut SettingsForm) -> bool {
        let mut saved = false;
        let mut provider = form.provider;
        let mut test_row = None;
        let testing = self.testing.is_some();
        ui.strong("AI provider");
        ui.weak("Keys are saved per provider in the owner-only config file; each is only sent to its own provider's API. (GLIDE_API_KEY, and a key for an OpenAI-compatible server at your own base URL, go to the chosen provider's URL.)");
        egui::Grid::new("providers")
            .num_columns(4)
            .spacing([8.0, 6.0])
            .show(ui, |ui| {
                for k in ProviderKind::ALL {
                    ui.radio_value(&mut provider, k, k.label())
                        .on_hover_text("Use this provider");
                    if k.takes_key() {
                        let usable = form.saved_key_usable_for(k);
                        let hint = if usable {
                            "saved (leave empty to keep)"
                        } else {
                            "paste your key"
                        };
                        if let Some(e) = form.keys.get_mut(&k) {
                            ui.add(
                                egui::TextEdit::singleline(&mut e.key)
                                    .password(true)
                                    .desired_width(220.0)
                                    .hint_text(hint),
                            );
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(!testing, egui::Button::new("Test"))
                                    .on_hover_text("Sends one short text request to this provider only (no screenshot)")
                                    .clicked()
                                {
                                    test_row = Some(k);
                                }
                                if usable {
                                    ui.checkbox(&mut e.clear, "Remove");
                                }
                            });
                        } else {
                            ui.label("");
                            ui.label("");
                        }
                        match k.key_url() {
                            Some(url) => {
                                ui.hyperlink_to("get a key", url);
                            }
                            None => {
                                ui.label("");
                            }
                        }
                    } else {
                        ui.weak("no key needed");
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(!testing, egui::Button::new("Test"))
                                .clicked()
                            {
                                test_row = Some(k);
                            }
                        });
                        ui.label("");
                    }
                    ui.end_row();
                }
            });
        form.set_provider(provider);
        ui.add_space(6.0);
        egui::Grid::new("settings").num_columns(2).show(ui, |ui| {
            ui.label(format!("Model ({})", form.provider.label()));
            ui.add(
                egui::TextEdit::singleline(&mut form.model)
                    .hint_text(form.provider.default_model().unwrap_or("required")),
            );
            ui.end_row();
            if form.provider.editable_url() {
                ui.label("Base URL");
                ui.add(
                    egui::TextEdit::singleline(&mut form.base_url)
                        .hint_text(form.provider.default_base_url()),
                );
                ui.end_row();
            }
            ui.label("Accessibility tree");
            ui.checkbox(
                &mut form.a11y,
                "Read app controls (falls back to screenshots)",
            );
            ui.end_row();
            ui.label("Max steps");
            ui.add(egui::DragValue::new(&mut form.max_steps).range(1..=MAX_STEPS_LIMIT));
            ui.end_row();
        });
        if form.provider == ProviderKind::Ollama {
            ui.weak("No GPU? Local vision models are very slow on CPU: use qwen2.5vl:3b or a cloud model.");
        }
        if self.settings.as_ref().is_ok_and(|s| s.env_key) {
            ui.weak("Note: an API key from the environment (GLIDE_API_KEY etc.) overrides the saved key.");
        }
        form.sync();
        if let Some(k) = test_row {
            match form.test_update(k) {
                Ok(u) => {
                    let (tx, rx) = channel();
                    let host = self.host.clone();
                    let notify = self.notify.clone();
                    let label = k.label();
                    std::thread::spawn(move || {
                        let r = host
                            .test_model(&u)
                            .map(|reply| format!("{label}: OK, the model replied \"{reply}\""))
                            .map_err(|e| format!("{label}: {e}"));
                        let _ = tx.send(r);
                        notify();
                    });
                    self.testing = Some(rx);
                    self.settings_msg = None;
                }
                Err(e) => self.settings_msg = Some(Err(e)),
            }
        }
        ui.horizontal(|ui| {
            if testing {
                ui.spinner();
            }
            if ui.button("Save").clicked() {
                self.settings_msg = Some(form.validate().and_then(|u| self.host.save_settings(&u)));
                if matches!(self.settings_msg, Some(Ok(_))) {
                    let msg = self.settings_msg.take();
                    self.reload_settings();
                    self.settings_msg = msg;
                    saved = true;
                }
            }
        });
        match &self.settings_msg {
            Some(Ok(m)) => {
                ui.label(m);
            }
            Some(Err(e)) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            None => {}
        }
        saved
    }
}

/// Removes Enter/Escape/Space/Tab key events while a question is open, so no
/// key can press Allow; returns whether Enter or Escape was pressed (= Deny).
pub fn take_modal_keys(input: &mut egui::InputState) -> bool {
    use egui::{Event, Key};
    let mut deny = false;
    input.events.retain(|e| match e {
        Event::Key { key, pressed, .. }
            if matches!(key, Key::Enter | Key::Escape | Key::Space | Key::Tab) =>
        {
            if *pressed && matches!(key, Key::Enter | Key::Escape) {
                deny = true;
            }
            false
        }
        _ => true,
    });
    deny
}

/// The confirmation dialog. Returns `Some(true)` only for a primary-button
/// pointer click on Allow (never a keyboard or accessibility activation).
pub fn confirm_modal(ctx: &egui::Context, question: &str, shown_at: Instant) -> Option<bool> {
    let deny_key = ctx.input_mut(take_modal_keys);
    let prompt = ConfirmPrompt::parse(question);
    let ready = shown_at.elapsed() >= ALLOW_DELAY;
    if !ready {
        ctx.request_repaint_after(ALLOW_DELAY.saturating_sub(shown_at.elapsed()));
    }
    let mut answer = None;
    let modal = egui::Modal::new(egui::Id::new("glide-confirm")).show(ctx, |ui| {
        ui.set_max_width(560.0);
        ui.heading("⚠ Allow this step?");
        ui.add_space(6.0);
        ui.label(egui::RichText::new(&prompt.reason).strong().size(16.0));
        for d in &prompt.details {
            ui.monospace(d);
        }
        if !prompt.untrusted.is_empty() {
            ui.add_space(6.0);
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.weak("Text from the model, skill file or app (untrusted):");
                for u in &prompt.untrusted {
                    ui.weak(u);
                }
            });
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let big = egui::vec2(140.0, 40.0);
            if ui
                .add(egui::Button::new(egui::RichText::new("Deny").size(18.0)).min_size(big))
                .clicked()
            {
                answer = Some(false);
            }
            let allow = ui.add_enabled(
                ready,
                egui::Button::new(egui::RichText::new("Allow").size(18.0)).min_size(big),
            );
            ui.ctx()
                .data_mut(|d| d.insert_temp(egui::Id::new(ALLOW_RECT_ID), allow.rect));
            if allow.clicked_by(egui::PointerButton::Primary) {
                answer = Some(true);
            }
        });
        ui.weak("Enter or Escape = Deny.");
    });
    if deny_key || modal.should_close() {
        return Some(false);
    }
    answer
}

impl eframe::App for GlideApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let minimized = ctx.input(|i| i.viewport().minimized);
        for cmd in self.run.poll(minimized) {
            self.window(ctx, cmd);
        }
        self.voice.poll(&mut self.task);
        if self.voice.busy() {
            // Keeps the recording timer fresh.
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        if let Some(rx) = &self.testing {
            if let Ok(r) = rx.try_recv() {
                self.settings_msg = Some(r);
                self.testing = None;
            }
        }
        if self.run.is_active() {
            // Keeps the step list and timers fresh while a run goes on.
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // While a question is open no key reaches any widget; Enter/Escape deny.
        if self.run.pending().is_some() && ui.ctx().input_mut(take_modal_keys) {
            self.run.answer(false);
        }
        let unlocked = controls_enabled(self.run.phase);
        egui::Panel::top("tabs").show(ui, |ui| {
            ui.add_enabled_ui(unlocked, |ui| self.header(ui));
        });
        if !unlocked {
            egui::Panel::top("run-bar").show(ui, |ui| self.run_bar(ui));
        }
        egui::CentralPanel::default_margins().show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("page").show(ui, |ui| {
                // Locked during a run: if the AI ever sees or clicks this
                // window, nothing but Stop (above) does anything.
                ui.add_enabled_ui(unlocked, |ui| match self.tab {
                    Tab::Do => self.do_tab(ui),
                    Tab::Skills => self.skills_tab(ui),
                    Tab::Settings => self.settings_tab(ui),
                });
            });
        });
        if let Some((q, at)) = self.run.pending().map(|(q, at)| (q.to_string(), at)) {
            if let Some(allow) = confirm_modal(ui.ctx(), &q, at) {
                self.run.answer(allow);
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // A recording in progress is discarded (the microphone closes).
        self.voice.cancel();
        // Closing the window stops the run and denies a pending question; the
        // run's thread is joined (with a timeout) after the window is gone.
        if let Some(t) = self.run.shutdown() {
            if let Ok(mut v) = self.exit.lock() {
                v.push(t);
            }
        }
    }
}
