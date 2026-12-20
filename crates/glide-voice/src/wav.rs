//! WAV file input (fixtures and `glide voice transcribe`).
use crate::audio::downmix;
use crate::{Audio, VoiceError};
use std::path::Path;

/// Reads a PCM (8–32 bit int) or 32-bit float WAV and downmixes it to mono.
/// Also returns the file's original channel count.
pub fn read_wav(path: &Path) -> Result<(Audio, u16), VoiceError> {
    let wav_err = |e: hound::Error| VoiceError::Wav(e.to_string());
    let mut reader = hound::WavReader::open(path).map_err(wav_err)?;
    let spec = reader.spec();
    let interleaved: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .collect::<Result<_, _>>()
            .map_err(wav_err)?,
        hound::SampleFormat::Int => {
            if !(8..=32).contains(&spec.bits_per_sample) {
                return Err(VoiceError::Wav(format!(
                    "unsupported {}-bit samples",
                    spec.bits_per_sample
                )));
            }
            let scale = (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 / scale))
                .collect::<Result<_, _>>()
                .map_err(wav_err)?
        }
    };
    if spec.channels == 0 || spec.sample_rate == 0 {
        return Err(VoiceError::Wav("invalid format".into()));
    }
    Ok((
        Audio {
            samples: downmix(&interleaved, spec.channels),
            sample_rate: spec.sample_rate,
        },
        spec.channels,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_float_and_int_wavs() {
        let dir = std::env::temp_dir().join(format!("glide-voice-wav-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("f.wav");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 22_050,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut w = hound::WavWriter::create(&f, spec).unwrap();
        for s in [0.5f32, 0.0, -0.5, -0.5] {
            w.write_sample(s).unwrap();
        }
        w.finalize().unwrap();
        let (a, ch) = read_wav(&f).unwrap();
        assert_eq!(ch, 2);
        assert_eq!(a.sample_rate, 22_050);
        assert_eq!(a.samples, vec![0.25, -0.5]);

        let i = dir.join("i.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&i, spec).unwrap();
        w.write_sample(i16::MIN).unwrap();
        w.write_sample(0i16).unwrap();
        w.finalize().unwrap();
        let (a, ch) = read_wav(&i).unwrap();
        assert_eq!(ch, 1);
        assert_eq!(a.samples, vec![-1.0, 0.0]);

        assert!(matches!(
            read_wav(&dir.join("missing.wav")),
            Err(VoiceError::Wav(_))
        ));
        std::fs::remove_dir_all(&dir).ok();
    }
}
