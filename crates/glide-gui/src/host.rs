//! What the app needs from the `glide` binary (config, backends, the model,
//! the audit log). Injected so this crate never depends on the binary and
//! runs can be tested with fakes.
use glide_a11y::A11yProvider;
use glide_capture::Capturer;
use glide_input::InputDriver;
use glide_models::ModelProvider;
use glide_safety::{AuditLog, Policy};
use std::path::PathBuf;

/// The model providers the app lists. `Xai` is xAI Grok through its
/// OpenAI-compatible API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProviderKind {
    Gemini,
    Xai,
    Anthropic,
    Openai,
    Ollama,
}

impl ProviderKind {
    pub const ALL: [ProviderKind; 5] = [
        ProviderKind::Gemini,
        ProviderKind::Xai,
        ProviderKind::Anthropic,
        ProviderKind::Openai,
        ProviderKind::Ollama,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ProviderKind::Gemini => "Google Gemini (free tier)",
            ProviderKind::Xai => "xAI Grok",
            ProviderKind::Anthropic => "Anthropic Claude",
            ProviderKind::Openai => "OpenAI (or another OpenAI-compatible API)",
            ProviderKind::Ollama => "Local Ollama (no key)",
        }
    }

    /// The model a provider starts with; `None` = the user must name one.
    pub fn default_model(self) -> Option<&'static str> {
        match self {
            ProviderKind::Gemini => Some("gemini-3-flash-preview"),
            ProviderKind::Xai => Some("grok-4"),
            ProviderKind::Anthropic => Some(glide_models::DEFAULT_CLAUDE_MODEL),
            ProviderKind::Openai => Some("gpt-4.1-mini"),
            ProviderKind::Ollama => Some("qwen2.5vl:7b"),
        }
    }

    /// The base URL used when none is set (shown as a hint).
    pub fn default_base_url(self) -> &'static str {
        match self {
            ProviderKind::Gemini => glide_models::GEMINI_BASE_URL,
            ProviderKind::Xai => "https://api.x.ai/v1",
            ProviderKind::Anthropic => "https://api.anthropic.com",
            ProviderKind::Openai => "https://api.openai.com/v1",
            ProviderKind::Ollama => "http://localhost:11434/v1",
        }
    }

    /// Whether the base URL can be changed in the app.
    pub fn editable_url(self) -> bool {
        matches!(self, ProviderKind::Openai | ProviderKind::Ollama)
    }

    /// Where to get a key.
    pub fn key_url(self) -> Option<&'static str> {
        match self {
            ProviderKind::Gemini => Some("https://aistudio.google.com/apikey"),
            ProviderKind::Xai => Some("https://console.x.ai"),
            ProviderKind::Anthropic => Some("https://console.anthropic.com"),
            ProviderKind::Openai => Some("https://platform.openai.com/api-keys"),
            ProviderKind::Ollama => None,
        }
    }

    /// A run fails without a key (Claude can fall back to `ant auth login`).
    pub fn needs_key(self) -> bool {
        matches!(
            self,
            ProviderKind::Gemini | ProviderKind::Xai | ProviderKind::Openai
        )
    }

    /// Whether the app asks for a key at all.
    pub fn takes_key(self) -> bool {
        self != ProviderKind::Ollama
    }
}

/// The saved settings, as the app shows them. Never holds the API key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub provider: ProviderKind,
    /// Empty = the provider's default.
    pub model: String,
    /// Empty = the provider's default.
    pub base_url: String,
    /// A saved key would be used for the chosen provider (`[model] api_key`
    /// or its `[keys]` entry).
    pub has_saved_key: bool,
    /// Providers with a saved key for their own endpoint (`[keys]`).
    pub saved_keys: Vec<ProviderKind>,
    /// The key also comes from the environment (e.g. `GLIDE_API_KEY`), which overrides the file.
    pub env_key: bool,
    /// `[gui] a11y`.
    pub a11y: bool,
    /// `[safety] max_steps`.
    pub max_steps: u32,
    /// `preset = "offline"`.
    pub offline: bool,
    /// The config file (None: no config directory).
    pub config_path: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            provider: ProviderKind::Ollama,
            model: String::new(),
            base_url: String::new(),
            has_saved_key: false,
            saved_keys: Vec::new(),
            env_key: false,
            a11y: true,
            max_steps: 30,
            offline: false,
            config_path: None,
        }
    }
}

/// What to do with the saved API key.
#[derive(Clone, PartialEq, Eq)]
pub enum KeyInput {
    /// Keep the saved key (dropped if the provider or URL changed).
    Keep,
    Set(String),
    Clear,
}

impl std::fmt::Debug for KeyInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeyInput::Keep => f.write_str("Keep"),
            KeyInput::Set(_) => f.write_str("Set(\"***\")"),
            KeyInput::Clear => f.write_str("Clear"),
        }
    }
}

/// Validated settings to test or save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsUpdate {
    pub provider: ProviderKind,
    /// `None` = the provider's default.
    pub model: Option<String>,
    /// `None` = the provider's default.
    pub base_url: Option<String>,
    /// Key changes per provider; providers not listed keep theirs.
    pub keys: Vec<(ProviderKind, KeyInput)>,
    pub a11y: bool,
    pub max_steps: u32,
}

impl SettingsUpdate {
    /// What happens to `k`'s key.
    pub fn key_for(&self, k: ProviderKind) -> &KeyInput {
        self.keys
            .iter()
            .find(|(p, _)| *p == k)
            .map_or(&KeyInput::Keep, |(_, i)| i)
    }
}

/// Whether a run needs a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelNeed {
    /// `glide do`: the run fails without one.
    Required,
    /// Skill healing: used if it can be prepared, else the run goes on without.
    Optional,
    None,
}

/// What a run asks the host to open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunNeeds {
    /// No real input: the input driver only records.
    pub dry_run: bool,
    /// Capture the screen (a skill with no screen steps needs none).
    pub screen: bool,
    pub model: ModelNeed,
    /// Read the accessibility tree.
    pub a11y: bool,
}

/// Everything one run uses, opened by the host on the run's own thread.
pub struct RunKit {
    pub capturer: Box<dyn Capturer>,
    /// A recording driver for dry runs.
    pub input: Box<dyn InputDriver>,
    pub model: Option<Box<dyn ModelProvider>>,
    pub policy: Policy,
    pub audit: Option<AuditLog>,
    pub a11y: Option<Box<dyn A11yProvider>>,
    pub wayland_session: bool,
    /// e.g. "Gemini / gemini-2.5-flash".
    pub label: String,
    /// Notes shown above the steps (audit log path, offline mode, warnings).
    pub notes: Vec<String>,
}

/// The binary's side of the app.
pub trait Host: Send + Sync + 'static {
    /// The saved settings (never the key).
    fn settings(&self) -> Result<Settings, String>;
    /// Saves with the same owner-only writer as `glide setup`; returns a message.
    fn save_settings(&self, u: &SettingsUpdate) -> Result<String, String>;
    /// One tiny text-only request with these settings; blocking.
    fn test_model(&self, u: &SettingsUpdate) -> Result<String, String>;
    /// Opens the model, backends, policy and audit log for one run. Called on
    /// the run's thread, so nothing here has to be `Send`.
    fn open_run(&self, needs: &RunNeeds) -> Result<RunKit, String>;
    /// Where skills are listed from, in order.
    fn skill_dirs(&self) -> Vec<PathBuf>;
    /// `[voice]` settings for the 🎤 button (cheap: reads the config and
    /// checks the model file exists; never downloads).
    fn voice_setup(&self) -> Result<crate::voice::VoiceSetup, String> {
        Err("voice input is not set up".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_input_debug_is_redacted() {
        let u = SettingsUpdate {
            provider: ProviderKind::Gemini,
            model: None,
            base_url: None,
            keys: vec![(ProviderKind::Xai, KeyInput::Set("sk-secret".into()))],
            a11y: true,
            max_steps: 5,
        };
        assert!(!format!("{u:?}").contains("sk-secret"));
    }

    #[test]
    fn provider_defaults() {
        assert_eq!(
            ProviderKind::Gemini.default_model(),
            Some("gemini-3-flash-preview")
        );
        assert_eq!(ProviderKind::Xai.default_model(), Some("grok-4"));
        assert_eq!(ProviderKind::Xai.default_base_url(), "https://api.x.ai/v1");
        assert!(ProviderKind::Xai.needs_key() && !ProviderKind::Xai.editable_url());
        assert_eq!(
            ProviderKind::Anthropic.default_model(),
            Some("claude-opus-5-5")
        );
        assert_eq!(ProviderKind::Openai.default_model(), Some("gpt-4.1-mini"));
        assert_eq!(ProviderKind::Ollama.default_model(), Some("qwen2.5vl:7b"));
        assert!(ProviderKind::Gemini.needs_key() && !ProviderKind::Anthropic.needs_key());
        assert!(!ProviderKind::Ollama.takes_key());
    }
}
