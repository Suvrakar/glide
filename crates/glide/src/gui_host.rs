//! `glide gui`: the binary's side of the desktop app. Opens the same config,
//! model, backends, policy and audit log as `glide do` / `glide run`.
use crate::{backend, config, setup, voice_cmd};
use glide_gui::{
    Host, KeyInput, ModelNeed, ProviderKind, RunKit, RunNeeds, Settings, SettingsUpdate, VoiceSetup,
};
use std::path::PathBuf;

pub struct CliHost;

/// The app's provider for a config provider and base URL (Grok = OpenAI-
/// compatible at xAI's URL).
pub fn provider_kind(p: config::Provider, base_url: Option<&str>) -> ProviderKind {
    match p {
        config::Provider::Gemini => ProviderKind::Gemini,
        config::Provider::Anthropic => ProviderKind::Anthropic,
        config::Provider::Openai
            if config::KeyPreset::of(p, base_url) == Some(config::KeyPreset::Xai) =>
        {
            ProviderKind::Xai
        }
        config::Provider::Openai => ProviderKind::Openai,
        config::Provider::Ollama => ProviderKind::Ollama,
    }
}

pub fn provider_of(k: ProviderKind) -> config::Provider {
    match k {
        ProviderKind::Gemini => config::Provider::Gemini,
        ProviderKind::Anthropic => config::Provider::Anthropic,
        ProviderKind::Openai | ProviderKind::Xai => config::Provider::Openai,
        ProviderKind::Ollama => config::Provider::Ollama,
    }
}

/// The `[keys]` slot of a provider's own endpoint.
pub fn key_preset(k: ProviderKind) -> Option<config::KeyPreset> {
    match k {
        ProviderKind::Gemini => Some(config::KeyPreset::Gemini),
        ProviderKind::Xai => Some(config::KeyPreset::Xai),
        ProviderKind::Anthropic => Some(config::KeyPreset::Anthropic),
        ProviderKind::Openai => Some(config::KeyPreset::Openai),
        ProviderKind::Ollama => None,
    }
}

/// The base URL written for the chosen provider (xAI's is fixed).
fn base_url_of(u: &SettingsUpdate) -> Option<String> {
    match u.provider {
        ProviderKind::Xai => Some(config::XAI_BASE_URL.to_string()),
        k if k.editable_url() => u.base_url.clone(),
        _ => None,
    }
}

fn key_change(k: &KeyInput) -> setup::KeyChange {
    match k {
        KeyInput::Keep => setup::KeyChange::Keep,
        KeyInput::Set(k) => setup::KeyChange::Set(k.clone()),
        KeyInput::Clear => setup::KeyChange::Clear,
    }
}

/// The app's settings update as the config writer's update. Keys for a
/// provider's own endpoint go to `[keys]`; a key for the chosen provider at
/// another URL (e.g. DeepSeek) goes to `[model] api_key`.
pub fn config_update(u: &SettingsUpdate) -> setup::ConfigUpdate {
    let provider = provider_of(u.provider);
    let base_url = base_url_of(u);
    let endpoint = config::KeyPreset::of(provider, base_url.as_deref());
    let custom = endpoint.is_none();
    // The chosen provider's key goes to the slot of the URL it will be sent
    // to (OpenAI at xAI's URL = the xAI slot); other rows use their own.
    let keys = u
        .keys
        .iter()
        .filter_map(|(k, input)| {
            let slot = if *k == u.provider {
                endpoint
            } else {
                key_preset(*k)
            };
            slot.map(|p| (p, key_change(input)))
        })
        .collect();
    setup::ConfigUpdate {
        model: Some(setup::ModelUpdate {
            provider,
            model: u.model.clone(),
            base_url,
            api_key: if custom {
                key_change(u.key_for(u.provider))
            } else {
                setup::KeyChange::Keep
            },
        }),
        keys,
        max_steps: Some(u.max_steps),
        gui_a11y: Some(u.a11y),
    }
}

/// What the app shows for a loaded config (never the key).
pub fn settings_of(
    cfg: &config::Config,
    path: Option<PathBuf>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Settings {
    let m = &cfg.model;
    let model_key = m.api_key.as_deref().is_some_and(|k| !k.is_empty());
    let endpoint = config::KeyPreset::of(m.provider, m.base_url.as_deref());
    let saved_keys: Vec<ProviderKind> = ProviderKind::ALL
        .into_iter()
        .filter(|k| {
            key_preset(*k)
                .is_some_and(|p| cfg.keys.get(p).is_some() || (model_key && endpoint == Some(p)))
        })
        .collect();
    let saved_key = model_key || endpoint.is_some_and(|p| cfg.keys.get(p).is_some());
    let kind = provider_kind(m.provider, m.base_url.as_deref());
    let env_set = |v: &str| env(v).is_some_and(|k| !k.is_empty());
    let env_key = env_set("GLIDE_API_KEY")
        || (!saved_key && config::resolve_with(m, env).is_ok_and(|r| r.api_key.is_some()));
    Settings {
        provider: kind,
        model: m.model.clone().unwrap_or_default(),
        // Grok's URL is implied by the provider.
        base_url: if kind == ProviderKind::Xai {
            String::new()
        } else {
            m.base_url.clone().unwrap_or_default()
        },
        has_saved_key: saved_key,
        saved_keys,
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
        // The settings as they would be saved (in memory only), so the
        // tested key is exactly the one a run would send to this provider.
        config::load(None).map_err(err)?;
        let existing = match config::default_config_path() {
            Some(p) if p.exists() => std::fs::read_to_string(&p).map_err(|e| e.to_string())?,
            _ => String::new(),
        };
        let m = setup::model_config_after(&existing, &config_update(u)).map_err(err)?;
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
            let url = (k == ProviderKind::Xai).then_some(config::XAI_BASE_URL);
            assert_eq!(provider_kind(p, url), k);
            assert_eq!(k.default_model(), setup::default_model_at(p, url), "{k:?}");
            assert_eq!(
                key_preset(k),
                config::KeyPreset::of(p, url),
                "{k:?}: the app's key slot is the endpoint's"
            );
        }
    }

    #[test]
    fn settings_never_carry_the_key() {
        let cfg = config::parse(
            "[model]\nprovider = \"gemini\"\nmodel = \"g\"\napi_key = \"sk-secret\"\n[gui]\na11y = false\n[safety]\nmax_steps = 9\n[keys]\nxai = \"xai-secret\"\n",
        )
        .unwrap();
        let s = settings_of(&cfg, None, &|_| None);
        assert!(!format!("{s:?}").contains("sk-secret"));
        assert!(!format!("{s:?}").contains("xai-secret"));
        assert_eq!(s.saved_keys, vec![ProviderKind::Gemini, ProviderKind::Xai]);
        assert!(s.has_saved_key && !s.env_key && !s.a11y);
        assert_eq!((s.provider, s.max_steps), (ProviderKind::Gemini, 9));
        let env = settings_of(&cfg, None, &|v| (v == "GLIDE_API_KEY").then(|| "x".into()));
        assert!(env.env_key);
        let mut nokey = cfg.clone();
        nokey.model.api_key = None;
        nokey.keys = config::KeysConfig::default();
        nokey.model.keys = nokey.keys.clone();
        let s = settings_of(&nokey, None, &|v| {
            (v == "GEMINI_API_KEY").then(|| "x".into())
        });
        assert!(s.env_key && !s.has_saved_key);
    }

    fn update(
        p: ProviderKind,
        url: Option<&str>,
        keys: Vec<(ProviderKind, KeyInput)>,
    ) -> SettingsUpdate {
        SettingsUpdate {
            provider: p,
            model: Some("m".into()),
            base_url: url.map(String::from),
            keys,
            a11y: false,
            max_steps: 12,
        }
    }

    fn saved_after(existing: &str, u: &SettingsUpdate) -> config::Config {
        config::parse(&setup::merge_config(existing, &config_update(u)).unwrap()).unwrap()
    }

    #[test]
    fn update_maps_to_the_config_writer() {
        // A custom OpenAI-compatible URL keeps its key in [model].
        let c = saved_after(
            "",
            &update(
                ProviderKind::Openai,
                Some("https://api.deepseek.com/v1"),
                vec![(ProviderKind::Openai, KeyInput::Set("k".into()))],
            ),
        );
        assert_eq!(c.model.provider, config::Provider::Openai);
        assert_eq!(c.model.api_key.as_deref(), Some("k"));
        assert_eq!(c.keys, config::KeysConfig::default());
        assert_eq!(c.safety.max_steps, 12);
        assert!(!c.gui.a11y);
    }

    #[test]
    fn every_provider_keeps_its_own_key() {
        let all = vec![
            (ProviderKind::Gemini, KeyInput::Set("k-gemini".into())),
            (ProviderKind::Xai, KeyInput::Set("k-xai".into())),
            (ProviderKind::Anthropic, KeyInput::Set("k-anthropic".into())),
            (ProviderKind::Openai, KeyInput::Set("k-openai".into())),
        ];
        let c = saved_after(
            "[voice]\nmodel = \"tiny\"\n",
            &update(ProviderKind::Xai, None, all),
        );
        assert_eq!(c.model.base_url.as_deref(), Some(config::XAI_BASE_URL));
        assert_eq!(c.model.api_key, None);
        assert_eq!(c.voice.model, "tiny", "other sections kept");
        let key = |c: &config::Config| config::resolve_with(&c.model, &|_| None).unwrap().api_key;
        assert_eq!(key(&c).as_deref(), Some("k-xai"));
        let text = setup::merge_config(
            "[voice]\nmodel = \"tiny\"\n",
            &config_update(&update(
                ProviderKind::Xai,
                None,
                vec![
                    (ProviderKind::Gemini, KeyInput::Set("k-gemini".into())),
                    (ProviderKind::Xai, KeyInput::Set("k-xai".into())),
                    (ProviderKind::Openai, KeyInput::Set("k-openai".into())),
                ],
            )),
        )
        .unwrap();
        // Switch provider with no new keys: each provider gets only its own.
        let model = |p: ProviderKind| {
            let mut u = update(p, None, vec![]);
            u.model = Some("m".into());
            saved_after(&text, &u)
        };
        assert_eq!(
            key(&model(ProviderKind::Openai)).as_deref(),
            Some("k-openai")
        );
        assert_eq!(key(&model(ProviderKind::Xai)).as_deref(), Some("k-xai"));
        assert_eq!(
            key(&model(ProviderKind::Gemini)).as_deref(),
            Some("k-gemini")
        );
        assert_eq!(key(&model(ProviderKind::Anthropic)), None);
        // Removing one key leaves the others.
        let c = saved_after(
            &text,
            &update(
                ProviderKind::Gemini,
                None,
                vec![(ProviderKind::Xai, KeyInput::Clear)],
            ),
        );
        assert_eq!(c.keys.xai, None);
        assert_eq!(c.keys.openai.as_deref(), Some("k-openai"));
        let s = settings_of(&c, None, &|_| None);
        assert_eq!(s.provider, ProviderKind::Gemini);
        assert_eq!(
            s.saved_keys,
            vec![ProviderKind::Gemini, ProviderKind::Openai]
        );
    }

    #[test]
    fn a_key_is_saved_in_the_slot_of_the_url_it_goes_to() {
        let mut u = update(
            ProviderKind::Openai,
            Some("https://api.x.ai/v1"),
            vec![(ProviderKind::Openai, KeyInput::Set("xai-k".into()))],
        );
        let c = saved_after("", &u);
        assert_eq!(c.keys.xai.as_deref(), Some("xai-k"));
        assert_eq!(c.keys.openai, None, "never the OpenAI slot");
        u.base_url = Some("https://api.deepseek.com/v1".into());
        let c = saved_after("", &u);
        assert_eq!(c.keys, config::KeysConfig::default());
        assert_eq!(c.model.api_key.as_deref(), Some("xai-k"));
        let c = saved_after(
            "",
            &update(
                ProviderKind::Gemini,
                None,
                vec![(ProviderKind::Openai, KeyInput::Set("sk".into()))],
            ),
        );
        assert_eq!(c.keys.openai.as_deref(), Some("sk"));
    }

    #[test]
    fn grok_settings_round_trip() {
        let c = config::parse(
            "[model]\nprovider = \"openai\"\nmodel = \"grok-4\"\nbase_url = \"https://api.x.ai/v1\"\n[keys]\nxai = \"x\"\n",
        )
        .unwrap();
        let s = settings_of(&c, None, &|_| None);
        assert_eq!(s.provider, ProviderKind::Xai);
        assert_eq!(s.base_url, "");
        assert!(s.has_saved_key);
        // An OPENAI_API_KEY in the environment is not used for Grok.
        let mut nokey = c.clone();
        nokey.keys = config::KeysConfig::default();
        nokey.model.keys = nokey.keys.clone();
        let s = settings_of(&nokey, None, &|v| {
            (v == "OPENAI_API_KEY").then(|| "o".into())
        });
        assert!(!s.env_key && !s.has_saved_key);
    }
}
