//! The push-to-talk recording loop.
use crate::audio::{downmix, rms};
use crate::{Audio, AudioSource, VoiceError};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct RecordOptions {
    /// Hard limit, clamped to 1..=300.
    pub max_seconds: u32,
    /// Also stop after `silence_ms` of silence that follows speech.
    pub auto_stop: bool,
    pub silence_ms: u32,
    /// RMS level counted as speech (0.01 ≈ -40 dBFS).
    pub threshold: f32,
    /// How long one read may wait for audio.
    pub poll: Duration,
    /// Consecutive empty reads before the source counts as stalled.
    pub stall_reads: u32,
    /// Shorter clips are rejected.
    pub min_seconds: f32,
}

impl Default for RecordOptions {
    fn default() -> Self {
        RecordOptions {
            max_seconds: 30,
            auto_stop: false,
            silence_ms: 1500,
            threshold: 0.01,
            poll: Duration::from_millis(50),
            stall_reads: 100,
            min_seconds: 0.3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    User,
    Silence,
    MaxDuration,
    SourceEnded,
}

/// Records mono audio at the source's native rate. `stop()` is polled after every read.
/// Duration is counted from samples, never from the wall clock.
pub fn record(
    src: &mut dyn AudioSource,
    opts: &RecordOptions,
    stop: &mut dyn FnMut() -> bool,
) -> Result<(Audio, StopReason), VoiceError> {
    let guard = StopGuard(src);
    let format = guard.0.start()?;
    let rate = format.sample_rate.max(1);
    let channels = usize::from(format.channels.max(1));
    let max_frames = opts.max_seconds.clamp(1, 300) as usize * rate as usize;
    let mut mono: Vec<f32> = Vec::new();
    // Samples of a frame split across two chunks.
    let mut pending: Vec<f32> = Vec::new();
    let mut vad = Vad::new(rate, opts);
    let mut empty_reads = 0u32;

    let reason = loop {
        match guard.0.read(opts.poll)? {
            None => break StopReason::SourceEnded,
            Some(chunk) if chunk.is_empty() => {
                empty_reads += 1;
                if empty_reads >= opts.stall_reads.max(1) {
                    return Err(VoiceError::Stalled);
                }
            }
            Some(chunk) => {
                empty_reads = 0;
                pending.extend_from_slice(&chunk);
                let whole = pending.len() / channels * channels;
                let room = (max_frames - mono.len()) * channels;
                let take = whole.min(room);
                mono.extend(downmix(&pending[..take], format.channels));
                pending.drain(..whole);
                if opts.auto_stop && vad.feed(&mono) {
                    break StopReason::Silence;
                }
            }
        }
        if stop() {
            break StopReason::User;
        }
        if mono.len() >= max_frames {
            break StopReason::MaxDuration;
        }
    };
    drop(guard);
    let audio = Audio {
        samples: mono,
        sample_rate: rate,
    };
    if audio.seconds() + 1e-4 < opts.min_seconds {
        return Err(VoiceError::TooShort);
    }
    Ok((audio, reason))
}

/// Stops the source however `record` exits (including `?` and errors).
struct StopGuard<'a>(&'a mut dyn AudioSource);

impl Drop for StopGuard<'_> {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Energy-based voice activity on 30 ms frames.
struct Vad {
    frame: usize,
    done: usize,
    threshold: f32,
    loud_run: u32,
    speech: bool,
    quiet_run: u32,
    quiet_frames_to_stop: u32,
}

impl Vad {
    const FRAME_MS: u32 = 30;
    const SPEECH_FRAMES: u32 = 3;

    fn new(rate: u32, opts: &RecordOptions) -> Vad {
        Vad {
            frame: (rate as usize * Self::FRAME_MS as usize / 1000).max(1),
            done: 0,
            threshold: opts.threshold,
            loud_run: 0,
            speech: false,
            quiet_run: 0,
            quiet_frames_to_stop: opts.silence_ms.div_ceil(Self::FRAME_MS).max(1),
        }
    }

    /// Looks at the newly completed frames of `mono`; true once enough
    /// silence follows speech.
    fn feed(&mut self, mono: &[f32]) -> bool {
        while self.done + self.frame <= mono.len() {
            let loud = rms(&mono[self.done..self.done + self.frame]) >= self.threshold;
            self.done += self.frame;
            if loud {
                self.loud_run += 1;
                self.quiet_run = 0;
                if self.loud_run >= Self::SPEECH_FRAMES {
                    self.speech = true;
                }
            } else {
                self.loud_run = 0;
                if self.speech {
                    self.quiet_run += 1;
                    if self.quiet_run >= self.quiet_frames_to_stop {
                        return true;
                    }
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::sine;
    use crate::{FakeAudioSource, Format};

    const MONO16: Format = Format {
        sample_rate: 16_000,
        channels: 1,
    };

    fn chunked(samples: &[f32], chunk: usize) -> Vec<Vec<f32>> {
        samples.chunks(chunk).map(<[f32]>::to_vec).collect()
    }

    fn never() -> impl FnMut() -> bool {
        || false
    }

    #[test]
    fn stops_when_user_flag_set() {
        let mut src = FakeAudioSource::new(MONO16, chunked(&vec![0.0; 16_000 * 5], 1600));
        let mut calls = 0;
        let mut stop = || {
            calls += 1;
            calls == 3
        };
        let (a, why) = record(&mut src, &RecordOptions::default(), &mut stop).unwrap();
        assert_eq!(why, StopReason::User);
        assert_eq!(a.samples.len(), 3 * 1600);
        assert_eq!(src.stops, 1);
    }

    #[test]
    fn stops_at_max_duration() {
        let mut src = FakeAudioSource::new(MONO16, chunked(&vec![0.0; 16_000 * 10], 1600));
        let opts = RecordOptions {
            max_seconds: 2,
            ..Default::default()
        };
        let (a, why) = record(&mut src, &opts, &mut never()).unwrap();
        assert_eq!(why, StopReason::MaxDuration);
        assert_eq!(a.samples.len(), 32_000);
    }

    #[test]
    fn max_duration_is_clamped() {
        let mut src = FakeAudioSource::new(MONO16, chunked(&vec![0.0; 16_000 * 3], 1600));
        let opts = RecordOptions {
            max_seconds: 0,
            ..Default::default()
        };
        let (a, why) = record(&mut src, &opts, &mut never()).unwrap();
        assert_eq!(why, StopReason::MaxDuration);
        assert_eq!(a.samples.len(), 16_000);
    }

    #[test]
    fn auto_stop_after_speech_then_silence() {
        let mut s = vec![0.0; 8_000];
        s.extend(sine(440.0, 1.0, 16_000, 0.3));
        s.extend(vec![0.0; 48_000]);
        let mut src = FakeAudioSource::new(MONO16, chunked(&s, 1600));
        let opts = RecordOptions {
            auto_stop: true,
            silence_ms: 1500,
            ..Default::default()
        };
        let (a, why) = record(&mut src, &opts, &mut never()).unwrap();
        assert_eq!(why, StopReason::Silence);
        assert!((a.seconds() - 3.0).abs() <= 0.1, "{}", a.seconds());
    }

    #[test]
    fn leading_silence_does_not_auto_stop() {
        let mut src = FakeAudioSource::new(MONO16, chunked(&vec![0.0; 40_000], 1600));
        let opts = RecordOptions {
            auto_stop: true,
            ..Default::default()
        };
        let (a, why) = record(&mut src, &opts, &mut never()).unwrap();
        assert_eq!(why, StopReason::SourceEnded);
        assert_eq!(a.samples.len(), 40_000);
    }

    #[test]
    fn stall_is_an_error() {
        let mut src = FakeAudioSource::stalled(MONO16);
        let opts = RecordOptions {
            stall_reads: 3,
            ..Default::default()
        };
        assert!(matches!(
            record(&mut src, &opts, &mut never()),
            Err(VoiceError::Stalled)
        ));
        assert_eq!(src.stops, 1, "the source is stopped on error paths too");
    }

    #[test]
    fn too_short_is_an_error() {
        let mut src = FakeAudioSource::new(MONO16, vec![vec![0.0; 1600]]);
        assert!(matches!(
            record(&mut src, &RecordOptions::default(), &mut never()),
            Err(VoiceError::TooShort)
        ));
        assert_eq!(src.stops, 1);
    }

    #[test]
    fn stereo_48k_is_downmixed() {
        let fmt = Format {
            sample_rate: 48_000,
            channels: 2,
        };
        let interleaved: Vec<f32> = (0..48_000).map(|i| (i % 2) as f32).collect();
        // Odd chunk size: frames split across chunk boundaries must survive.
        let mut src = FakeAudioSource::new(fmt, chunked(&interleaved, 4801));
        let (a, why) = record(&mut src, &RecordOptions::default(), &mut never()).unwrap();
        assert_eq!(why, StopReason::SourceEnded);
        assert_eq!(a.sample_rate, 48_000);
        assert_eq!(a.samples.len(), interleaved.len() / 2);
        assert!(a.samples.iter().all(|&s| (s - 0.5).abs() < 1e-6));
    }
}
