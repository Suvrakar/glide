//! Writes `tests/fixtures/tone-48k-stereo.wav`: 0.3 s, 48 kHz, stereo, i16 —
//! 0.15 s of a 440 Hz tone at amplitude 0.3, then 0.15 s of silence.
//!
//! `cargo run -p glide-voice --example make_fixture`
use std::path::Path;

fn main() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone-48k-stereo.wav");
    std::fs::create_dir_all(path.parent().expect("fixture dir")).expect("create fixture dir");
    let rate = 48_000u32;
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).expect("create wav");
    let tone = (rate as f32 * 0.15) as usize;
    let total = (rate as f32 * 0.3) as usize;
    for i in 0..total {
        let v = if i < tone {
            0.3 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / rate as f32).sin()
        } else {
            0.0
        };
        let s = (v * i16::MAX as f32).round() as i16;
        w.write_sample(s).expect("write");
        w.write_sample(s).expect("write");
    }
    w.finalize().expect("finalize wav");
    println!("wrote {}", path.display());
}
