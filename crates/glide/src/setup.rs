//! `glide setup` (first-time wizard) and the config writer it shares with the
//! desktop app: `[model]` (and a few app settings) are merged into the config
//! file with comments and other sections kept, and the file is written
//! owner-only (0600 on Unix). The API key is never printed.
use crate::config::{self, ModelConfig, Provider};
use anyhow::{anyhow, bail, Context, Result};
use std::path::Path;

/// The model each provider starts with; `None` = the user must name one.
pub fn default_model(p: Provider) -> Option<&'static str> {
    match p {
        Provider::Gemini => Some("gemini-2.5-flash"),
        Provider::Anthropic => Some(glide_models::DEFAULT_CLAUDE_MODEL),
        Provider::Openai => None,
        Provider::Ollama => Some("qwen2.5vl:7b"),
    }
}

/// The default base URL offered for a provider (`None`: the provider's own).
pub fn default_base_url(p: Provider) -> Option<&'static str> {
    match p {
        Provider::Openai => Some("https://api.openai.com/v1"),
        Provider::Ollama => Some("http://localhost:11434/v1"),
        Provider::Gemini | Provider::Anthropic => None,
    }
}

/// `provider = "…"` in config.toml.
pub fn provider_name(p: Provider) -> &'static str {
    match p {
        Provider::Ollama => "ollama",
        Provider::Openai => "openai",
        Provider::Anthropic => "anthropic",
        Provider::Gemini => "gemini",
    }
}

/// What happens to `[model] api_key`.
#[derive(Clone, PartialEq, Eq)]
pub enum KeyChange {
    /// Keep the saved key, but only if the provider and base URL are unchanged
    /// (a key is never sent to a different provider); otherwise remove it.
    Keep,
    Set(String),
    Clear,
}

impl std::fmt::Debug for KeyChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeyChange::Keep => f.write_str("Keep"),
            KeyChange::Set(_) => f.write_str("Set(\"***\")"),
            KeyChange::Clear => f.write_str("Clear"),
        }
    }
}

/// New `[model]` settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelUpdate {
    pub provider: Provider,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub api_key: KeyChange,
}

/// Everything `glide setup` / the app's Settings may change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigUpdate {
    pub model: Option<ModelUpdate>,
    /// `[safety] max_steps`.
    pub max_steps: Option<u32>,
    /// `[gui] a11y`.
    pub gui_a11y: Option<bool>,
}

fn non_empty(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

/// Merges `u` into the TOML text of an existing config file (empty if none).
/// Comments, other sections and unknown keys are kept. Invalid TOML is an
/// error: the file is never replaced by a guess.
pub fn merge_config(existing: &str, u: &ConfigUpdate) -> Result<String> {
    use toml_edit::{value, DocumentMut, Item, Table};
    let mut doc: DocumentMut = existing
        .parse()
        .context("the config file is not valid TOML; fix or remove it first")?;

    fn table<'a>(doc: &'a mut DocumentMut, name: &str) -> Result<&'a mut Table> {
        if !doc.contains_key(name) {
            doc.insert(name, Item::Table(Table::new()));
        }
        doc[name]
            .as_table_mut()
            .ok_or_else(|| anyhow!("[{name}] in the config file is not a table"))
    }

    if let Some(m) = &u.model {
        let t = table(&mut doc, "model")?;
        let old_provider = t
            .get("provider")
            .and_then(|i| i.as_str())
            .unwrap_or("ollama")
            .to_string();
        let old_url = non_empty(t.get("base_url").and_then(|i| i.as_str())).map(str::to_string);
        let new_url = non_empty(m.base_url.as_deref()).map(str::to_string);
        t.insert("provider", value(provider_name(m.provider)));
        match non_empty(m.model.as_deref()) {
            Some(model) => {
                t.insert("model", value(model));
            }
            None => {
                t.remove("model");
            }
        }
        match &new_url {
            Some(url) => {
                t.insert("base_url", value(url.as_str()));
            }
            None => {
                t.remove("base_url");
            }
        }
        let same_endpoint = old_provider == provider_name(m.provider) && old_url == new_url;
        match &m.api_key {
            KeyChange::Set(k) if !k.trim().is_empty() => {
                t.insert("api_key", value(k.trim()));
            }
            KeyChange::Keep if same_endpoint => {}
            _ => {
                t.remove("api_key");
            }
        }
        // The offline preset only allows a local Ollama.
        if m.provider != Provider::Ollama {
            t.remove("preset");
        }
    }
    if let Some(n) = u.max_steps {
        table(&mut doc, "safety")?.insert("max_steps", value(i64::from(n)));
    }
    if let Some(on) = u.gui_a11y {
        table(&mut doc, "gui")?.insert("a11y", value(on));
    }
    let text = doc.to_string();
    // The result must still load as a Glide config.
    toml::from_str::<config::Config>(&text).context("internal: merged config does not parse")?;
    Ok(text)
}

/// Writes `text` to `path` readable by the owner only (0600 on Unix): a
/// sibling temp file created with that mode, synced, then renamed over the
/// target. Parent directories are created.
pub fn write_private(path: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    let name = path
        .file_name()
        .ok_or_else(|| anyhow!("{}: not a file path", path.display()))?;
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => std::path::PathBuf::from("."),
    };
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let tmp = dir.join(format!(
        ".{}.tmp-{}",
        name.to_string_lossy(),
        std::process::id()
    ));
    let _ = std::fs::remove_file(&tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let result = (|| -> Result<()> {
        let mut f = opts
            .open(&tmp)
            .with_context(|| format!("creating {}", tmp.display()))?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// Reads the config file (empty text if it doesn't exist), merges `u` and
/// writes it back owner-only. The one writer of `glide setup` and the app.
pub fn save_config(path: &Path, u: &ConfigUpdate) -> Result<()> {
    let existing = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(anyhow!(e).context(format!("reading {}", path.display()))),
    };
    let text = merge_config(&existing, u)?;
    write_private(path, &text)
}

/// The `[model]` settings a test or run would use after applying `m` to the
/// saved settings `old` (the same key rule as [`merge_config`]).
pub fn model_config_after(old: &ModelConfig, m: &ModelUpdate) -> ModelConfig {
    let new_url = non_empty(m.base_url.as_deref()).map(str::to_string);
    let old_url = non_empty(old.base_url.as_deref()).map(str::to_string);
    let same = old.provider == m.provider && old_url == new_url;
    let api_key = match &m.api_key {
        KeyChange::Set(k) if !k.trim().is_empty() => Some(k.trim().to_string()),
        KeyChange::Keep if same => old.api_key.clone().filter(|k| !k.is_empty()),
        _ => None,
    };
    ModelConfig {
        provider: m.provider,
        model: non_empty(m.model.as_deref()).map(str::to_string),
        base_url: new_url,
        api_key,
        preset: if m.provider == Provider::Ollama {
            old.preset
        } else {
            None
        },
    }
}

/// Sends one tiny request to check a model and key.
pub trait KeyTester {
    /// The model's (short, sanitized) reply, or a sanitized error.
    fn test(&self, m: &ModelConfig) -> Result<String>;
}

/// Tests with a real request: one text-only message, no screenshot.
pub struct RealTester;

impl KeyTester for RealTester {
    fn test(&self, m: &ModelConfig) -> Result<String> {
        test_model_blocking(m)
    }
}

/// Builds the provider exactly as a run would, but ignoring the environment
/// (so the key being set up is tested, not `GLIDE_API_KEY`), and sends one
/// text-only request on a private thread and runtime (callable from async
/// code and from the app). Errors never contain the key.
pub fn test_model_blocking(m: &ModelConfig) -> Result<String> {
    let m = m.clone();
    let key = m.api_key.clone().filter(|k| !k.is_empty());
    let joined = std::thread::spawn(move || -> Result<String> {
        let prepared = config::prepare_model_with(&m, false, &|_| None)?;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let req = glide_models::ModelRequest {
            system: "You are a connectivity check.".into(),
            messages: vec![glide_models::Message::user(vec![glide_models::Part::Text(
                "Reply with the single word OK.".into(),
            )])],
        };
        let reply = rt
            .block_on(async {
                tokio::time::timeout(
                    std::time::Duration::from_secs(90),
                    prepared.provider.complete(&req),
                )
                .await
            })
            .map_err(|_| anyhow!("no reply within 90 s"))?
            .map_err(|e| anyhow!("{e}"))?;
        Ok(glide_safety::sanitize(reply.trim(), 60))
    })
    .join()
    .map_err(|_| anyhow!("internal: test thread panicked"))?;
    joined.map_err(|e| anyhow!(scrub(&format!("{e:#}"), key.as_deref())))
}

/// Error text safe to show: the key (if any) is masked, then sanitized.
pub fn scrub(msg: &str, key: Option<&str>) -> String {
    let masked = match key.filter(|k| k.len() >= 4) {
        Some(k) => msg.replace(k, "***"),
        None => msg.to_string(),
    };
    glide_safety::sanitize(&masked, 500)
}

/// The wizard's terminal I/O, injectable for tests.
pub trait Prompter {
    /// Shows `prompt` and reads one line (without the newline).
    fn line(&mut self, prompt: &str) -> Result<String>;
    /// Shows `prompt` and reads one line without echoing it.
    fn secret(&mut self, prompt: &str) -> Result<String>;
    fn say(&mut self, msg: &str);
}

/// stdin/stderr, with the key read by `rpassword` (no echo).
pub struct TerminalPrompter;

impl Prompter for TerminalPrompter {
    fn line(&mut self, prompt: &str) -> Result<String> {
        use std::io::Write;
        eprint!("{prompt}");
        std::io::stderr().flush()?;
        let mut s = String::new();
        if std::io::stdin().read_line(&mut s)? == 0 {
            bail!("cancelled (end of input)");
        }
        Ok(s.trim_end_matches(['\r', '\n']).to_string())
    }
    fn secret(&mut self, prompt: &str) -> Result<String> {
        rpassword::prompt_password(prompt).context("reading the key")
    }
    fn say(&mut self, msg: &str) {
        eprintln!("{msg}");
    }
}

/// What `glide setup` did.
#[derive(Debug, PartialEq, Eq)]
pub enum SetupOutcome {
    Saved,
    NotSaved,
}

fn is_yes(s: &str) -> bool {
    matches!(s.trim().to_lowercase().as_str(), "y" | "yes")
}

fn is_http_url(s: &str) -> bool {
    let l = s.trim().to_ascii_lowercase();
    (l.starts_with("http://") || l.starts_with("https://")) && l.len() > "https://".len()
}

fn ask_provider(p: &mut dyn Prompter, current: Provider) -> Result<Provider> {
    let choices = [
        (
            Provider::Gemini,
            "Google Gemini (free tier available; key from https://aistudio.google.com/apikey)",
        ),
        (Provider::Anthropic, "Anthropic Claude"),
        (
            Provider::Openai,
            "OpenAI or any OpenAI-compatible API (DeepSeek, OpenRouter, LM Studio, vLLM)",
        ),
        (
            Provider::Ollama,
            "Local Ollama (free, private; needs a GPU to be fast)",
        ),
    ];
    p.say("Which AI model provider?");
    for (i, (_, label)) in choices.iter().enumerate() {
        p.say(&format!("  {}) {label}", i + 1));
    }
    let default = choices.iter().position(|(c, _)| *c == current).unwrap_or(0) + 1;
    for _ in 0..5 {
        let a = p.line(&format!("Choose 1-4 [{default}]: "))?;
        let a = a.trim();
        let n = if a.is_empty() {
            default
        } else {
            match a.parse::<usize>() {
                Ok(n) if (1..=4).contains(&n) => n,
                _ => {
                    p.say("Please type a number from 1 to 4.");
                    continue;
                }
            }
        };
        return Ok(choices[n - 1].0);
    }
    bail!("no provider chosen")
}

fn ask_with_default(p: &mut dyn Prompter, label: &str, default: &str) -> Result<String> {
    let a = p.line(&format!("{label} [{default}]: "))?;
    let a = a.trim();
    Ok(if a.is_empty() { default } else { a }.to_string())
}

/// The interactive wizard. `env_key_set`: `GLIDE_API_KEY` is set (it would
/// override the saved key, so the user is told).
pub fn run_setup(
    path: &Path,
    p: &mut dyn Prompter,
    tester: &dyn KeyTester,
    env_key_set: bool,
) -> Result<SetupOutcome> {
    let existing = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(anyhow!(e).context(format!("reading {}", path.display()))),
    };
    let old: config::Config = toml::from_str(&existing)
        .with_context(|| format!("parsing {}; fix or remove it first", path.display()))?;
    p.say(&format!(
        "Glide setup: choose the AI model Glide uses.\nSettings are saved to {} (owner-only).",
        path.display()
    ));

    let provider = ask_provider(p, old.model.provider)?;
    let same_provider = old.model.provider == provider;

    let base_url = match default_base_url(provider) {
        Some(d) => {
            let current = old
                .model
                .base_url
                .as_deref()
                .filter(|_| same_provider)
                .and_then(|u| non_empty(Some(u)))
                .unwrap_or(d)
                .to_string();
            let label = if provider == Provider::Ollama {
                "Ollama URL"
            } else {
                "API base URL"
            };
            let mut url = None;
            for _ in 0..3 {
                let u = ask_with_default(p, label, &current)?;
                if is_http_url(&u) {
                    url = Some(u);
                    break;
                }
                p.say("The URL must start with http:// or https://.");
            }
            let url = url.ok_or_else(|| anyhow!("no valid URL given"))?;
            // The built-in default is written as "not set", so it follows Glide's default.
            (url != d).then_some(url)
        }
        None => None,
    };

    if provider == Provider::Ollama {
        p.say("Note: on a computer without a GPU, local vision models are very slow; use qwen2.5vl:3b or a cloud model there.");
    }
    let current_model = old
        .model
        .model
        .clone()
        .filter(|m| same_provider && !m.trim().is_empty());
    let model = match (current_model.as_deref(), default_model(provider)) {
        (Some(d), _) | (None, Some(d)) => ask_with_default(p, "Model", d)?,
        (None, None) => {
            let mut m = String::new();
            for _ in 0..3 {
                m = p
                    .line("Model (a vision model, e.g. gpt-4o): ")?
                    .trim()
                    .to_string();
                if !m.is_empty() {
                    break;
                }
                p.say("A model name is needed for this provider.");
            }
            if m.is_empty() {
                bail!("no model given");
            }
            m
        }
    };

    let old_url = non_empty(old.model.base_url.as_deref()).map(str::to_string);
    let has_saved_key = same_provider
        && old_url == base_url
        && old.model.api_key.as_deref().is_some_and(|k| !k.is_empty());
    let api_key = if provider == Provider::Ollama {
        KeyChange::Keep
    } else {
        let hint = if has_saved_key {
            ", Enter keeps the saved key"
        } else if provider == Provider::Anthropic {
            ", Enter uses `ant auth login` / ANTHROPIC_API_KEY"
        } else {
            ""
        };
        let mut key = None;
        for _ in 0..3 {
            let k = p.secret(&format!("API key (hidden{hint}): "))?;
            let k = k.trim().to_string();
            if !k.is_empty() {
                key = Some(KeyChange::Set(k));
                break;
            }
            if has_saved_key {
                key = Some(KeyChange::Keep);
                break;
            }
            if provider == Provider::Anthropic {
                key = Some(KeyChange::Clear);
                break;
            }
            p.say("This provider needs an API key.");
        }
        key.ok_or_else(|| anyhow!("no API key given"))?
    };

    let update = ModelUpdate {
        provider,
        model: Some(model),
        base_url,
        api_key,
    };
    let candidate = model_config_after(&old.model, &update);
    p.say("Testing the model with one short text request…");
    match tester.test(&candidate) {
        Ok(reply) => p.say(&format!("OK: the model replied \"{reply}\".")),
        Err(e) => {
            p.say(&format!(
                "Test failed: {}",
                scrub(&format!("{e:#}"), candidate.api_key.as_deref())
            ));
            let a = p.line("Save these settings anyway? [y/N]: ")?;
            if !is_yes(&a) {
                p.say("Nothing was saved.");
                return Ok(SetupOutcome::NotSaved);
            }
        }
    }
    save_config(
        path,
        &ConfigUpdate {
            model: Some(update),
            ..ConfigUpdate::default()
        },
    )?;
    p.say(&format!("Saved to {}.", path.display()));
    if env_key_set {
        p.say("Note: GLIDE_API_KEY is set in your environment and overrides the saved key.");
    }
    p.say(
        "Next: try `glide --dry-run do \"open the calculator\"`, or open the app with `glide gui`.",
    );
    Ok(SetupOutcome::Saved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    fn mu(provider: Provider, model: &str, url: Option<&str>, key: KeyChange) -> ConfigUpdate {
        ConfigUpdate {
            model: Some(ModelUpdate {
                provider,
                model: Some(model.into()),
                base_url: url.map(String::from),
                api_key: key,
            }),
            ..ConfigUpdate::default()
        }
    }

    #[test]
    fn defaults_per_provider() {
        assert_eq!(default_model(Provider::Gemini), Some("gemini-2.5-flash"));
        assert_eq!(default_model(Provider::Anthropic), Some("claude-opus-5-5"));
        assert_eq!(default_model(Provider::Openai), None);
        assert_eq!(default_model(Provider::Ollama), Some("qwen2.5vl:7b"));
    }

    #[test]
    fn merge_into_empty_file() {
        let t = merge_config(
            "",
            &mu(
                Provider::Gemini,
                "gemini-2.5-flash",
                None,
                KeyChange::Set("k1".into()),
            ),
        )
        .unwrap();
        let c: config::Config = toml::from_str(&t).unwrap();
        assert_eq!(c.model.provider, Provider::Gemini);
        assert_eq!(c.model.model.as_deref(), Some("gemini-2.5-flash"));
        assert_eq!(c.model.api_key.as_deref(), Some("k1"));
        assert_eq!(c.model.base_url, None);
    }

    #[test]
    fn merge_keeps_comments_and_other_sections() {
        let old = "# my config\n[model]\nprovider = \"ollama\" # local\nmodel = \"llava\"\n\n[safety]\n# careful\nmax_steps = 7\nconfirm_words = [\"wire\"]\n\n[voice]\nmodel = \"small.en\"\n";
        let t = merge_config(
            old,
            &mu(
                Provider::Anthropic,
                "claude-opus-5-5",
                None,
                KeyChange::Clear,
            ),
        )
        .unwrap();
        assert!(t.contains("# my config"), "{t}");
        assert!(t.contains("# careful"), "{t}");
        let c: config::Config = toml::from_str(&t).unwrap();
        assert_eq!(c.model.provider, Provider::Anthropic);
        assert_eq!(c.safety.max_steps, 7);
        assert_eq!(c.safety.confirm_words, Some(vec!["wire".to_string()]));
        assert_eq!(c.voice.model, "small.en");
    }

    #[test]
    fn keep_key_only_for_same_provider_and_url() {
        let old = "[model]\nprovider = \"gemini\"\nmodel = \"a\"\napi_key = \"secret\"\n";
        let same = merge_config(old, &mu(Provider::Gemini, "b", None, KeyChange::Keep)).unwrap();
        assert!(same.contains("secret"), "{same}");
        let other = merge_config(old, &mu(Provider::Openai, "b", None, KeyChange::Keep)).unwrap();
        assert!(!other.contains("secret"), "{other}");
        let moved = merge_config(
            old,
            &mu(
                Provider::Gemini,
                "b",
                Some("https://x.example"),
                KeyChange::Keep,
            ),
        )
        .unwrap();
        assert!(!moved.contains("secret"), "{moved}");
        let cleared =
            merge_config(old, &mu(Provider::Gemini, "b", None, KeyChange::Clear)).unwrap();
        assert!(!cleared.contains("api_key"), "{cleared}");
        let replaced = merge_config(
            old,
            &mu(Provider::Gemini, "b", None, KeyChange::Set("new".into())),
        )
        .unwrap();
        assert!(replaced.contains("\"new\"") && !replaced.contains("secret"));
    }

    #[test]
    fn merge_drops_preset_for_cloud_and_removes_unset_fields() {
        let old = "[model]\nprovider = \"ollama\"\npreset = \"offline\"\nbase_url = \"http://127.0.0.1:11434/v1\"\n";
        let t = merge_config(
            old,
            &mu(Provider::Gemini, "g", None, KeyChange::Set("k".into())),
        )
        .unwrap();
        assert!(!t.contains("preset"), "{t}");
        assert!(!t.contains("base_url"), "{t}");
        let t = merge_config(old, &mu(Provider::Ollama, "q", None, KeyChange::Keep)).unwrap();
        assert!(t.contains("preset"), "{t}");
    }

    #[test]
    fn merge_writes_app_settings() {
        let t = merge_config(
            "[safety]\nmax_steps = 3\n",
            &ConfigUpdate {
                model: None,
                max_steps: Some(12),
                gui_a11y: Some(false),
            },
        )
        .unwrap();
        let c: config::Config = toml::from_str(&t).unwrap();
        assert_eq!(c.safety.max_steps, 12);
        assert!(!c.gui.a11y);
    }

    #[test]
    fn invalid_toml_is_refused() {
        assert!(merge_config("[model\nx=", &ConfigUpdate::default()).is_err());
        assert!(merge_config(
            "model = 3\n",
            &mu(Provider::Gemini, "g", None, KeyChange::Clear)
        )
        .is_err());
    }

    #[test]
    fn key_change_debug_is_redacted() {
        assert!(!format!("{:?}", KeyChange::Set("sk-secret".into())).contains("sk-secret"));
        let u = mu(
            Provider::Gemini,
            "g",
            None,
            KeyChange::Set("sk-secret".into()),
        );
        assert!(!format!("{u:?}").contains("sk-secret"));
    }

    #[test]
    fn scrub_masks_the_key() {
        assert_eq!(
            scrub("bad key sk-12345 rejected\n", Some("sk-12345")),
            "bad key *** rejected "
        );
    }

    fn tmpdir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("glide-setup-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn write_private_creates_dirs_and_is_owner_only() {
        let d = tmpdir("write");
        let p = d.join("sub").join("config.toml");
        write_private(&p, "a = 1\n").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "a = 1\n");
        // An existing world-readable file becomes owner-only too (Unix).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        // Replacing an existing file works on every OS.
        write_private(&p, "a = 2\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "a = 2\n");
        let leftovers: Vec<_> = std::fs::read_dir(p.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(leftovers.len(), 1, "{leftovers:?}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn model_config_after_applies_key_rule() {
        let old = ModelConfig {
            provider: Provider::Gemini,
            model: Some("a".into()),
            api_key: Some("old".into()),
            ..ModelConfig::default()
        };
        let mut m = ModelUpdate {
            provider: Provider::Gemini,
            model: Some("b".into()),
            base_url: None,
            api_key: KeyChange::Keep,
        };
        assert_eq!(model_config_after(&old, &m).api_key.as_deref(), Some("old"));
        m.provider = Provider::Openai;
        assert_eq!(model_config_after(&old, &m).api_key, None);
        m.api_key = KeyChange::Set(" new ".into());
        assert_eq!(model_config_after(&old, &m).api_key.as_deref(), Some("new"));
    }

    struct Script {
        lines: VecDeque<String>,
        secrets: VecDeque<String>,
        said: Vec<String>,
    }

    impl Script {
        fn new(lines: &[&str], secrets: &[&str]) -> Script {
            Script {
                lines: lines.iter().map(|s| s.to_string()).collect(),
                secrets: secrets.iter().map(|s| s.to_string()).collect(),
                said: Vec::new(),
            }
        }
        fn all_output(&self) -> String {
            self.said.join("\n")
        }
    }

    impl Prompter for Script {
        fn line(&mut self, prompt: &str) -> Result<String> {
            self.said.push(prompt.to_string());
            self.lines
                .pop_front()
                .ok_or_else(|| anyhow!("script ran out"))
        }
        fn secret(&mut self, prompt: &str) -> Result<String> {
            self.said.push(prompt.to_string());
            self.secrets
                .pop_front()
                .ok_or_else(|| anyhow!("script ran out"))
        }
        fn say(&mut self, msg: &str) {
            self.said.push(msg.to_string());
        }
    }

    struct FakeTester {
        ok: bool,
        seen: RefCell<Vec<ModelConfig>>,
    }

    impl KeyTester for FakeTester {
        fn test(&self, m: &ModelConfig) -> Result<String> {
            self.seen.borrow_mut().push(m.clone());
            if self.ok {
                Ok("OK".into())
            } else {
                Err(anyhow!(
                    "API error 400: key {} invalid",
                    m.api_key.clone().unwrap_or_default()
                ))
            }
        }
    }

    fn tester(ok: bool) -> FakeTester {
        FakeTester {
            ok,
            seen: RefCell::new(Vec::new()),
        }
    }

    #[test]
    fn wizard_gemini_with_defaults_writes_config() {
        let d = tmpdir("wiz-gemini");
        let p = d.join("config.toml");
        let mut s = Script::new(&["1", ""], &["AIza-secret-key"]);
        let t = tester(true);
        assert_eq!(
            run_setup(&p, &mut s, &t, false).unwrap(),
            SetupOutcome::Saved
        );
        let c = config::load(Some(&p)).unwrap();
        assert_eq!(c.model.provider, Provider::Gemini);
        assert_eq!(c.model.model.as_deref(), Some("gemini-2.5-flash"));
        assert_eq!(c.model.api_key.as_deref(), Some("AIza-secret-key"));
        assert_eq!(
            t.seen.borrow()[0].api_key.as_deref(),
            Some("AIza-secret-key")
        );
        assert!(!s.all_output().contains("AIza-secret-key"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn wizard_failed_test_asks_and_never_echoes_key() {
        let d = tmpdir("wiz-fail");
        let p = d.join("config.toml");
        let mut s = Script::new(&["3", "", "gpt-4o", "n"], &["sk-very-secret"]);
        let t = tester(false);
        assert_eq!(
            run_setup(&p, &mut s, &t, false).unwrap(),
            SetupOutcome::NotSaved
        );
        assert!(!p.exists());
        let out = s.all_output();
        assert!(out.contains("Test failed"), "{out}");
        assert!(!out.contains("sk-very-secret"), "{out}");
        // Saving anyway writes the file.
        let mut s = Script::new(
            &["3", "https://api.deepseek.com/v1", "deepseek-vl", "y"],
            &["sk-2"],
        );
        assert_eq!(
            run_setup(&p, &mut s, &t, true).unwrap(),
            SetupOutcome::Saved
        );
        let c = config::load(Some(&p)).unwrap();
        assert_eq!(c.model.provider, Provider::Openai);
        assert_eq!(
            c.model.base_url.as_deref(),
            Some("https://api.deepseek.com/v1")
        );
        assert!(s.all_output().contains("GLIDE_API_KEY"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn wizard_ollama_needs_no_key_and_keeps_other_sections() {
        let d = tmpdir("wiz-ollama");
        let p = d.join("config.toml");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(&p, "# hi\n[safety]\nmax_steps = 4\n").unwrap();
        let mut s = Script::new(&["4", "", "qwen2.5vl:3b"], &[]);
        assert_eq!(
            run_setup(&p, &mut s, &tester(true), false).unwrap(),
            SetupOutcome::Saved
        );
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("# hi"));
        let c = config::load(Some(&p)).unwrap();
        assert_eq!(c.model.provider, Provider::Ollama);
        assert_eq!(c.model.model.as_deref(), Some("qwen2.5vl:3b"));
        assert_eq!(c.model.base_url, None, "default URL is left unset");
        assert_eq!(c.safety.max_steps, 4);
        assert!(s.all_output().contains("qwen2.5vl:3b or a cloud model"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn wizard_keeps_saved_key_on_enter_and_retries_bad_input() {
        let d = tmpdir("wiz-keep");
        let p = d.join("config.toml");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            &p,
            "[model]\nprovider = \"gemini\"\nmodel = \"m1\"\napi_key = \"saved\"\n",
        )
        .unwrap();
        let mut s = Script::new(&["9", "", ""], &[""]);
        let t = tester(true);
        assert_eq!(
            run_setup(&p, &mut s, &t, false).unwrap(),
            SetupOutcome::Saved
        );
        assert_eq!(t.seen.borrow()[0].api_key.as_deref(), Some("saved"));
        let c = config::load(Some(&p)).unwrap();
        assert_eq!(c.model.model.as_deref(), Some("m1"));
        assert_eq!(c.model.api_key.as_deref(), Some("saved"));
        assert!(s.all_output().contains("Enter keeps the saved key"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn wizard_refuses_invalid_existing_config() {
        let d = tmpdir("wiz-bad");
        let p = d.join("config.toml");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(&p, "[model\n").unwrap();
        let mut s = Script::new(&[], &[]);
        assert!(run_setup(&p, &mut s, &tester(true), false).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "[model\n");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn wizard_requires_a_key_for_gemini() {
        let d = tmpdir("wiz-nokey");
        let p = d.join("config.toml");
        let mut s = Script::new(&["1", ""], &["", "", ""]);
        assert!(run_setup(&p, &mut s, &tester(true), false).is_err());
        assert!(!p.exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
