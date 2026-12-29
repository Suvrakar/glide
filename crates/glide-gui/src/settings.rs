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
    /// The OpenAI endpoint the OpenAI row's typed key was typed for (see
    /// [`SettingsForm::sync`]); empty = api.openai.com.
    openai_url: String,
}

/// Lowercase, no trailing slash; the provider's default URL becomes "".
fn norm_url(k: ProviderKind, url: &str) -> String {
    let n = |u: &str| u.trim().trim_end_matches('/').to_ascii_lowercase();
    let u = n(url);
    if u == n(k.default_base_url()) {
        String::new()
    } else {
        u
    }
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
            openai_url: if s.provider == ProviderKind::Openai {
                norm_url(ProviderKind::Openai, &s.base_url)
            } else {
                String::new()
            },
        }
    }

    /// Where the OpenAI row's key would be sent: the URL field while OpenAI
    /// is the chosen provider, otherwise api.openai.com ("").
    fn openai_endpoint(&self) -> String {
        if self.provider == ProviderKind::Openai {
            norm_url(ProviderKind::Openai, &self.base_url)
        } else {
            String::new()
        }
    }

    /// Call after every edit. A key typed into the OpenAI row belongs to the
    /// URL it was typed for: when that changes (a new base URL, or switching
    /// provider, which resets it), the typed key is dropped.
    pub fn sync(&mut self) {
        let ep = self.openai_endpoint();
        if ep != self.openai_url {
            if let Some(e) = self.keys.get_mut(&ProviderKind::Openai) {
                e.key.clear();
                e.clear = false;
            }
            self.openai_url = ep;
        }
    }

    /// The `[keys]` slot `k`'s key goes to; `None` = the chosen provider at
    /// a URL of the user's own (stored with `[model]`).
    fn slot(&self, k: ProviderKind) -> Option<ProviderKind> {
        if k != self.provider || !k.editable_url() {
            return Some(k).filter(|k| k.takes_key());
        }
        let xai = norm_url(ProviderKind::Openai, ProviderKind::Xai.default_base_url());
        match norm_url(k, &self.base_url) {
            u if u.is_empty() && k.takes_key() => Some(k),
            u if k == ProviderKind::Openai && u == xai => Some(ProviderKind::Xai),
            _ => None,
        }
    }

    /// OpenAI at xAI's URL is the Grok preset: same provider, same key slot.
    fn normalized(&self) -> SettingsForm {
        let mut f = self.clone();
        if f.provider == ProviderKind::Openai
            && f.slot(ProviderKind::Openai) == Some(ProviderKind::Xai)
        {
            let typed_here = f.openai_url == f.openai_endpoint();
            let openai = f.keys.remove(&ProviderKind::Openai).unwrap_or_default();
            let xai = f.keys.entry(ProviderKind::Xai).or_default();
            if typed_here && xai.key.trim().is_empty() && !openai.key.trim().is_empty() {
                xai.key = openai.key;
            }
            f.keys.insert(ProviderKind::Openai, KeyEdit::default());
            f.provider = ProviderKind::Xai;
            f.base_url.clear();
            f.openai_url.clear();
            if f.model.trim().is_empty() {
                f.model = ProviderKind::Xai.default_model().unwrap_or_default().into();
            }
        }
        f
    }

    /// Refuses a typed OpenAI key whose URL changed since it was typed.
    fn check_openai_key(&self) -> Result<(), String> {
        let typed = self
            .keys
            .get(&ProviderKind::Openai)
            .is_some_and(|e| !e.key.trim().is_empty());
        if typed && self.openai_endpoint() != self.openai_url {
            return Err("the OpenAI key was typed for another base URL: enter it again".into());
        }
        Ok(())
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
        self.sync();
    }

    /// A saved key that would still be used for `k`.
    pub fn saved_key_usable_for(&self, k: ProviderKind) -> bool {
        match self.slot(k) {
            Some(slot) => self.saved.saved_keys.contains(&slot),
            None => {
                self.saved.has_saved_key
                    && self.saved.provider == k
                    && norm_url(k, &self.base_url) == norm_url(k, &self.saved.base_url)
            }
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

    /// The update Save writes (OpenAI at xAI's URL becomes Grok).
    pub fn validate(&self) -> Result<SettingsUpdate, String> {
        self.check_openai_key()?;
        self.normalized().validate_normalized()
    }

    fn validate_normalized(&self) -> Result<SettingsUpdate, String> {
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
        self.check_openai_key()?;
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

    const DEEPSEEK: &str = "https://api.deepseek.com/v1";

    #[test]
    fn openai_row_with_the_xai_url_is_grok() {
        // Case A: the key must land in the xAI slot, never the OpenAI one.
        let mut f = SettingsForm::from_settings(&saved(ProviderKind::Gemini, true));
        f.set_provider(ProviderKind::Openai);
        f.base_url = "https://API.x.ai/v1/".into();
        f.sync();
        type_key(&mut f, ProviderKind::Openai, "xai-k");
        f.model = "grok-4".into();
        let u = f.validate().unwrap();
        assert_eq!(u.provider, ProviderKind::Xai);
        assert_eq!(u.base_url, None);
        assert_eq!(u.model.as_deref(), Some("grok-4"));
        assert_eq!(u.key_for(ProviderKind::Xai), &KeyInput::Set("xai-k".into()));
        assert_eq!(u.key_for(ProviderKind::Openai), &KeyInput::Keep);
        let t = f.test_update(ProviderKind::Openai).unwrap();
        assert_eq!(t.provider, ProviderKind::Xai, "the row's own endpoint");
        assert_eq!(t.key_for(ProviderKind::Openai), &KeyInput::Keep);
    }

    #[test]
    fn a_custom_url_key_never_moves_to_api_openai_com() {
        // Case B: key typed for a custom URL, then the provider is switched.
        let mut f = SettingsForm::from_settings(&saved(ProviderKind::Gemini, true));
        f.set_provider(ProviderKind::Openai);
        f.base_url = DEEPSEEK.into();
        f.sync();
        type_key(&mut f, ProviderKind::Openai, "ds-k");
        // Row Test while active: the custom URL, with its key.
        let t = f.test_update(ProviderKind::Openai).unwrap();
        assert_eq!(t.base_url.as_deref(), Some(DEEPSEEK));
        assert_eq!(
            t.key_for(ProviderKind::Openai),
            &KeyInput::Set("ds-k".into())
        );
        f.set_provider(ProviderKind::Gemini);
        assert_eq!(f.keys[&ProviderKind::Openai].key, "", "typed key cleared");
        let u = f.validate().unwrap();
        assert_eq!(u.key_for(ProviderKind::Openai), &KeyInput::Keep);
        assert!(
            f.test_update(ProviderKind::Openai).is_err(),
            "no key for api.openai.com: nothing is sent"
        );
    }

    #[test]
    fn changing_the_url_drops_the_typed_openai_key() {
        let mut f = SettingsForm::from_settings(&saved(ProviderKind::Openai, false));
        f.base_url = DEEPSEEK.into();
        f.sync();
        type_key(&mut f, ProviderKind::Openai, "ds-k");
        f.base_url.clear();
        // Not synced yet: refused rather than sent to the wrong host.
        assert!(f.validate().unwrap_err().contains("enter it again"));
        assert!(f.test_update(ProviderKind::Openai).is_err());
        f.sync();
        assert_eq!(f.keys[&ProviderKind::Openai].key, "");
        // A key typed for the default URL stays when switching away.
        type_key(&mut f, ProviderKind::Openai, "sk-openai");
        f.set_provider(ProviderKind::Gemini);
        assert_eq!(f.keys[&ProviderKind::Openai].key, "sk-openai");
        let t = f.test_update(ProviderKind::Openai).unwrap();
        assert_eq!(
            (t.provider, t.base_url.as_deref()),
            (ProviderKind::Openai, None)
        );
    }

    #[test]
    fn saved_xai_key_counts_for_the_openai_row_at_the_xai_url() {
        let mut s = saved(ProviderKind::Gemini, true);
        s.saved_keys = vec![ProviderKind::Gemini, ProviderKind::Xai];
        let mut f = SettingsForm::from_settings(&s);
        f.set_provider(ProviderKind::Openai);
        f.base_url = "https://api.x.ai/v1".into();
        f.sync();
        assert!(f.saved_key_usable(), "the Grok key");
        assert!(f.validate().is_ok());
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
