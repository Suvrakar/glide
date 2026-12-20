//! Fixture WAV → fake microphone → recorder → mock STT → review. No real mic or model.
use glide_voice::testkit::MockTranscriber;
use glide_voice::{
    read_wav, record, review_transcript, transcribe_audio, FakeAudioSource, RecordOptions, Review,
    StopReason, TranscribeOptions,
};
use std::path::Path;

#[test]
fn fixture_wav_through_fake_mic_and_mock_stt() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone-48k-stereo.wav");
    let (audio, channels) = read_wav(&path).unwrap();
    assert_eq!(audio.sample_rate, 48_000);
    assert_eq!(channels, 2);

    let mut src = FakeAudioSource::from_audio(&audio, 2, 480);
    let opts = RecordOptions {
        max_seconds: 5,
        ..Default::default()
    };
    let (rec, why) = record(&mut src, &opts, &mut || false).unwrap();
    assert_eq!(why, StopReason::SourceEnded);
    assert!((rec.seconds() - 0.3).abs() < 0.01, "{}", rec.seconds());

    let mut stt = MockTranscriber::says(" Open the calculator. ");
    let text = transcribe_audio(&mut stt, &rec, &TranscribeOptions::default()).unwrap();
    assert_eq!(text, "Open the calculator.");
    assert_eq!(stt.calls.len(), 1);
    assert!(stt.calls[0].abs_diff(4800) <= 2, "{}", stt.calls[0]);

    let mut lines = vec!["y".to_string()].into_iter();
    let mut out = Vec::new();
    assert_eq!(
        review_transcript(&text, &mut || lines.next(), &mut out),
        Review::Run {
            task: "Open the calculator.".into(),
            edited: false
        }
    );
}
