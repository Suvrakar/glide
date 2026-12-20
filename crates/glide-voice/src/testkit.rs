//! Test doubles that never touch a real model.
use crate::{TranscribeOptions, Transcriber, VoiceError};

/// Returns a fixed reply and records the length of every audio buffer it was given.
pub struct MockTranscriber {
    pub reply: Result<String, String>,
    /// Sample counts, one per call.
    pub calls: Vec<usize>,
}

impl MockTranscriber {
    pub fn says(text: &str) -> Self {
        MockTranscriber {
            reply: Ok(text.to_string()),
            calls: Vec::new(),
        }
    }
    pub fn fails(msg: &str) -> Self {
        MockTranscriber {
            reply: Err(msg.to_string()),
            calls: Vec::new(),
        }
    }
}

impl Transcriber for MockTranscriber {
    fn transcribe(
        &mut self,
        audio: &[f32],
        _opts: &TranscribeOptions,
    ) -> Result<String, VoiceError> {
        self.calls.push(audio.len());
        self.reply.clone().map_err(VoiceError::Stt)
    }
}
