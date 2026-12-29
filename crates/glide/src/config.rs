use anyhow::{anyhow, bail, Context, Result};
use glide_models::{
    Claude, Gemini, ModelProvider, OpenAiCompat, DEFAULT_CLAUDE_MODEL, GEMINI_BASE_URL,
};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, clap::ValueEnum, Default)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Ollama,
    Openai,
    Anthropic,
    Gemini,
}

/// Named model presets. `offline`: local Ollama only, nothing leaves the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Preset {
    Offline,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct ModelConfig {
    pub provider: Provider,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub preset: Option<Preset>,
    /// A copy of the top-level `[keys]` table (filled in by [`parse`]), so
    /// resolving a model only needs this struct.
    #[serde(skip)]
    pub keys: KeysConfig,
}

/// The base URL of xAI's OpenAI-compatible API (Grok).
pub const XAI_BASE_URL: &str = "https://api.x.ai/v1";
/// Anthropic's API (the default when no base URL is set).
pub const ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com";

/// A provider endpoint with its own slot in `[keys]`. A key saved for one
/// is only ever sent to that endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyPreset {
    Gemini,
    Anthropic,
    Openai,
    Xai,
}

impl KeyPreset {
    /// The key's name in `[keys]`.
    pub fn name(self) -> &'static str {
        match self {
            KeyPreset::Gemini => "gemini",
            KeyPreset::Anthropic => "anthropic",
            KeyPreset::Openai => "openai",
            KeyPreset::Xai => "xai",
        }
    }

    /// The `[keys]` slot for a provider and base URL (`None`/empty = the
    /// provider's default). `None`: no saved per-provider key applies (Ollama,
    /// or any other URL).
    pub fn of(provider: Provider, base_url: Option<&str>) -> Option<KeyPreset> {
        let url = base_url
            .map(|u| u.trim().trim_end_matches('/').to_ascii_lowercase())
            .filter(|u| !u.is_empty());
        let is = |home: &str| url.as_deref().is_none_or(|u| u == home);
        match provider {
            Provider::Gemini if is(GEMINI_BASE_URL) => Some(KeyPreset::Gemini),
            Provider::Anthropic if is(ANTHROPIC_BASE_URL) => Some(KeyPreset::Anthropic),
            Provider::Openai if is(OPENAI_BASE_URL) => Some(KeyPreset::Openai),
            Provider::Openai if url.as_deref() == Some(XAI_BASE_URL) => Some(KeyPreset::Xai),
            _ => None,
        }
    }
}

/// `[keys]`: one saved API key per provider, so switching provider keeps them.
#[derive(Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct KeysConfig {
    pub gemini: Option<String>,
    pub anthropic: Option<String>,
    pub openai: Option<String>,
    pub xai: Option<String>,
}

impl KeysConfig {
    /// The saved key for `p`, if any (empty counts as none).
    pub fn get(&self, p: KeyPreset) -> Option<&str> {
        match p {
            KeyPreset::Gemini => &self.gemini,
            KeyPreset::Anthropic => &self.anthropic,
            KeyPreset::Openai => &self.openai,
            KeyPreset::Xai => &self.xai,
        }
        .as_deref()
        .filter(|k| !k.trim().is_empty())
    }
}

impl std::fmt::Debug for KeysConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeysConfig")
            .field("gemini", &format_args!("{}", redacted(&self.gemini)))
            .field("anthropic", &format_args!("{}", redacted(&self.anthropic)))
            .field("openai", &format_args!("{}", redacted(&self.openai)))
            .field("xai", &format_args!("{}", redacted(&self.xai)))
            .finish()
    }
}

/// `[voice]`: local speech-to-text for `glide listen`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct VoiceConfig {
    /// Whisper model name (see `glide voice list`).
    pub model: String,
    /// Spoken language code, or "auto".
    pub language: String,
    pub max_seconds: u32,
    pub auto_stop: bool,
    /// Part of the microphone's name; default device if unset.
    pub device: Option<String>,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        VoiceConfig {
            model: "base".into(),
            language: "auto".into(),
            max_seconds: 30,
            auto_stop: false,
            device: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SafetyConfig {
    pub confirm_words: Option<Vec<String>>,
    pub max_steps: u32,
    /// Wayland portal: save the remote-control approval as a restore token so
    /// later runs skip the dialog. `false` asks every time and deletes a saved
    /// token.
    pub remember_portal_permission: bool,
}

impl Default for SafetyConfig {
    fn default() -> Self {
        SafetyConfig {
            confirm_words: None,
            max_steps: 30,
            remember_portal_permission: true,
        }
    }
}

/// `[gui]`: settings of the desktop app (`glide gui`).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct GuiConfig {
    /// Read the accessibility tree during runs started from the app.
    pub a11y: bool,
}

impl Default for GuiConfig {
    fn default() -> Self {
        GuiConfig { a11y: true }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    pub model: ModelConfig,
    pub safety: SafetyConfig,
    pub voice: VoiceConfig,
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub gui: GuiConfig,
    pub keys: KeysConfig,
}

/// Parses config.toml text; `[keys]` is also made available as `model.keys`.
pub fn parse(text: &str) -> std::result::Result<Config, toml::de::Error> {
    let mut cfg: Config = toml::from_str(text)?;
    cfg.model.keys = cfg.keys.clone();
    Ok(cfg)
}

#[derive(Clone, PartialEq)]
pub struct Resolved {
    pub provider: Provider,
    pub model: String,
    pub base_url: String,
    pub api_key: Option<String>,
}

fn redacted(key: &Option<String>) -> &'static str {
    if key.is_some() {
        "Some(\"***\")"
    } else {
        "None"
    }
}

impl std::fmt::Debug for ModelConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelConfig")
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("base_url", &self.base_url)
            .field("api_key", &format_args!("{}", redacted(&self.api_key)))
            .field("preset", &self.preset)
            .field("keys", &self.keys)
            .finish()
    }
}

impl std::fmt::Debug for Resolved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Resolved")
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("base_url", &self.base_url)
            .field("api_key", &format_args!("{}", redacted(&self.api_key)))
            .finish()
    }
}

pub fn dirs() -> Option<directories::ProjectDirs> {
    directories::ProjectDirs::from("dev", "glide", "glide")
}

/// The config file used when no `--config` is given: `GLIDE_CONFIG` if set
/// (and non-empty), otherwise `<config dir>/config.toml`.
pub fn default_config_path() -> Option<PathBuf> {
    config_path_from(
        std::env::var_os("GLIDE_CONFIG"),
        dirs().map(|d| d.config_dir().to_path_buf()),
    )
}

fn config_path_from(env: Option<std::ffi::OsString>, dir: Option<PathBuf>) -> Option<PathBuf> {
    match env.filter(|v| !v.is_empty()) {
        Some(p) => Some(PathBuf::from(p)),
        None => dir.map(|d| d.join("config.toml")),
    }
}

pub fn load(path: Option<&Path>) -> Result<Config> {
    let (path, required) = match path {
        Some(p) => (p.to_path_buf(), true),
        None => match default_config_path() {
            // An explicit GLIDE_CONFIG must exist, like --config.
            Some(p) => {
                let explicit = std::env::var_os("GLIDE_CONFIG").is_some_and(|v| !v.is_empty());
                (p, explicit)
            }
            None => return Ok(Config::default()),
        },
    };
    if !path.exists() {
        if required {
            bail!("config file not found: {}", path.display());
        }
        return Ok(Config::default());
    }
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    parse(&text).with_context(|| format!("parsing {}", path.display()))
}

const OPENAI_BASE_URL: &str = "https://api.openai.com/v1";

fn real_env(var: &str) -> Option<String> {
    std::env::var(var).ok()
}

/// Resolves the model settings; environment lookups are injected so tests are
/// deterministic (`prepare_model` passes the real environment).
pub fn resolve_with(cfg: &ModelConfig, env: &dyn Fn(&str) -> Option<String>) -> Result<Resolved> {
    let get = |var: &str| env(var).filter(|k| !k.is_empty());
    // GLIDE_API_KEY > [model] api_key > [keys] for this provider's own
    // endpoint > provider env var (only for the provider's own host).
    let key = |provider_env: Option<(&str, &str)>, base_url: &str| {
        get("GLIDE_API_KEY")
            .or_else(|| cfg.api_key.clone().filter(|k| !k.is_empty()))
            .or_else(|| {
                KeyPreset::of(cfg.provider, Some(base_url))
                    .and_then(|p| cfg.keys.get(p))
                    .map(|k| k.trim().to_string())
            })
            .or_else(|| match provider_env {
                Some((var, home)) if base_url.trim_end_matches('/') == home => get(var),
                _ => None,
            })
    };
    let need_model = |name: &str| {
        cfg.model.clone().ok_or_else(|| {
            anyhow!(
                "provider {name} needs a model: run `glide setup`, pass --model <name>, or set model in config.toml"
            )
        })
    };
    let (model, base_url, provider_env) = match cfg.provider {
        Provider::Ollama => (
            cfg.model.clone().unwrap_or_else(|| "qwen2.5vl:7b".into()),
            cfg.base_url
                .clone()
                .unwrap_or_else(|| "http://localhost:11434/v1".into()),
            None,
        ),
        Provider::Openai => {
            let url = cfg
                .base_url
                .clone()
                .unwrap_or_else(|| OPENAI_BASE_URL.into());
            // XAI_API_KEY only for xAI's own API, OPENAI_API_KEY only for OpenAI's.
            let env = if KeyPreset::of(Provider::Openai, Some(&url)) == Some(KeyPreset::Xai) {
                ("XAI_API_KEY", XAI_BASE_URL)
            } else {
                ("OPENAI_API_KEY", OPENAI_BASE_URL)
            };
            (need_model("openai")?, url, Some(env))
        }
        // With no key, build_provider falls back to the Anthropic SDK's own
        // credentials (ANTHROPIC_API_KEY / `ant auth login`).
        Provider::Anthropic => (
            cfg.model
                .clone()
                .unwrap_or_else(|| DEFAULT_CLAUDE_MODEL.into()),
            cfg.base_url.clone().unwrap_or_default(),
            None,
        ),
        Provider::Gemini => (
            need_model("gemini")?,
            cfg.base_url
                .clone()
                .unwrap_or_else(|| GEMINI_BASE_URL.into()),
            Some(("GEMINI_API_KEY", GEMINI_BASE_URL)),
        ),
    };
    let mut api_key = key(provider_env, &base_url);
    if cfg.provider == Provider::Ollama && !key_safe_for_ollama(&base_url) {
        api_key = None;
    }
    Ok(Resolved {
        provider: cfg.provider,
        model,
        base_url,
        api_key,
    })
}

/// What to do when an OpenAI-compatible endpoint has no key.
fn missing_openai_key(base_url: &str) -> &'static str {
    match KeyPreset::of(Provider::Openai, Some(base_url)) {
        Some(KeyPreset::Xai) => "no API key for xAI Grok: run `glide setup` (or open Settings in `glide gui`) to add one, or set XAI_API_KEY / xai under [keys] in config.toml",
        Some(_) => "no API key for OpenAI: run `glide setup` (or open Settings in `glide gui`) to add one, or set OPENAI_API_KEY / openai under [keys] in config.toml",
        None => "no API key: run `glide setup` (or open Settings in `glide gui`) to add one, or set GLIDE_API_KEY / api_key under [model] in config.toml (OPENAI_API_KEY, XAI_API_KEY and [keys] are only used for their own providers' URLs)",
    }
}

/// An Ollama key may only go over https, or to a loopback host.
fn key_safe_for_ollama(base_url: &str) -> bool {
    let url = base_url.trim();
    let has_scheme = |scheme: &str| {
        url.get(..scheme.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(scheme))
    };
    has_scheme("https://") || (has_scheme("http://") && glide_models::is_loopback_url(url))
}

/// True when an Ollama API key was configured but `resolve` dropped it.
pub fn key_withheld(cfg: &ModelConfig, r: &Resolved) -> bool {
    r.provider == Provider::Ollama
        && r.api_key.is_none()
        && (cfg.api_key.as_deref().is_some_and(|k| !k.is_empty())
            || real_env("GLIDE_API_KEY").is_some_and(|k| !k.is_empty()))
}

/// Error (never rewrite) unless the provider is Ollama at a loopback base URL.
pub fn enforce_offline(r: &Resolved) -> Result<()> {
    check_offline_provider(r.provider)?;
    if !glide_models::is_loopback_url(&r.base_url) {
        bail!(
            "offline mode only allows a local Ollama (localhost, 127.0.0.1, ::1); base_url {} is not local",
            glide_safety::sanitize(&r.base_url, 200)
        );
    }
    Ok(())
}

fn check_offline_provider(p: Provider) -> Result<()> {
    if p != Provider::Ollama {
        bail!(
            "offline mode needs provider = \"ollama\" (got {}); pass --provider ollama or remove --offline / preset",
            format!("{p:?}").to_lowercase()
        );
    }
    Ok(())
}

/// A model ready for a run.
pub struct PreparedModel {
    pub resolved: Resolved,
    pub provider: Box<dyn ModelProvider>,
    /// Offline mode is on (flag or preset): the provider is a local-only client.
    pub offline: bool,
}

/// The only way to build a provider for a run: resolve, then either enforce
/// offline and build `OpenAiCompat::local`, or `build_provider`.
pub fn prepare_model(cfg: &ModelConfig, offline_flag: bool) -> Result<PreparedModel> {
    prepare_model_with(cfg, offline_flag, &real_env)
}

/// `prepare_model` with environment lookups injected.
pub fn prepare_model_with(
    cfg: &ModelConfig,
    offline_flag: bool,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<PreparedModel> {
    let offline = offline_flag || cfg.preset == Some(Preset::Offline);
    if !offline {
        let resolved = resolve_with(cfg, env)?;
        let provider = build_provider(&resolved)?;
        return Ok(PreparedModel {
            resolved,
            provider,
            offline,
        });
    }
    // Checked before resolving, so a cloud provider fails with the offline
    // error rather than e.g. "needs a model".
    check_offline_provider(cfg.provider)?;
    let resolved = resolve_with(cfg, env)?;
    enforce_offline(&resolved)?;
    let provider = OpenAiCompat::local(
        &resolved.base_url,
        resolved.api_key.clone(),
        &resolved.model,
    )
    .map_err(|e| anyhow!("{e}"))?;
    Ok(PreparedModel {
        resolved,
        provider: Box::new(provider),
        offline,
    })
}

pub fn build_provider(r: &Resolved) -> Result<Box<dyn ModelProvider>> {
    Ok(match r.provider {
        Provider::Ollama | Provider::Openai => {
            if r.provider == Provider::Openai && r.api_key.is_none() {
                bail!("{}", missing_openai_key(&r.base_url));
            }
            Box::new(OpenAiCompat::new(&r.base_url, r.api_key.clone(), &r.model))
        }
        Provider::Anthropic => match &r.api_key {
            Some(k) => {
                let mut b = anthropic::Client::builder().api_key(k.clone());
                if !r.base_url.is_empty() {
                    b = b.base_url(r.base_url.clone());
                }
                Box::new(Claude::new(
                    b.build().map_err(|e| anyhow!("{e}"))?,
                    &r.model,
                ))
            }
            None => Box::new(
                Claude::from_env(&r.model)
                    .map_err(|e| anyhow!("{e}. Run `glide setup` (or open Settings in `glide gui`) to add a Claude key, or `ant auth login`, or set ANTHROPIC_API_KEY"))?,
            ),
        },
        Provider::Gemini => {
            let key = r
                .api_key
                .clone()
                .ok_or_else(|| anyhow!("no API key for Gemini: run `glide setup` (or open Settings in `glide gui`) to add one (free key: https://aistudio.google.com/apikey), or set GEMINI_API_KEY / GLIDE_API_KEY (GEMINI_API_KEY is only used for the default Gemini endpoint)"))?;
            Box::new(Gemini::new(&r.base_url, key, &r.model))
        }
    })
}

#[cfg(test)]
mod tests {

    #[test]
    fn glide_config_env_overrides_default_dir() {
        use std::ffi::OsString;
        let dir = Some(PathBuf::from("/cfg"));
        assert_eq!(
            config_path_from(Some(OsString::from("/x/c.toml")), dir.clone()),
            Some(PathBuf::from("/x/c.toml"))
        );
        assert_eq!(
            config_path_from(Some(OsString::new()), dir.clone()),
            Some(PathBuf::from("/cfg/config.toml"))
        );
        assert_eq!(
            config_path_from(None, dir),
            Some(PathBuf::from("/cfg/config.toml"))
        );
    }

    use super::*;

    /// Resolves with an empty environment, so tests never depend on the ambient one.
    fn resolve(m: &ModelConfig) -> Result<Resolved> {
        resolve_with(m, &|_| None)
    }

    fn mc(provider: Provider) -> ModelConfig {
        ModelConfig {
            provider,
            model: None,
            base_url: None,
            api_key: None,
            preset: None,
            keys: KeysConfig::default(),
        }
    }

    fn prepare(m: &ModelConfig, offline: bool) -> Result<PreparedModel> {
        prepare_model_with(m, offline, &|_| None)
    }

    fn err_of(r: Result<PreparedModel>) -> String {
        match r {
            Ok(_) => panic!("expected an error"),
            Err(e) => format!("{e:#}"),
        }
    }

    #[test]
    fn parses_offline_preset_and_voice_section() {
        let c: Config = toml::from_str(
            "[model]\npreset = \"offline\"\n\n[voice]\nmodel = \"small.en\"\nmax_seconds = 10\n",
        )
        .unwrap();
        assert_eq!(c.model.preset, Some(Preset::Offline));
        assert_eq!(c.voice.model, "small.en");
        assert_eq!(c.voice.max_seconds, 10);
        assert_eq!(c.voice.language, "auto");
        assert!(toml::from_str::<Config>("[model]\npreset = \"cloud\"\n").is_err());
    }

    #[test]
    fn voice_defaults() {
        let v = Config::default().voice;
        assert_eq!(
            (
                v.model.as_str(),
                v.language.as_str(),
                v.max_seconds,
                v.auto_stop
            ),
            ("base", "auto", 30, false)
        );
        assert_eq!(v.device, None);
    }

    #[test]
    fn offline_accepts_default_ollama() {
        let p = prepare(&mc(Provider::Ollama), true).unwrap();
        assert!(p.offline);
        assert_eq!(p.resolved.base_url, "http://localhost:11434/v1");
        assert!(!prepare(&mc(Provider::Ollama), false).unwrap().offline);
        let mut m = mc(Provider::Ollama);
        m.base_url = Some("http://[::1]:11434/v1".into());
        assert!(prepare(&m, true).unwrap().offline);
    }

    #[test]
    fn offline_rejects_cloud_providers() {
        for (p, name) in [
            (Provider::Openai, "openai"),
            (Provider::Anthropic, "anthropic"),
            (Provider::Gemini, "gemini"),
        ] {
            let mut m = mc(p);
            m.model = Some("x".into());
            m.api_key = Some("k".into());
            let e = err_of(prepare(&m, true));
            assert!(e.contains("provider = \"ollama\""), "{e}");
            assert!(e.contains(&format!("(got {name})")), "{e}");
        }
        // Even without a model, the offline error comes first.
        let e = err_of(prepare(&mc(Provider::Openai), true));
        assert_eq!(
            e,
            "offline mode needs provider = \"ollama\" (got openai); pass --provider ollama or remove --offline / preset"
        );
    }

    #[test]
    fn offline_rejects_remote_ollama() {
        let mut m = mc(Provider::Ollama);
        m.base_url = Some("http://192.168.1.5:11434/v1".into());
        let e = err_of(prepare(&m, true));
        assert_eq!(
            e,
            "offline mode only allows a local Ollama (localhost, 127.0.0.1, ::1); base_url http://192.168.1.5:11434/v1 is not local"
        );
        for u in [
            "http://0.0.0.0:11434/v1",
            "http://localhost.evil.com/v1",
            "http://localhost@evil.com/v1",
        ] {
            m.base_url = Some(u.into());
            assert!(err_of(prepare(&m, true)).contains("not local"), "{u}");
        }
    }

    #[test]
    fn preset_in_config_is_offline_without_flag() {
        let mut m = mc(Provider::Openai);
        m.model = Some("x".into());
        m.api_key = Some("k".into());
        m.preset = Some(Preset::Offline);
        assert!(err_of(prepare(&m, false)).contains("offline mode"));
        let mut o = mc(Provider::Ollama);
        o.preset = Some(Preset::Offline);
        assert!(prepare(&o, false).unwrap().offline);
    }

    #[test]
    fn enforce_offline_checks_resolved() {
        let mut r = resolve(&mc(Provider::Ollama)).unwrap();
        assert!(enforce_offline(&r).is_ok());
        r.base_url = "https://ollama.example.com/v1".into();
        assert!(enforce_offline(&r).is_err());
        r.base_url = "http://127.0.0.1:11434/v1".into();
        r.provider = Provider::Openai;
        assert!(enforce_offline(&r).is_err());
    }

    #[test]
    fn debug_redacts_api_key() {
        let r = Resolved {
            provider: Provider::Openai,
            model: "m".into(),
            base_url: "u".into(),
            api_key: Some("sk-secret".into()),
        };
        let out = format!("{r:?}");
        assert!(!out.contains("sk-secret"), "{out}");
        assert!(out.contains("***"), "{out}");
        let mut m = mc(Provider::Openai);
        m.api_key = Some("sk-secret".into());
        assert!(!format!("{m:?}").contains("sk-secret"));
    }

    #[test]
    fn defaults_to_local_ollama() {
        let c = Config::default();
        let r = resolve(&c.model).unwrap();
        assert_eq!(r.provider, Provider::Ollama);
        assert_eq!(r.model, "qwen2.5vl:7b");
        assert_eq!(r.base_url, "http://localhost:11434/v1");
        assert_eq!(c.safety.max_steps, 30);
        assert!(c.safety.remember_portal_permission);
    }

    #[test]
    fn anthropic_defaults_to_opus_5_5() {
        assert_eq!(
            resolve(&mc(Provider::Anthropic)).unwrap().model,
            "claude-opus-5-5"
        );
    }

    #[test]
    fn openai_and_gemini_require_a_model() {
        let e = resolve(&mc(Provider::Openai)).unwrap_err().to_string();
        assert!(e.contains("--model"), "{e}");
        assert!(resolve(&mc(Provider::Gemini)).is_err());
    }

    #[test]
    fn explicit_key_and_base_url_win() {
        let mut m = mc(Provider::Openai);
        m.model = Some("gpt-x".into());
        m.base_url = Some("https://api.deepseek.com/v1".into());
        m.api_key = Some("k".into());
        let r = resolve(&m).unwrap();
        assert_eq!(
            (r.base_url.as_str(), r.api_key.as_deref()),
            ("https://api.deepseek.com/v1", Some("k"))
        );
    }

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k: &str| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        }
    }

    fn openai(base_url: Option<&str>) -> ModelConfig {
        let mut m = mc(Provider::Openai);
        m.model = Some("m".into());
        m.base_url = base_url.map(String::from);
        m
    }

    #[test]
    fn openai_env_key_not_sent_to_other_hosts() {
        let e = env(&[("OPENAI_API_KEY", "sk-openai")]);
        let r = resolve_with(&openai(Some("https://api.deepseek.com/v1")), &e).unwrap();
        assert_eq!(r.api_key, None);
        assert!(build_provider(&r).is_err());
        let r = resolve_with(&openai(None), &e).unwrap();
        assert_eq!(r.api_key.as_deref(), Some("sk-openai"));
        let r = resolve_with(&openai(Some("https://api.openai.com/v1")), &e).unwrap();
        assert_eq!(r.api_key.as_deref(), Some("sk-openai"));
    }

    #[test]
    fn gemini_env_key_only_for_default_host() {
        let e = env(&[("GEMINI_API_KEY", "g")]);
        let mut m = mc(Provider::Gemini);
        m.model = Some("gemini-x".into());
        assert_eq!(resolve_with(&m, &e).unwrap().api_key.as_deref(), Some("g"));
        m.base_url = Some("https://evil.example/v1beta".into());
        assert_eq!(resolve_with(&m, &e).unwrap().api_key, None);
    }

    #[test]
    fn glide_key_beats_config_key_and_provider_env() {
        let e = env(&[("GLIDE_API_KEY", "glide"), ("OPENAI_API_KEY", "sk-openai")]);
        let mut m = openai(None);
        m.api_key = Some("cfg".into());
        assert_eq!(
            resolve_with(&m, &e).unwrap().api_key.as_deref(),
            Some("glide")
        );
        let other = openai(Some("https://api.deepseek.com/v1"));
        assert_eq!(
            resolve_with(&other, &e).unwrap().api_key.as_deref(),
            Some("glide")
        );
        let mut a = mc(Provider::Anthropic);
        a.api_key = Some("cfg".into());
        assert_eq!(
            resolve_with(&a, &e).unwrap().api_key.as_deref(),
            Some("glide")
        );
        // Empty GLIDE_API_KEY is ignored.
        let empty = env(&[("GLIDE_API_KEY", "")]);
        assert_eq!(
            resolve_with(&m, &empty).unwrap().api_key.as_deref(),
            Some("cfg")
        );
    }

    #[test]
    fn ollama_key_not_sent_over_remote_plain_http() {
        let e = env(&[("GLIDE_API_KEY", "k")]);
        let mut m = mc(Provider::Ollama);
        m.base_url = Some("http://example.com:11434/v1".into());
        assert_eq!(resolve_with(&m, &e).unwrap().api_key, None);
        m.api_key = Some("cfg".into());
        assert_eq!(resolve_with(&m, &e).unwrap().api_key, None);
        for url in [
            "http://localhost:11434/v1",
            "http://127.0.0.1:11434/v1",
            "http://[::1]:11434/v1",
            "https://example.com/v1",
        ] {
            m.base_url = Some(url.into());
            assert_eq!(
                resolve_with(&m, &e).unwrap().api_key.as_deref(),
                Some("k"),
                "{url}"
            );
        }
        m.base_url = Some("http://localhost.evil.com/v1".into());
        assert_eq!(resolve_with(&m, &e).unwrap().api_key, None);
        // Multibyte input must not panic.
        m.base_url = Some("htt€://localhost/v1".into());
        assert_eq!(resolve_with(&m, &e).unwrap().api_key, None);
    }

    fn all_keys() -> KeysConfig {
        KeysConfig {
            gemini: Some("k-gemini".into()),
            anthropic: Some("k-anthropic".into()),
            openai: Some("k-openai".into()),
            xai: Some("k-xai".into()),
        }
    }

    #[test]
    fn key_presets_match_only_their_own_endpoint() {
        use KeyPreset as K;
        assert_eq!(KeyPreset::of(Provider::Gemini, None), Some(K::Gemini));
        assert_eq!(
            KeyPreset::of(Provider::Gemini, Some("https://proxy.example")),
            None
        );
        assert_eq!(
            KeyPreset::of(Provider::Anthropic, Some("")),
            Some(K::Anthropic)
        );
        assert_eq!(
            KeyPreset::of(Provider::Anthropic, Some("https://api.anthropic.com/")),
            Some(K::Anthropic)
        );
        assert_eq!(KeyPreset::of(Provider::Openai, None), Some(K::Openai));
        assert_eq!(
            KeyPreset::of(Provider::Openai, Some("https://API.x.ai/v1/")),
            Some(K::Xai)
        );
        assert_eq!(
            KeyPreset::of(Provider::Openai, Some("https://api.x.ai.evil.com/v1")),
            None
        );
        assert_eq!(
            KeyPreset::of(Provider::Openai, Some("https://api.deepseek.com/v1")),
            None
        );
        assert_eq!(KeyPreset::of(Provider::Ollama, None), None);
        assert_eq!(KeyPreset::of(Provider::Gemini, Some(XAI_BASE_URL)), None);
    }

    #[test]
    fn saved_keys_go_only_to_their_own_provider() {
        let with = |mut m: ModelConfig| {
            m.keys = all_keys();
            m
        };
        let key = |m: &ModelConfig, e: &dyn Fn(&str) -> Option<String>| {
            resolve_with(m, e).unwrap().api_key
        };
        let none = |_: &str| None;
        let mut g = with(mc(Provider::Gemini));
        g.model = Some("g".into());
        assert_eq!(key(&g, &none).as_deref(), Some("k-gemini"));
        assert_eq!(
            key(&with(mc(Provider::Anthropic)), &none).as_deref(),
            Some("k-anthropic")
        );
        assert_eq!(key(&with(openai(None)), &none).as_deref(), Some("k-openai"));
        assert_eq!(
            key(&with(openai(Some(OPENAI_BASE_URL))), &none).as_deref(),
            Some("k-openai")
        );
        assert_eq!(
            key(&with(openai(Some(XAI_BASE_URL))), &none).as_deref(),
            Some("k-xai"),
            "the xAI key, never the OpenAI one"
        );
        // Other hosts get no saved key at all.
        assert_eq!(
            key(&with(openai(Some("https://api.deepseek.com/v1"))), &none),
            None
        );
        let mut proxy = with(mc(Provider::Gemini));
        proxy.model = Some("g".into());
        proxy.base_url = Some("https://proxy.example".into());
        assert_eq!(key(&proxy, &none), None);
        assert_eq!(key(&with(mc(Provider::Ollama)), &none), None);

        // Only the OpenAI key is saved: xAI doesn't get it, and vice versa.
        let mut only_openai = openai(Some(XAI_BASE_URL));
        only_openai.keys.openai = Some("k-openai".into());
        assert_eq!(key(&only_openai, &none), None);
        let mut only_xai = openai(None);
        only_xai.keys.xai = Some("k-xai".into());
        assert_eq!(key(&only_xai, &none), None);
    }

    #[test]
    fn key_resolution_order() {
        let e = env(&[
            ("GLIDE_API_KEY", "glide"),
            ("XAI_API_KEY", "env-xai"),
            ("OPENAI_API_KEY", "env-openai"),
        ]);
        let mut m = openai(Some(XAI_BASE_URL));
        m.keys = all_keys();
        m.api_key = Some("cfg".into());
        assert_eq!(
            resolve_with(&m, &e).unwrap().api_key.as_deref(),
            Some("glide")
        );
        let no_glide = env(&[("XAI_API_KEY", "env-xai"), ("OPENAI_API_KEY", "env-openai")]);
        assert_eq!(
            resolve_with(&m, &no_glide).unwrap().api_key.as_deref(),
            Some("cfg")
        );
        m.api_key = None;
        assert_eq!(
            resolve_with(&m, &no_glide).unwrap().api_key.as_deref(),
            Some("k-xai")
        );
        m.keys = KeysConfig::default();
        assert_eq!(
            resolve_with(&m, &no_glide).unwrap().api_key.as_deref(),
            Some("env-xai")
        );
        // The provider env vars only go to their own host.
        let only_openai_env = env(&[("OPENAI_API_KEY", "env-openai")]);
        assert_eq!(resolve_with(&m, &only_openai_env).unwrap().api_key, None);
        let only_xai_env = env(&[("XAI_API_KEY", "env-xai")]);
        assert_eq!(
            resolve_with(&openai(None), &only_xai_env).unwrap().api_key,
            None
        );
        assert_eq!(
            resolve_with(&openai(Some("https://api.deepseek.com/v1")), &only_xai_env)
                .unwrap()
                .api_key,
            None
        );
    }

    #[test]
    fn missing_key_hints_name_the_right_variable() {
        let msg = |url: Option<&str>| match build_provider(&resolve(&openai(url)).unwrap()) {
            Ok(_) => panic!("expected an error"),
            Err(e) => e.to_string(),
        };
        let grok = msg(Some(XAI_BASE_URL));
        assert!(
            grok.contains("XAI_API_KEY") && grok.contains("[keys]"),
            "{grok}"
        );
        assert!(!grok.contains("OPENAI_API_KEY"), "{grok}");
        assert!(msg(None).contains("OPENAI_API_KEY"));
        assert!(msg(Some("https://api.deepseek.com/v1")).contains("GLIDE_API_KEY"));
    }

    #[test]
    fn keys_table_parses_and_is_redacted() {
        let c = parse("[model]\nprovider = \"openai\"\nmodel = \"grok-4\"\nbase_url = \"https://api.x.ai/v1\"\n[keys]\nxai = \"xai-secret\"\ngemini = \"\"\n").unwrap();
        assert_eq!(c.keys.get(KeyPreset::Xai), Some("xai-secret"));
        assert_eq!(c.keys.get(KeyPreset::Gemini), None, "empty = none");
        assert_eq!(c.model.keys, c.keys);
        assert_eq!(
            resolve(&c.model).unwrap().api_key.as_deref(),
            Some("xai-secret")
        );
        let dbg = format!("{c:?}");
        assert!(!dbg.contains("xai-secret"), "{dbg}");
    }

    #[test]
    fn parses_toml_file() {
        let dir = std::env::temp_dir().join(format!("glide-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.toml");
        std::fs::write(
            &p,
            "[model]\nprovider = \"anthropic\"\n\n[safety]\nmax_steps = 5\nconfirm_words = [\"wire\"]\n",
        )
        .unwrap();
        let c = load(Some(&p)).unwrap();
        assert_eq!(c.model.provider, Provider::Anthropic);
        assert_eq!(c.safety.max_steps, 5);
        assert_eq!(c.safety.confirm_words, Some(vec!["wire".to_string()]));
        assert!(c.safety.remember_portal_permission, "defaults to true");
        assert!(c.gui.a11y, "[gui] a11y defaults to true");
        std::fs::write(&p, "[safety]\nremember_portal_permission = false\n").unwrap();
        assert!(!load(Some(&p)).unwrap().safety.remember_portal_permission);
        assert!(load(Some(&dir.join("missing.toml"))).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
