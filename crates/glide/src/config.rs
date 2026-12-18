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

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct ModelConfig {
    pub provider: Provider,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SafetyConfig {
    pub confirm_words: Option<Vec<String>>,
    pub max_steps: u32,
}

impl Default for SafetyConfig {
    fn default() -> Self {
        SafetyConfig {
            confirm_words: None,
            max_steps: 30,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    pub model: ModelConfig,
    pub safety: SafetyConfig,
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

pub fn default_config_path() -> Option<PathBuf> {
    dirs().map(|d| d.config_dir().join("config.toml"))
}

pub fn load(path: Option<&Path>) -> Result<Config> {
    let (path, required) = match path {
        Some(p) => (p.to_path_buf(), true),
        None => match default_config_path() {
            Some(p) => (p, false),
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
    toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

fn glide_key() -> Option<String> {
    std::env::var("GLIDE_API_KEY")
        .ok()
        .filter(|k| !k.is_empty())
}

fn env_key(var: &str) -> Option<String> {
    glide_key().or_else(|| std::env::var(var).ok().filter(|k| !k.is_empty()))
}

pub fn resolve(cfg: &ModelConfig) -> Result<Resolved> {
    let need_model = |name: &str| {
        cfg.model.clone().ok_or_else(|| {
            anyhow!(
                "provider {name} needs a model: pass --model <name> or set model in config.toml"
            )
        })
    };
    let (model, base_url, api_key) = match cfg.provider {
        Provider::Ollama => (
            cfg.model.clone().unwrap_or_else(|| "qwen2.5vl:7b".into()),
            cfg.base_url
                .clone()
                .unwrap_or_else(|| "http://localhost:11434/v1".into()),
            cfg.api_key.clone(),
        ),
        Provider::Openai => (
            need_model("openai")?,
            cfg.base_url
                .clone()
                .unwrap_or_else(|| "https://api.openai.com/v1".into()),
            cfg.api_key.clone().or_else(|| env_key("OPENAI_API_KEY")),
        ),
        Provider::Anthropic => (
            cfg.model
                .clone()
                .unwrap_or_else(|| DEFAULT_CLAUDE_MODEL.into()),
            cfg.base_url.clone().unwrap_or_default(),
            cfg.api_key.clone().or_else(glide_key),
        ),
        Provider::Gemini => (
            need_model("gemini")?,
            cfg.base_url
                .clone()
                .unwrap_or_else(|| GEMINI_BASE_URL.into()),
            cfg.api_key.clone().or_else(|| env_key("GEMINI_API_KEY")),
        ),
    };
    Ok(Resolved {
        provider: cfg.provider,
        model,
        base_url,
        api_key,
    })
}

pub fn build_provider(r: &Resolved) -> Result<Box<dyn ModelProvider>> {
    Ok(match r.provider {
        Provider::Ollama | Provider::Openai => {
            if r.provider == Provider::Openai && r.api_key.is_none() {
                bail!(
                    "no API key: set OPENAI_API_KEY (or GLIDE_API_KEY), or api_key in config.toml"
                );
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
                    .map_err(|e| anyhow!("{e}. Run `ant auth login` or set ANTHROPIC_API_KEY"))?,
            ),
        },
        Provider::Gemini => {
            let key = r
                .api_key
                .clone()
                .ok_or_else(|| anyhow!("no API key: set GEMINI_API_KEY (or GLIDE_API_KEY)"))?;
            Box::new(Gemini::new(&r.base_url, key, &r.model))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mc(provider: Provider) -> ModelConfig {
        ModelConfig {
            provider,
            model: None,
            base_url: None,
            api_key: None,
        }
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
        assert!(load(Some(&dir.join("missing.toml"))).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
