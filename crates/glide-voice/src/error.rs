/// Everything that can go wrong between the microphone and a transcript.
#[derive(Debug, thiserror::Error)]
pub enum VoiceError {
    #[error("no microphone found")]
    NoDevice,
    #[error("microphone error: {0}")]
    Device(String),
    #[error("no audio from the microphone (check permissions / mute)")]
    Stalled,
    #[error("recording too short")]
    TooShort,
    #[error("heard nothing")]
    Empty,
    #[error("unknown voice model {0:?} (try: tiny, base, small, tiny.en, base.en, small.en)")]
    UnknownModel(String),
    #[error(
        "voice model {name} not installed: run `glide voice download-model {name}` while online"
    )]
    ModelMissing { name: String },
    #[error("checksum mismatch for {0}")]
    Checksum(String),
    #[error("download failed: {0}")]
    Download(String),
    #[error("transcription failed: {0}")]
    Stt(String),
    #[error("wav: {0}")]
    Wav(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
