//! `glide gui`: the binary's side of the desktop app. Opens the same config,
//! model, backends, policy and audit log as `glide do` / `glide run`.
use crate::{backend, config, setup, voice_cmd};
use glide_gui::{
    Host, KeyInput, ModelNeed, ProviderKind, RunKit, RunNeeds, Settings, SettingsUpdate, VoiceSetup,
};
use std::path::PathBuf;

pub struct CliHost;

pub fn provider_kind(p: config::Provider) -> ProviderKind {
    match p {
        config::Provider::Gemini => ProviderKind::Gemini,
        config::Provider::Anthropic => ProviderKind::Anthropic,
        config::Provider::Openai => ProviderKind::Openai,
        config::Provider::Ollama => ProviderKind::Ollama,
    }
}

pub fn provider_of(k: ProviderKind) -> config::Provider {
    match k {
        ProviderKind::Gemini => config::Provider::Gemini,
        ProviderKind::Anthropic => config::Provider::Anthropic,
        ProviderKind::Openai => config::Provider::Openai,
        ProviderKind::Ollama => config::Provider::Ollama,
    }
}

/// The app's settings update as the config writer's update.
pub fn config_update(u: &SettingsUpdate) -> setup::ConfigUpdate {
    setup::ConfigUpdate {
        model: Some(model_update(u)),
        max_steps: Some(u.max_steps),
        gui_a11y: Some(u.a11y),
    }
}

fn model_update(u: &SettingsUpdate) -> setup::ModelUpdate {
    setup::ModelUpdate {
        provider: provider_of(u.provider),
        model: u.model.clone(),
        base_url: u.base_url.clone(),
        api_key: match &u.key {
            KeyInput::Keep => setup::KeyChange::Keep,
            KeyInput::Set(k) => setup::KeyChange::Set(k.clone()),
            KeyInput::Clear => setup::KeyChange::Clear,
        },
    }
}

/// What the app shows for a loaded config (never the key).
pub fn settings_of(
    cfg: &config::Config,
    path: Option<PathBuf>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Settings {
    let m = &cfg.model;
    let saved_key = m.api_key.as_deref().is_some_and(|k| !k.is_empty());
    let env_set = |v: &str| env(v).is_some_and(|k| !k.is_empty());
    let env_key = env_set("GLIDE_API_KEY")
        || (!saved_key && config::resolve_with(m, env).is_ok_and(|r| r.api_key.is_some()));
    Settings {
        provider: provider_kind(m.provider),
        model: m.model.clone().unwrap_or_default(),
        base_url: m.base_url.clone().unwrap_or_default(),
        has_saved_key: saved_key,
        env_key,
        a11y: cfg.gui.a11y,
        max_steps: cfg.safety.max_steps,
        offline: m.preset == Some(config::Preset::Offline),
        config_path: path,
    }
}

/// `[voice]` as the app's 🎤 button uses it (same rules as `glide listen`
/// without flags). Only checks that the model file exists.
pub fn voice_setup_of(v: &config::VoiceConfig, models_dir: PathBuf) -> Result<VoiceSetup, String> {
    let vs = voice_cmd::voice_settings(None, None, None, false, None, v).map_err(err)?;
    Ok(VoiceSetup {
        model: vs.spec.name.to_string(),
        installed: vs.spec.path_in(&models_dir).is_file(),
        models_dir,
        language: vs.language,
        max_seconds: vs.max_seconds,
        auto_stop: vs.auto_stop,
        device: vs.device,
    })
}

fn err(e: anyhow::Error) -> String {
    glide_safety::sanitize(&format!("{e:#}"), 1000)
}

impl Host for CliHost {
    fn settings(&self) -> Result<Settings, String> {
        let cfg = config::load(None).map_err(err)?;
        Ok(settings_of(&cfg, config::default_config_path(), &|v| {
            std::env::var(v).ok()
        }))
    }

    fn save_settings(&self, u: &SettingsUpdate) -> Result<String, String> {
        let path = config::default_config_path()
            .ok_or("no config directory (no home directory?); set GLIDE_CONFIG")?;
        setup::save_config(&path, &config_update(u)).map_err(err)?;
        Ok(format!("Saved to {} (owner-only).", path.display()))
    }

    fn test_model(&self, u: &SettingsUpdate) -> Result<String, String> {
        let cfg = config::load(None).map_err(err)?;
        let m = setup::model_config_after(&cfg.model, &model_update(u));
        setup::test_model_blocking(&m).map_err(err)
    }

    fn open_run(&self, needs: &RunNeeds) -> Result<RunKit, String> {
        use glide_capture::Capturer;
        use glide_input::{InputDriver, RecordingDriver};
        use glide_safety::{AuditLog, Policy};

        let cfg = config::load(None).map_err(err)?;
        let mut notes = Vec::new();
        let offline = cfg.model.preset == Some(config::Preset::Offline);
        let mut label = String::new();
        let mut prepare = || -> anyhow::Result<Box<dyn glide_models::ModelProvider>> {
            let p = config::prepare_model(&cfg.model, false)?;
            if config::key_withheld(&cfg.model, &p.resolved) {
                notes.push("not sending the API key to a non-local plain-http endpoint".into());
            }
            if p.offline {
                notes.push(format!(
                    "offline mode: Ollama at {} (nothing leaves this machine)",
                    glide_safety::sanitize(&p.resolved.base_url, 200)
                ));
            }
            label = format!("{:?} / {}", p.resolved.provider, p.resolved.model);
            Ok(p.provider)
        };
        let model = match needs.model {
            ModelNeed::Required => Some(prepare().map_err(err)?),
            ModelNeed::Optional => match prepare() {
                Ok(m) => Some(m),
                Err(e) => {
                    if offline {
                        return Err(err(e));
                    }
                    notes.push(format!("healing is off (no model: {})", err(e)));
                    None
                }
            },
            ModelNeed::None => {
                // Offline mode is still enforced, as in `glide run`.
                if offline {
                    prepare().map_err(err)?;
                }
                None
            }
        };

        let mut policy = Policy::default();
        if let Some(words) = cfg.safety.confirm_words.clone() {
            policy.confirm_words = words;
        }
        let audit = match config::dirs() {
            Some(d) => match AuditLog::create(&d.data_dir().join("audit")) {
                Ok(a) => {
                    notes.push(format!("audit log: {}", a.path().display()));
                    Some(a)
                }
                Err(e) => {
                    notes.push(format!(
                        "WARNING: no audit log ({e}); steps are not recorded"
                    ));
                    None
                }
            },
            None => {
                notes.push("WARNING: no audit log (no home directory)".into());
                None
            }
        };
        if needs.dry_run {
            notes.push(
                "dry run: no input is sent (screenshots still go to the model if one is used)"
                    .into(),
            );
        }

        let kind = backend::detect();
        let (capturer, input): (Box<dyn Capturer>, Box<dyn InputDriver>) = if needs.dry_run {
            let c: Box<dyn Capturer> = if needs.screen {
                backend::open_capturer(kind).map_err(err)?
            } else {
                Box::new(crate::NoScreen)
            };
            (c, Box::new(RecordingDriver::new()))
        } else {
            backend::open_backend(kind, cfg.safety.remember_portal_permission).map_err(err)?
        };
        #[cfg(target_os = "linux")]
        if glide_portal::take_stale_token_notice() {
            notes.push("saved Wayland permission was stale; asked again".into());
        }
        let a11y = if needs.a11y {
            glide_a11y::platform_provider()
        } else {
            None
        };
        notes.push(
            match (needs.a11y, a11y.is_some()) {
                (false, _) => "accessibility tree: off",
                (true, true) => "accessibility tree: on",
                (true, false) => "accessibility tree: not available on this platform",
            }
            .into(),
        );
        Ok(RunKit {
            capturer,
            input,
            model,
            policy,
            audit,
            a11y,
            wayland_session: crate::is_wayland_session(),
            label: if needs.dry_run {
                format!("{label} (dry run)")
            } else {
                label
            },
            notes,
        })
    }

    fn skill_dirs(&self) -> Vec<PathBuf> {
        let cwd = std::env::current_dir().ok();
        config::dirs()
            .map(|d| d.config_dir().join("skills"))
            .into_iter()
            .chain(cwd.map(|c| c.join("skills").join("examples")))
            .collect()
    }

    fn voice_setup(&self) -> Result<VoiceSetup, String> {
        let cfg = config::load(None).map_err(err)?;
        voice_setup_of(&cfg.voice, voice_cmd::models_dir().map_err(err)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_setup_follows_the_voice_config() {
        let dir = std::env::temp_dir().join(format!("glide-gui-voice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let v = config::VoiceConfig {
            model: "tiny.en".into(),
            language: "en".into(),
            max_seconds: 999,
            auto_stop: true,
            device: Some("  ".into()),
        };
        let s = voice_setup_of(&v, dir.clone()).unwrap();
        assert_eq!(s.model, "tiny.en");
        assert!(!s.installed);
        assert_eq!(s.language.as_deref(), Some("en"));
        assert_eq!(s.max_seconds, 300);
        assert!(s.auto_stop);
        assert_eq!(s.device, None);
        assert_eq!(s.download_command(), "glide voice download-model tiny.en");
        let spec = glide_voice::ModelSpec::by_name("tiny.en").unwrap();
        std::fs::write(spec.path_in(&dir), b"x").unwrap();
        assert!(voice_setup_of(&v, dir.clone()).unwrap().installed);
        let bad = config::VoiceConfig {
            model: "huge".into(),
            ..config::VoiceConfig::default()
        };
        assert!(voice_setup_of(&bad, dir.clone()).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn provider_mapping_round_trips_and_defaults_agree() {
        for k in ProviderKind::ALL {
            let p = provider_of(k);
            assert_eq!(provider_kind(p), k);
            assert_eq!(k.default_model(), setup::default_model(p), "{k:?}");
        }
    }

    #[test]
    fn settings_never_carry_the_key() {
        let cfg: config::Config = toml::from_str(
            "[model]\nprovider = \"gemini\"\nmodel = \"g\"\napi_key = \"sk-secret\"\n[gui]\na11y = false\n[safety]\nmax_steps = 9\n",
        )
        .unwrap();
        let s = settings_of(&cfg, None, &|_| None);
        assert!(!format!("{s:?}").contains("sk-secret"));
        assert!(s.has_saved_key && !s.env_key && !s.a11y);
        assert_eq!((s.provider, s.max_steps), (ProviderKind::Gemini, 9));
        let env = settings_of(&cfg, None, &|v| (v == "GLIDE_API_KEY").then(|| "x".into()));
        assert!(env.env_key);
        let mut nokey = cfg.clone();
        nokey.model.api_key = None;
        let s = settings_of(&nokey, None, &|v| {
            (v == "GEMINI_API_KEY").then(|| "x".into())
        });
        assert!(s.env_key && !s.has_saved_key);
    }

    #[test]
    fn update_maps_to_the_config_writer() {
        let u = SettingsUpdate {
            provider: ProviderKind::Openai,
            model: Some("gpt-4o".into()),
            base_url: Some("https://api.deepseek.com/v1".into()),
            key: KeyInput::Set("k".into()),
            a11y: false,
            max_steps: 12,
        };
        let text = setup::merge_config("", &config_update(&u)).unwrap();
        let c: config::Config = toml::from_str(&text).unwrap();
        assert_eq!(c.model.provider, config::Provider::Openai);
        assert_eq!(c.model.api_key.as_deref(), Some("k"));
        assert_eq!(c.safety.max_steps, 12);
        assert!(!c.gui.a11y);
    }
}
