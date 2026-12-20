//! Where audio comes from: the real microphone (feature `mic`) or a fake.
#[cfg(any(test, feature = "testkit"))]
use crate::Audio;
use crate::VoiceError;
#[cfg(any(test, feature = "testkit"))]
use std::collections::VecDeque;
use std::time::Duration;

/// Native capture format of a source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub sample_rate: u32,
    pub channels: u16,
}

/// A push-style audio input.
pub trait AudioSource {
    fn start(&mut self) -> Result<Format, VoiceError>;
    /// Interleaved f32 captured since the last call. `Ok(Some(empty))` = nothing yet
    /// (waited up to `timeout`); `Ok(None)` = source ended.
    fn read(&mut self, timeout: Duration) -> Result<Option<Vec<f32>>, VoiceError>;
    fn stop(&mut self);
}

#[cfg(any(test, feature = "testkit"))]
/// Scripted source for tests: yields its chunks, then ends (or stalls forever).
pub struct FakeAudioSource {
    format: Format,
    chunks: VecDeque<Vec<f32>>,
    stalled: bool,
    /// How many times `stop` was called (tests check the recorder always stops).
    pub stops: u32,
}

#[cfg(any(test, feature = "testkit"))]
impl FakeAudioSource {
    /// Yields `chunks` in order, then reports the end of the source.
    pub fn new(format: Format, chunks: Vec<Vec<f32>>) -> Self {
        FakeAudioSource {
            format,
            chunks: chunks.into(),
            stalled: false,
            stops: 0,
        }
    }

    /// Plays mono `a` as `channels` identical interleaved channels in chunks of
    /// `chunk_frames` frames.
    pub fn from_audio(a: &Audio, channels: u16, chunk_frames: usize) -> Self {
        let ch = usize::from(channels.max(1));
        let chunks = a
            .samples
            .chunks(chunk_frames.max(1))
            .map(|c| c.iter().flat_map(|&s| std::iter::repeat_n(s, ch)).collect())
            .collect();
        FakeAudioSource::new(
            Format {
                sample_rate: a.sample_rate,
                channels: channels.max(1),
            },
            chunks,
        )
    }

    /// Never delivers audio: every read is `Some(empty)`.
    pub fn stalled(format: Format) -> Self {
        FakeAudioSource {
            stalled: true,
            ..FakeAudioSource::new(format, Vec::new())
        }
    }
}

#[cfg(any(test, feature = "testkit"))]
impl AudioSource for FakeAudioSource {
    fn start(&mut self) -> Result<Format, VoiceError> {
        Ok(self.format)
    }
    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<f32>>, VoiceError> {
        if self.stalled {
            return Ok(Some(Vec::new()));
        }
        Ok(self.chunks.pop_front())
    }
    fn stop(&mut self) {
        self.stops += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_audio_interleaves_and_chunks() {
        let a = Audio {
            samples: vec![0.1, 0.2, 0.3],
            sample_rate: 8000,
        };
        let mut f = FakeAudioSource::from_audio(&a, 2, 2);
        let fmt = f.start().unwrap();
        assert_eq!(
            fmt,
            Format {
                sample_rate: 8000,
                channels: 2
            }
        );
        let t = Duration::ZERO;
        assert_eq!(f.read(t).unwrap(), Some(vec![0.1, 0.1, 0.2, 0.2]));
        assert_eq!(f.read(t).unwrap(), Some(vec![0.3, 0.3]));
        assert_eq!(f.read(t).unwrap(), None);
    }

    #[test]
    fn stalled_source_never_ends() {
        let fmt = Format {
            sample_rate: 16_000,
            channels: 1,
        };
        let mut f = FakeAudioSource::stalled(fmt);
        f.start().unwrap();
        for _ in 0..5 {
            assert_eq!(f.read(Duration::ZERO).unwrap(), Some(vec![]));
        }
    }
}
