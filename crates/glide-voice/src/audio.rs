//! Mono f32 audio and the small DSP helpers the pipeline needs.

/// The sample rate whisper.cpp expects.
pub const WHISPER_RATE: u32 = 16_000;

/// Mono audio.
#[derive(Debug, Clone, PartialEq)]
pub struct Audio {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

impl Audio {
    pub fn seconds(&self) -> f32 {
        if self.sample_rate == 0 {
            return 0.0;
        }
        self.samples.len() as f32 / self.sample_rate as f32
    }
}

/// Average interleaved channels into mono. A trailing partial frame is dropped.
pub fn downmix(interleaved: &[f32], channels: u16) -> Vec<f32> {
    let ch = usize::from(channels.max(1));
    if ch == 1 {
        return interleaved.to_vec();
    }
    interleaved
        .chunks_exact(ch)
        .map(|f| f.iter().sum::<f32>() / ch as f32)
        .collect()
}

/// Resample to 16 kHz: moving-average low-pass (when downsampling) followed by
/// linear interpolation. Speech-grade, which is all Whisper needs.
pub fn resample_to_16k(a: &Audio) -> Audio {
    let rate = a.sample_rate;
    if rate == WHISPER_RATE || rate == 0 || a.samples.is_empty() {
        return Audio {
            samples: if rate == WHISPER_RATE {
                a.samples.clone()
            } else {
                Vec::new()
            },
            sample_rate: WHISPER_RATE,
        };
    }
    let filtered = if rate > WHISPER_RATE {
        let window = ((rate as f64 / WHISPER_RATE as f64).round() as usize).max(1);
        moving_average(&a.samples, window)
    } else {
        a.samples.clone()
    };
    let out_len = (a.samples.len() as u64 * u64::from(WHISPER_RATE) / u64::from(rate)) as usize;
    let step = rate as f64 / WHISPER_RATE as f64;
    let last = filtered.len() - 1;
    let samples = (0..out_len)
        .map(|i| {
            let pos = i as f64 * step;
            let i0 = (pos.floor() as usize).min(last);
            let i1 = (i0 + 1).min(last);
            let frac = (pos - i0 as f64) as f32;
            filtered[i0] + (filtered[i1] - filtered[i0]) * frac
        })
        .collect();
    Audio {
        samples,
        sample_rate: WHISPER_RATE,
    }
}

/// Centred moving average with a running sum (O(n)); edges average what exists.
fn moving_average(s: &[f32], window: usize) -> Vec<f32> {
    if window <= 1 {
        return s.to_vec();
    }
    let before = (window - 1) / 2;
    let after = window / 2;
    let mut prefix = Vec::with_capacity(s.len() + 1);
    prefix.push(0.0f64);
    for &x in s {
        let last = *prefix.last().unwrap_or(&0.0);
        prefix.push(last + f64::from(x));
    }
    (0..s.len())
        .map(|i| {
            let lo = i.saturating_sub(before);
            let hi = (i + after + 1).min(s.len());
            ((prefix[hi] - prefix[lo]) / (hi - lo) as f64) as f32
        })
        .collect()
}

/// Root mean square; 0 for an empty slice.
pub fn rms(s: &[f32]) -> f32 {
    if s.is_empty() {
        return 0.0;
    }
    (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt()
}

pub fn i16_to_f32(s: i16) -> f32 {
    f32::from(s) / 32_768.0
}

pub fn u16_to_f32(s: u16) -> f32 {
    (f32::from(s) - 32_768.0) / 32_768.0
}

#[cfg(test)]
pub(crate) fn sine(freq: f32, seconds: f32, rate: u32, amp: f32) -> Vec<f32> {
    let n = (seconds * rate as f32).round() as usize;
    (0..n)
        .map(|i| amp * (2.0 * std::f32::consts::PI * freq * i as f32 / rate as f32).sin())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zero_crossings(s: &[f32]) -> usize {
        s.windows(2)
            .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
            .count()
    }

    #[test]
    fn downmix_averages_channels() {
        assert_eq!(downmix(&[1.0, 0.0, 0.5, 0.5], 2), vec![0.5, 0.5]);
        assert_eq!(downmix(&[0.1, 0.2], 1), vec![0.1, 0.2]);
    }

    #[test]
    fn resample_48k_to_16k_keeps_length_and_pitch() {
        let a = Audio {
            samples: sine(1000.0, 1.0, 48_000, 0.5),
            sample_rate: 48_000,
        };
        let r = resample_to_16k(&a);
        assert_eq!(r.sample_rate, 16_000);
        assert!(r.samples.len().abs_diff(16_000) <= 1, "{}", r.samples.len());
        let zc = zero_crossings(&r.samples);
        assert!(zc.abs_diff(2000) <= 20, "zero crossings {zc}");
    }

    #[test]
    fn resample_44100_length() {
        let a = Audio {
            samples: sine(440.0, 1.0, 44_100, 0.5),
            sample_rate: 44_100,
        };
        let r = resample_to_16k(&a);
        assert!(r.samples.len().abs_diff(16_000) <= 1, "{}", r.samples.len());
    }

    #[test]
    fn resample_identity_at_16k() {
        let a = Audio {
            samples: sine(440.0, 0.5, 16_000, 0.5),
            sample_rate: 16_000,
        };
        assert_eq!(resample_to_16k(&a), a);
    }

    #[test]
    fn int_conversion_bounds() {
        assert_eq!(i16_to_f32(i16::MIN), -1.0);
        assert!((i16_to_f32(i16::MAX) - 1.0).abs() < 1e-3);
        assert!(u16_to_f32(32_768).abs() < 1e-6);
        assert_eq!(u16_to_f32(0), -1.0);
    }

    #[test]
    fn rms_of_known_signals() {
        assert_eq!(rms(&[]), 0.0);
        assert!((rms(&[0.5, -0.5]) - 0.5).abs() < 1e-6);
        assert_eq!(
            Audio {
                samples: vec![0.0; 8000],
                sample_rate: 16_000
            }
            .seconds(),
            0.5
        );
    }
}
