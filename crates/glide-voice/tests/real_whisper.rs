//! Manual smoke test only (never in automation): needs a real speech WAV in
//! `GLIDE_SPEECH_WAV` and the `base` model installed by
//! `glide voice download-model base`.
#![cfg(feature = "whisper")]

use glide_voice::whisper::WhisperTranscriber;
use glide_voice::{read_wav, transcribe_audio, ModelSpec, TranscribeOptions};

#[test]
#[ignore = "needs a real model and speech recording"]
fn transcribes_real_speech() {
    let wav = std::env::var("GLIDE_SPEECH_WAV").expect("set GLIDE_SPEECH_WAV");
    let dir = std::env::var("GLIDE_MODELS_DIR")
        .expect("set GLIDE_MODELS_DIR to <data dir>/models/whisper");
    let (audio, _) = read_wav(std::path::Path::new(&wav)).unwrap();
    let mut t = WhisperTranscriber::load(
        std::path::Path::new(&dir),
        ModelSpec::by_name("base").unwrap(),
    )
    .unwrap();
    let text = transcribe_audio(&mut t, &audio, &TranscribeOptions::default()).unwrap();
    println!("{text}");
    assert!(!text.is_empty());
}
