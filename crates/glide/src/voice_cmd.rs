//! `glide voice …` and the voice settings `glide listen` uses. Everything
//! that touches the real microphone or whisper.cpp is behind the `voice` feature.
use crate::config::VoiceConfig;
use anyhow::{anyhow, bail, Result};
use glide_voice::ModelSpec;
use std::path::{Path, PathBuf};

#[cfg(not(feature = "voice"))]
pub const NO_VOICE: &str = "this glide was built without voice support; reinstall with: cargo install glide-agent --features voice (needs cmake and a C++ compiler; libasound2-dev on Linux)";

/// `<data dir>/models/whisper`.
pub fn models_dir() -> Result<PathBuf> {
    crate::config::dirs()
        .map(|d| d.data_dir().join("models").join("whisper"))
        .ok_or_else(|| anyhow!("no home directory: cannot locate the voice model folder"))
}

#[cfg_attr(not(feature = "voice"), allow(dead_code))]
/// Voice settings after CLI flags are applied over `[voice]`.
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceSettings {
    pub spec: &'static ModelSpec,
    /// None = auto-detect.
    pub language: Option<String>,
    pub max_seconds: u32,
    pub auto_stop: bool,
    pub device: Option<String>,
}

#[cfg_attr(not(feature = "voice"), allow(dead_code))]
/// CLI flags beat `[voice]`, which beats the defaults. Validates the model
/// name and language.
pub fn voice_settings(
    voice_model: Option<&str>,
    language: Option<&str>,
    max_seconds: Option<u32>,
    auto_stop: bool,
    device: Option<&str>,
    cfg: &VoiceConfig,
) -> Result<VoiceSettings> {
    let name = voice_model.unwrap_or(&cfg.model);
    let spec = ModelSpec::by_name(name)?;
    let language = parse_language(language.unwrap_or(&cfg.language))?;
    glide_voice::language_ok(spec, language.as_deref()).map_err(anyhow::Error::msg)?;
    Ok(VoiceSettings {
        spec,
        language,
        max_seconds: max_seconds.unwrap_or(cfg.max_seconds).clamp(1, 300),
        auto_stop: auto_stop || cfg.auto_stop,
        device: device
            .map(str::to_string)
            .or_else(|| cfg.device.clone())
            .filter(|d| !d.trim().is_empty()),
    })
}

#[cfg_attr(not(feature = "voice"), allow(dead_code))]
/// "auto" → None; otherwise a 2-8 letter code such as `en`, `de` or `haw`.
fn parse_language(lang: &str) -> Result<Option<String>> {
    let l = lang.trim().to_ascii_lowercase();
    if l == "auto" {
        return Ok(None);
    }
    if !(2..=8).contains(&l.len()) || !l.chars().all(|c| c.is_ascii_lowercase()) {
        bail!(
            "invalid language {:?}: use a code like en or de, or auto",
            glide_safety::sanitize(lang, 40)
        );
    }
    Ok(Some(l))
}

/// One line per registry model: name, size, status and path.
pub fn list_lines(dir: &Path) -> Vec<String> {
    glide_voice::MODELS
        .iter()
        .map(|m| {
            let path = m.path_in(dir);
            let status = if !path.is_file() {
                "not installed"
            } else {
                match glide_voice::verify_file(&path, m) {
                    Ok(true) => "installed",
                    Ok(false) => "corrupt (re-download with --force)",
                    Err(_) => "unreadable",
                }
            };
            let default = if m.name == glide_voice::DEFAULT_MODEL {
                " (default)"
            } else {
                ""
            };
            let mut part = path.as_os_str().to_owned();
            part.push(".part");
            let part = PathBuf::from(part);
            let leftover = if part.exists() {
                format!(
                    "  [leftover partial download {} — safe to delete]",
                    part.display()
                )
            } else {
                String::new()
            };
            format!(
                "{:<9} {:>4} MB  {}{}  {}{}",
                m.name,
                (m.size + 500_000) / 1_000_000,
                status,
                default,
                path.display(),
                leftover
            )
        })
        .collect()
}

/// `glide voice list`.
pub fn list() -> Result<()> {
    let dir = models_dir()?;
    for line in list_lines(&dir) {
        println!("{line}");
    }
    println!("English-only (.en) models are slightly more accurate for English.");
    Ok(())
}

/// `[model] preset = "offline"` means this machine shouldn't go online
/// unasked: downloading a model then needs `--allow-online`.
pub fn download_allowed(preset: Option<crate::config::Preset>, allow_online: bool) -> Result<()> {
    if preset == Some(crate::config::Preset::Offline) && !allow_online {
        bail!(
            "config has preset = \"offline\": downloading a voice model goes online; pass --allow-online to download it anyway"
        );
    }
    Ok(())
}

/// `glide voice download-model`: the only Glide command that downloads.
pub async fn download_model(name: &str, force: bool, allow_online: bool) -> Result<()> {
    // Checked before any network access.
    let spec = ModelSpec::by_name(name)?;
    download_allowed(crate::config::load(None)?.model.preset, allow_online)?;
    let dir = models_dir()?;
    eprintln!(
        "glide: downloading voice model {} ({} MB) from {}",
        spec.name,
        (spec.size + 500_000) / 1_000_000,
        spec.url()
    );
    let mut last_step = None;
    let mut progress = |done: u64, total: u64| {
        let step = (done * 20).checked_div(total).unwrap_or(0);
        if last_step != Some(step) {
            last_step = Some(step);
            eprint!("\rglide: {:>3}%", step * 5);
            if done >= total {
                eprintln!();
            }
        }
    };
    match glide_voice::download_model(spec, &dir, force, &mut progress).await? {
        glide_voice::DownloadOutcome::AlreadyInstalled(p) => eprintln!(
            "glide: {} is already installed and verified: {} (use --force to download again)",
            spec.name,
            p.display()
        ),
        glide_voice::DownloadOutcome::Downloaded(p) => {
            eprintln!(
                "glide: installed {} (SHA-256 verified): {}",
                spec.name,
                p.display()
            )
        }
    }
    Ok(())
}

/// `glide voice transcribe`: a WAV file through local whisper.cpp.
#[cfg(feature = "voice")]
pub fn transcribe_file(
    wav: &Path,
    voice_model: Option<&str>,
    language: Option<&str>,
    cfg: &VoiceConfig,
) -> Result<()> {
    let vs = voice_settings(voice_model, language, None, false, None, cfg)?;
    let (audio, _) = glide_voice::read_wav(wav)?;
    let mut stt = glide_voice::WhisperTranscriber::load(&models_dir()?, vs.spec)?;
    let opts = glide_voice::TranscribeOptions {
        language: vs.language,
        threads: None,
    };
    let text = glide_voice::transcribe_audio(&mut stt, &audio, &opts)?;
    println!("{text}");
    Ok(())
}

/// `glide voice devices`.
#[cfg(feature = "voice")]
pub fn devices() -> Result<()> {
    let devices = glide_voice::list_input_devices()?;
    if devices.is_empty() {
        bail!("no microphone found");
    }
    for d in devices {
        println!(
            "{}{}",
            glide_safety::sanitize(&d.name, 200),
            if d.is_default { "  (default)" } else { "" }
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_settings_precedence() {
        let mut cfg = VoiceConfig::default();
        let s = voice_settings(None, None, None, false, None, &cfg).unwrap();
        assert_eq!(s.spec.name, "base");
        assert_eq!(s.language, None);
        assert_eq!(s.max_seconds, 30);
        assert!(!s.auto_stop);
        assert_eq!(s.device, None);

        cfg.model = "small".into();
        cfg.language = "de".into();
        cfg.max_seconds = 12;
        cfg.auto_stop = true;
        cfg.device = Some("usb".into());
        let s = voice_settings(None, None, None, false, None, &cfg).unwrap();
        assert_eq!(
            (
                s.spec.name,
                s.language.as_deref(),
                s.max_seconds,
                s.auto_stop
            ),
            ("small", Some("de"), 12, true)
        );
        assert_eq!(s.device.as_deref(), Some("usb"));

        let s = voice_settings(
            Some("tiny"),
            Some("auto"),
            Some(5),
            true,
            Some("hdmi"),
            &cfg,
        )
        .unwrap();
        assert_eq!(
            (s.spec.name, s.language.as_deref(), s.max_seconds),
            ("tiny", None, 5)
        );
        assert_eq!(s.device.as_deref(), Some("hdmi"));

        assert_eq!(
            voice_settings(None, Some("EN"), Some(0), false, None, &cfg)
                .unwrap()
                .max_seconds,
            1
        );
        let s = voice_settings(None, Some("EN"), Some(9999), false, None, &cfg).unwrap();
        assert_eq!((s.max_seconds, s.language.as_deref()), (300, Some("en")));
    }

    #[test]
    fn bad_voice_settings_rejected() {
        let cfg = VoiceConfig::default();
        let e = voice_settings(Some("base.en"), Some("de"), None, false, None, &cfg).unwrap_err();
        assert!(e.to_string().contains("English-only"), "{e}");
        let e = voice_settings(Some("huge"), None, None, false, None, &cfg).unwrap_err();
        assert!(e.to_string().contains("tiny, base, small"), "{e}");
        for bad in ["e", "en\0", "english-us", "e1", ""] {
            assert!(
                voice_settings(None, Some(bad), None, false, None, &cfg).is_err(),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn download_refused_under_offline_preset() {
        use crate::config::Preset;
        assert!(download_allowed(None, false).is_ok());
        let e = download_allowed(Some(Preset::Offline), false).unwrap_err();
        assert!(e.to_string().contains("--allow-online"), "{e}");
        assert!(download_allowed(Some(Preset::Offline), true).is_ok());
    }

    #[test]
    fn list_mentions_leftover_partial_downloads() {
        let d = std::env::temp_dir().join(format!("glide-voice-part-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("ggml-base-q5_1.bin.part"), b"x").unwrap();
        let lines = list_lines(&d);
        let base = lines.iter().find(|l| l.starts_with("base ")).unwrap();
        assert!(base.contains("leftover partial download"), "{base}");
        let tiny = lines.iter().find(|l| l.starts_with("tiny ")).unwrap();
        assert!(!tiny.contains("leftover"), "{tiny}");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn list_shows_status() {
        let d = std::env::temp_dir().join(format!("glide-voice-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("ggml-tiny-q5_1.bin"), b"short").unwrap();
        let lines = list_lines(&d);
        assert_eq!(lines.len(), glide_voice::MODELS.len());
        let tiny = lines.iter().find(|l| l.starts_with("tiny ")).unwrap();
        assert!(tiny.contains("corrupt"), "{tiny}");
        let base = lines.iter().find(|l| l.starts_with("base ")).unwrap();
        assert!(base.contains("not installed"), "{base}");
        assert!(base.contains("(default)"), "{base}");
        assert!(base.contains("60 MB"), "{base}");
        std::fs::remove_dir_all(&d).ok();
    }
}
