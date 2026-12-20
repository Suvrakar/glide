//! Local transcription with whisper.cpp (feature `whisper`).
//!
//! The model file is read into memory and verified against its pinned
//! SHA-256 first; whisper.cpp only ever parses those verified bytes.
use crate::models::read_verified;
use crate::{ModelSpec, TranscribeOptions, Transcriber, VoiceError};
use std::path::Path;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

pub struct WhisperTranscriber {
    ctx: WhisperContext,
}

impl WhisperTranscriber {
    /// Verifies (SHA-256) and loads a registry model; silences whisper.cpp's logging.
    pub fn load(models_dir: &Path, spec: &ModelSpec) -> Result<Self, VoiceError> {
        let bytes = read_verified(models_dir, spec)?;
        // No log backend is enabled, so this discards whisper.cpp/ggml output.
        whisper_rs::install_logging_hooks();
        let ctx = WhisperContext::new_from_buffer_with_params(
            &bytes,
            WhisperContextParameters::default(),
        )
        .map_err(|e| VoiceError::Stt(format!("loading {}: {e}", spec.name)))?;
        Ok(WhisperTranscriber { ctx })
    }
}

impl Transcriber for WhisperTranscriber {
    fn transcribe(
        &mut self,
        audio: &[f32],
        opts: &TranscribeOptions,
    ) -> Result<String, VoiceError> {
        if audio.is_empty() {
            return Err(VoiceError::Empty);
        }
        let stt = |e: whisper_rs::WhisperError| VoiceError::Stt(e.to_string());
        let mut state = self.ctx.create_state().map_err(stt)?;
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_language(Some(opts.language.as_deref().unwrap_or("auto")));
        params.set_translate(false);
        params.set_no_context(true);
        params.set_suppress_blank(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        let threads = opts.threads.unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map_or(4, |n| n.get() as u32)
                .min(8)
        });
        params.set_n_threads(threads.clamp(1, 64) as i32);
        state.full(params, audio).map_err(stt)?;
        let mut text = String::new();
        for i in 0..state.full_n_segments() {
            if let Some(seg) = state.get_segment(i) {
                text.push_str(&seg.to_str_lossy().map_err(stt)?);
            }
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("glide-whisper-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn load_refuses_missing_model() {
        let d = tmp("missing");
        let spec = ModelSpec::by_name("base").unwrap();
        assert!(matches!(
            WhisperTranscriber::load(&d, spec),
            Err(VoiceError::ModelMissing { name }) if name == "base"
        ));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn load_refuses_corrupt_model() {
        let d = tmp("corrupt");
        let spec = ModelSpec::by_name("base").unwrap();
        std::fs::write(spec.path_in(&d), b"0123456789").unwrap();
        assert!(matches!(
            WhisperTranscriber::load(&d, spec),
            Err(VoiceError::Checksum(_))
        ));
        std::fs::remove_dir_all(&d).ok();
    }
}
