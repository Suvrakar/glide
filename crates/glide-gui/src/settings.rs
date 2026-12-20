//! The Settings form and its validation.
use crate::host::{KeyInput, ProviderKind, Settings, SettingsUpdate};
use std::collections::HashMap;

pub const MAX_STEPS_LIMIT: u32 = 200;

/// A key being edited in one provider's row. Starts empty: saved keys are
/// never loaded into the app.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct KeyEdit {
    /// A new key (masked in the UI); empty = keep the saved one.
    pub key: String,
    /// Remove the saved key.
    pub clear: bool,
}

/// What the user is editing.
#[derive(Clone, PartialEq, Eq)]
pub struct SettingsForm {
    /// The provider runs use ("Use this provider").
    pub provider: ProviderKind,
    pub model: String,
    pub base_url: String,
    /// One entry per provider that takes a key.
    pub keys: HashMap<ProviderKind, KeyEdit>,
    pub a11y: bool,
    pub max_steps: u32,
    saved: Settings,
}

impl std::fmt::Debug for SettingsForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let typed: Vec<ProviderKind> = ProviderKind::ALL
            .into_iter()
            .filter(|k| self.keys.get(k).is_some_and(|e| !e.key.is_empty()))
            .collect();
        f.debug_struct("SettingsForm")
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("base_url", &self.base_url)
            .field("new keys for", &typed)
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
            keys: ProviderKind::ALL
                .into_iter()
                .filter(|k| k.takes_key())
                .map(|k| (k, KeyEdit::default()))
                .collect(),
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

    /// The chosen provider is at a URL of the user's own (not its default):
    /// its key is then stored with `[model]`, not in `[keys]`.
    fn custom_url(&self) -> bool {
        let u = self.base_url.trim().trim_end_matches('/');
        !u.is_empty()
            && !u.eq_ignore_ascii_case(self.provider.default_base_url().trim_end_matches('/'))
    }

    /// A saved key that would still be used for `k`.
    pub fn saved_key_usable_for(&self, k: ProviderKind) -> bool {
        if k == self.provider && self.custom_url() {
            self.saved.has_saved_key
                && self.saved.provider == k
                && self.base_url.trim() == self.saved.base_url.trim()
        } else {
            self.saved.saved_keys.contains(&k)
        }
    }

    /// A saved key that would still be used for the chosen provider.
    pub fn saved_key_usable(&self) -> bool {
        self.saved_key_usable_for(self.provider)
    }

    /// What happens to `k`'s key.
    pub fn key_input(&self, k: ProviderKind) -> KeyInput {
        let Some(e) = self.keys.get(&k).filter(|_| k.takes_key()) else {
            return KeyInput::Keep;
        };
        let new_key = e.key.trim();
        if !new_key.is_empty() {
            KeyInput::Set(new_key.to_string())
        } else if e.clear {
            KeyInput::Clear
        } else {
            KeyInput::Keep
        }
    }

    fn has_key(&self, k: ProviderKind) -> bool {
        match self.key_input(k) {
            KeyInput::Set(_) => true,
            KeyInput::Keep => self.saved_key_usable_for(k),
            KeyInput::Clear => false,
        }
    }

    fn all_keys(&self) -> Vec<(ProviderKind, KeyInput)> {
        ProviderKind::ALL
            .into_iter()
            .filter(|k| k.takes_key())
            .map(|k| (k, self.key_input(k)))
            .collect()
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
        if self.provider.needs_key() && !self.has_key(self.provider) && !self.saved.env_key {
            return Err(format!("enter an API key for {}", self.provider.label()));
        }
        Ok(SettingsUpdate {
            provider: self.provider,
            model: (!model.is_empty()).then(|| model.to_string()),
            base_url: (self.provider.editable_url() && !url.is_empty()).then(|| url.to_string()),
            keys: self.all_keys(),
            a11y: self.a11y,
            max_steps: self.max_steps,
        })
    }

    /// What the Test button of `k`'s row sends: `k` with its own key (typed
    /// or saved) and, unless it is the chosen provider, its default model.
    pub fn test_update(&self, k: ProviderKind) -> Result<SettingsUpdate, String> {
        if k == self.provider {
            return self.validate();
        }
        if k.needs_key() && !self.has_key(k) {
            return Err(format!("enter an API key for {} first", k.label()));
        }
        Ok(SettingsUpdate {
            provider: k,
            model: k.default_model().map(String::from),
            base_url: None,
            keys: vec![(k, self.key_input(k))],
            a11y: self.a11y,
            max_steps: self.max_steps.clamp(1, MAX_STEPS_LIMIT),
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
            saved_keys: if key { vec![p] } else { vec![] },
            ..Settings::default()
        }
    }

    fn type_key(f: &mut SettingsForm, k: ProviderKind, key: &str) {
        f.keys.get_mut(&k).unwrap().key = key.into();
    }

    #[test]
    fn openai_needs_a_key() {
        let mut f = SettingsForm::from_settings(&saved(ProviderKind::Ollama, false));
        f.set_provider(ProviderKind::Openai);
        assert_eq!(f.model, "gpt-4.1-mini");
        f.model = "gpt-4o".into();
        assert!(f.validate().unwrap_err().starts_with("enter an API key"));
        type_key(&mut f, ProviderKind::Openai, " sk-1 ");
        let u = f.validate().unwrap();
        assert_eq!(
            u.key_for(ProviderKind::Openai),
            &KeyInput::Set("sk-1".into())
        );
        assert_eq!(u.key_for(ProviderKind::Gemini), &KeyInput::Keep);
        assert_eq!(u.base_url, None);
    }

    #[test]
    fn keys_are_per_provider() {
        let mut s = saved(ProviderKind::Gemini, true);
        s.saved_keys = vec![ProviderKind::Gemini, ProviderKind::Xai];
        let mut f = SettingsForm::from_settings(&s);
        type_key(&mut f, ProviderKind::Openai, "sk-openai");
        f.keys.get_mut(&ProviderKind::Anthropic).unwrap().clear = true;
        let u = f.validate().unwrap();
        assert_eq!(u.provider, ProviderKind::Gemini);
        assert_eq!(u.key_for(ProviderKind::Gemini), &KeyInput::Keep);
        assert_eq!(
            u.key_for(ProviderKind::Openai),
            &KeyInput::Set("sk-openai".into())
        );
        assert_eq!(u.key_for(ProviderKind::Anthropic), &KeyInput::Clear);
        assert_eq!(u.key_for(ProviderKind::Xai), &KeyInput::Keep);
        assert_eq!(u.key_for(ProviderKind::Ollama), &KeyInput::Keep);
        // Switching to Grok uses its own saved key; no new one needed.
        f.set_provider(ProviderKind::Xai);
        assert_eq!(f.model, "grok-4");
        assert!(f.validate().is_ok());
        // OpenAI now has a typed key too.
        f.set_provider(ProviderKind::Openai);
        assert!(f.validate().is_ok());
    }

    #[test]
    fn test_button_uses_only_that_providers_key() {
        let mut f = SettingsForm::from_settings(&saved(ProviderKind::Gemini, true));
        assert!(f.test_update(ProviderKind::Xai).is_err(), "no Grok key yet");
        type_key(&mut f, ProviderKind::Xai, "xai-k");
        let u = f.test_update(ProviderKind::Xai).unwrap();
        assert_eq!(u.provider, ProviderKind::Xai);
        assert_eq!(u.model.as_deref(), Some("grok-4"), "its default model");
        assert_eq!(
            u.keys,
            vec![(ProviderKind::Xai, KeyInput::Set("xai-k".into()))]
        );
        let g = f.test_update(ProviderKind::Gemini).unwrap();
        assert_eq!(g.provider, ProviderKind::Gemini);
        assert_eq!(
            g.model.as_deref(),
            Some("m1"),
            "the chosen provider's model"
        );
        assert!(
            f.test_update(ProviderKind::Anthropic).is_ok(),
            "Claude may use ant auth login"
        );
    }

    #[test]
    fn saved_key_for_a_custom_url_counts_only_for_that_url() {
        let mut s = saved(ProviderKind::Openai, true);
        s.saved_keys.clear();
        s.base_url = "https://api.deepseek.com/v1".into();
        let mut f = SettingsForm::from_settings(&s);
        assert_eq!(
            f.validate().unwrap().key_for(ProviderKind::Openai),
            &KeyInput::Keep
        );
        f.base_url = "https://proxy.example".into();
        assert!(f.validate().is_err());
        f.base_url.clear();
        assert!(f.validate().is_err(), "api.openai.com has no saved key");
        let mut gem = saved(ProviderKind::Gemini, true);
        gem.saved_keys.clear();
        gem.has_saved_key = false;
        gem.env_key = true;
        assert!(SettingsForm::from_settings(&gem).validate().is_ok());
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
    fn debug_hides_keys() {
        let mut f = SettingsForm::from_settings(&Settings::default());
        type_key(&mut f, ProviderKind::Gemini, "sk-secret");
        type_key(&mut f, ProviderKind::Xai, "xai-secret");
        let d = format!("{f:?}");
        assert!(!d.contains("sk-secret") && !d.contains("xai-secret"), "{d}");
        assert!(!format!("{:?}", f.validate()).contains("secret"));
    }
}
