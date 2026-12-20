//! The Settings form and its validation.
use crate::host::{KeyInput, ProviderKind, Settings, SettingsUpdate};

pub const MAX_STEPS_LIMIT: u32 = 200;

/// What the user is editing. The key field starts empty: the saved key is
/// never loaded into the app.
#[derive(Clone, PartialEq, Eq)]
pub struct SettingsForm {
    pub provider: ProviderKind,
    pub model: String,
    pub base_url: String,
    /// A new key (masked in the UI); empty = keep the saved one.
    pub key: String,
    pub clear_key: bool,
    pub a11y: bool,
    pub max_steps: u32,
    saved: Settings,
}

impl std::fmt::Debug for SettingsForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsForm")
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("base_url", &self.base_url)
            .field("key", &if self.key.is_empty() { "" } else { "***" })
            .field("clear_key", &self.clear_key)
            .finish_non_exhaustive()
    }
}

fn is_http_url(s: &str) -> bool {
    let l = s.trim().to_ascii_lowercase();
    (l.starts_with("http://") || l.starts_with("https://")) && l.len() > "https://".len()
}

impl SettingsForm {
    pub fn from_settings(s: &Settings) -> SettingsForm {
        SettingsForm {
            provider: s.provider,
            model: s.model.clone(),
            base_url: s.base_url.clone(),
            key: String::new(),
            clear_key: false,
            a11y: s.a11y,
            max_steps: s.max_steps,
            saved: s.clone(),
        }
    }

    /// Switching provider resets the model and URL to the new provider's defaults.
    pub fn set_provider(&mut self, p: ProviderKind) {
        if p == self.provider {
            return;
        }
        self.provider = p;
        if p == self.saved.provider {
            self.model = self.saved.model.clone();
            self.base_url = self.saved.base_url.clone();
        } else {
            self.model = p.default_model().unwrap_or_default().to_string();
            self.base_url = String::new();
        }
    }

    /// A saved key that would still be used (same provider and URL).
    pub fn saved_key_usable(&self) -> bool {
        self.saved.has_saved_key
            && self.provider == self.saved.provider
            && self.base_url.trim() == self.saved.base_url.trim()
    }

    pub fn validate(&self) -> Result<SettingsUpdate, String> {
        let model = self.model.trim();
        if model.is_empty() && self.provider.default_model().is_none() {
            return Err("enter a model name (a vision model)".into());
        }
        let url = self.base_url.trim();
        if !url.is_empty() && !is_http_url(url) {
            return Err("the base URL must start with http:// or https://".into());
        }
        if !(1..=MAX_STEPS_LIMIT).contains(&self.max_steps) {
            return Err(format!("max steps must be 1-{MAX_STEPS_LIMIT}"));
        }
        let new_key = self.key.trim();
        let key = if !self.provider.takes_key() {
            KeyInput::Keep
        } else if !new_key.is_empty() {
            KeyInput::Set(new_key.to_string())
        } else if self.clear_key {
            KeyInput::Clear
        } else {
            KeyInput::Keep
        };
        let has_key = match &key {
            KeyInput::Set(_) => true,
            KeyInput::Keep => self.saved_key_usable(),
            KeyInput::Clear => false,
        };
        if self.provider.needs_key() && !has_key && !self.saved.env_key {
            return Err("enter an API key".into());
        }
        Ok(SettingsUpdate {
            provider: self.provider,
            model: (!model.is_empty()).then(|| model.to_string()),
            base_url: (!url.is_empty()).then(|| url.to_string()),
            key,
            a11y: self.a11y,
            max_steps: self.max_steps,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(p: ProviderKind, key: bool) -> Settings {
        Settings {
            provider: p,
            model: "m1".into(),
            has_saved_key: key,
            ..Settings::default()
        }
    }

    #[test]
    fn openai_needs_model_and_key() {
        let mut f = SettingsForm::from_settings(&saved(ProviderKind::Ollama, false));
        f.set_provider(ProviderKind::Openai);
        assert_eq!(f.model, "");
        assert_eq!(
            f.validate().unwrap_err(),
            "enter a model name (a vision model)"
        );
        f.model = "gpt-4o".into();
        assert_eq!(f.validate().unwrap_err(), "enter an API key");
        f.key = " sk-1 ".into();
        let u = f.validate().unwrap();
        assert_eq!(u.key, KeyInput::Set("sk-1".into()));
        assert_eq!(u.base_url, None);
    }

    #[test]
    fn saved_key_counts_only_for_same_provider_and_url() {
        let mut f = SettingsForm::from_settings(&saved(ProviderKind::Gemini, true));
        assert_eq!(f.validate().unwrap().key, KeyInput::Keep);
        f.base_url = "https://proxy.example".into();
        assert!(f.validate().is_err());
        f.base_url.clear();
        f.clear_key = true;
        assert!(f.validate().is_err(), "Gemini without a key");
        let mut env = saved(ProviderKind::Gemini, false);
        env.env_key = true;
        assert!(SettingsForm::from_settings(&env).validate().is_ok());
    }

    #[test]
    fn provider_switch_uses_defaults_and_back_restores() {
        let mut f = SettingsForm::from_settings(&saved(ProviderKind::Gemini, true));
        f.set_provider(ProviderKind::Anthropic);
        assert_eq!(f.model, "claude-opus-5-5");
        assert!(f.validate().is_ok(), "Claude may use ant auth login");
        f.set_provider(ProviderKind::Gemini);
        assert_eq!(f.model, "m1");
        f.set_provider(ProviderKind::Ollama);
        let u = f.validate().unwrap();
        assert_eq!(u.key, KeyInput::Keep);
        assert_eq!(u.model.as_deref(), Some("qwen2.5vl:7b"));
    }

    #[test]
    fn validates_url_and_steps() {
        let mut f = SettingsForm::from_settings(&saved(ProviderKind::Ollama, false));
        f.base_url = "ftp://x".into();
        assert!(f.validate().is_err());
        f.base_url = "http://localhost:11434/v1".into();
        f.max_steps = 0;
        assert!(f.validate().is_err());
        f.max_steps = 201;
        assert!(f.validate().is_err());
        f.max_steps = 200;
        assert!(f.validate().is_ok());
    }

    #[test]
    fn debug_hides_key() {
        let mut f = SettingsForm::from_settings(&Settings::default());
        f.key = "sk-secret".into();
        assert!(!format!("{f:?}").contains("sk-secret"));
    }
}
