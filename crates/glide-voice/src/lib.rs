//! Local push-to-talk speech-to-text for Glide.
//!
//! The default build is pure Rust: audio helpers, a fake microphone, the
//! recorder, transcript cleanup and review, and the pinned model registry.
//! The real microphone (`mic`, cpal) and transcriber (`whisper`, whisper.cpp)
//! are opt-in cargo features.
pub mod audio;
mod error;
pub mod models;
pub mod record;
pub mod review;
pub mod source;
pub mod testkit;
pub mod transcribe;
pub mod wav;

pub use audio::{downmix, resample_to_16k, rms, Audio, WHISPER_RATE};
pub use error::VoiceError;
pub use models::{
    download_model, installed_model, language_ok, verify_file, DownloadOutcome, ModelSpec,
    DEFAULT_MODEL, MODELS,
};
pub use record::{record, RecordOptions, StopReason};
pub use review::{review_transcript, Review};
pub use source::{AudioSource, FakeAudioSource, Format};
pub use transcribe::{
    clean_transcript, transcribe_audio, TranscribeOptions, Transcriber, MAX_TRANSCRIPT_CHARS,
};
pub use wav::read_wav;
