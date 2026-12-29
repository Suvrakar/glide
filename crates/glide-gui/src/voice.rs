//! Voice input for the task box: 🎤 → record → transcribe on this computer →
//! the text lands in the task box. It never starts a run: the user reviews the
//! text and presses Go as usual.
//!
//! Recording and transcription run on one background thread (a cpal stream
//! must stay on the thread that created it); the UI talks to it over a
//! channel and two flags (stop, cancel). The audio stays in memory on that
//! thread and is dropped right after transcription (or on Cancel).
//!
//! The microphone and whisper code compile only with the `voice` feature;
//! the pipeline itself is injected ([`VoiceDeps`]) so tests use fakes.
use crate::run::Notify;
use glide_voice::{
    record, transcribe_audio, AudioSource, RecordOptions, TranscribeOptions, Transcriber,
    VoiceError,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::Instant;

/// Whether this build has the microphone and the speech model.
pub const VOICE_BUILT: bool = cfg!(feature = "voice");

/// Tooltip of the (disabled) 🎤 button in builds without voice support.
pub const NO_VOICE_TOOLTIP: &str =
    "Built without voice support: cargo install glide-agent --features voice";

/// `[voice]` from the config, resolved by the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceSetup {
    /// Registry name, e.g. `base`.
    pub model: String,
    /// Where models are installed.
    pub models_dir: PathBuf,
    /// The model file is present (it is verified when loaded).
    pub installed: bool,
    /// None = auto-detect.
    pub language: Option<String>,
    pub max_seconds: u32,
    pub auto_stop: bool,
    /// Part of the microphone's name; None = the default device.
    pub device: Option<String>,
}

impl VoiceSetup {
    /// The command that installs the model.
    pub fn download_command(&self) -> String {
        format!("glide voice download-model {}", self.model)
    }
}

/// Shown when the speech model is not installed.
pub fn model_missing_message(model: &str) -> String {
    format!(
        "Voice model not installed: run `glide voice download-model {model}` (or open Settings)"
    )
}

/// A user-facing message for a voice error.
pub fn error_message(e: &VoiceError) -> String {
    match e {
        VoiceError::ModelMissing { name } => model_missing_message(name),
        VoiceError::Empty => "Heard nothing: try again closer to the microphone".into(),
        VoiceError::TooShort => "The recording was too short: try again".into(),
        other => format!("Voice input failed: {other}"),
    }
}

/// Opens the audio source (the microphone opens when it is started).
pub type SourceFactory =
    Box<dyn FnOnce(&VoiceSetup) -> Result<Box<dyn AudioSource>, VoiceError> + Send>;
/// Verifies and loads the speech model.
pub type SttFactory =
    Box<dyn FnOnce(&VoiceSetup) -> Result<Box<dyn Transcriber>, VoiceError> + Send>;

/// The record → transcribe pipeline's outside world. Both factories run on
/// the voice thread, so what they return never has to be `Send`.
pub struct VoiceDeps {
    pub make_source: SourceFactory,
    pub load_stt: SttFactory,
}

/// The real microphone (cpal) and local whisper model.
#[cfg(feature = "voice")]
pub fn real_deps() -> VoiceDeps {
    VoiceDeps {
        make_source: Box::new(|s: &VoiceSetup| {
            Ok(Box::new(glide_voice::CpalSource::new(
                s.device.clone(),
                s.max_seconds,
            )) as Box<dyn AudioSource>)
        }),
        load_stt: Box::new(|s: &VoiceSetup| {
            let spec = glide_voice::ModelSpec::by_name(&s.model)?;
            Ok(
                Box::new(glide_voice::WhisperTranscriber::load(&s.models_dir, spec)?)
                    as Box<dyn Transcriber>,
            )
        }),
    }
}

/// The voice pipeline for this build: `None` without the `voice` feature.
pub fn default_deps() -> Option<VoiceDeps> {
    #[cfg(feature = "voice")]
    {
        Some(real_deps())
    }
    #[cfg(not(feature = "voice"))]
    {
        None
    }
}

/// What the voice thread reports.
#[derive(Debug, Clone, PartialEq, Eq)]
enum VoiceEvent {
    Transcribing,
    /// `None` = cancelled (nothing to show).
    Done(Option<Result<String, String>>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoicePhase {
    Idle,
    Recording,
    Transcribing,
    /// Cancelled; waiting for the voice thread to finish (the microphone
    /// closes within a moment, a transcription in progress runs to its end).
    Cancelling,
}

/// The 🎤 button's look for a given state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicButton {
    pub enabled: bool,
    pub label: &'static str,
    pub tooltip: &'static str,
}

/// `built`: compiled with voice; `unlocked`: no agent run is active.
pub fn mic_button(built: bool, unlocked: bool, phase: VoicePhase) -> MicButton {
    let (enabled, label, tooltip) = if !built {
        (false, "🎤", NO_VOICE_TOOLTIP)
    } else if !unlocked {
        (false, "🎤", "Not available while a run is going")
    } else {
        match phase {
            VoicePhase::Idle => (
                true,
                "🎤",
                "Speak the task: recorded and transcribed on this computer; you review it before Go",
            ),
            VoicePhase::Recording => (true, "⏹", "● Recording… click to stop"),
            VoicePhase::Transcribing => (false, "🎤", "Transcribing…"),
            VoicePhase::Cancelling => (false, "🎤", "Cancelling…"),
        }
    };
    MicButton {
        enabled,
        label,
        tooltip,
    }
}

/// Puts a transcript into the task box: replaces it if empty (or blank),
/// otherwise appends it on a new line.
pub fn insert_transcript(task: &mut String, transcript: &str) {
    let t = transcript.trim();
    if t.is_empty() {
        return;
    }
    if task.trim().is_empty() {
        *task = t.to_string();
    } else {
        let kept = task.trim_end().len();
        task.truncate(kept);
        task.push('\n');
        task.push_str(t);
    }
}

/// The UI's side of voice input.
pub struct VoiceState {
    phase: VoicePhase,
    rx: Option<Receiver<VoiceEvent>>,
    stop: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    started: Option<Instant>,
    /// The last error, shown under the task box until the next attempt.
    pub error: Option<String>,
}

impl Default for VoiceState {
    fn default() -> Self {
        VoiceState {
            phase: VoicePhase::Idle,
            rx: None,
            stop: Arc::new(AtomicBool::new(false)),
            cancel: Arc::new(AtomicBool::new(false)),
            started: None,
            error: None,
        }
    }
}

impl VoiceState {
    pub fn phase(&self) -> VoicePhase {
        self.phase
    }

    pub fn busy(&self) -> bool {
        self.phase != VoicePhase::Idle
    }

    /// Recording or transcribing (Go waits for the text).
    pub fn active(&self) -> bool {
        matches!(self.phase, VoicePhase::Recording | VoicePhase::Transcribing)
    }

    /// Seconds since recording started.
    pub fn elapsed_secs(&self) -> u64 {
        self.started.map_or(0, |s| s.elapsed().as_secs())
    }

    /// Starts recording on a new thread. Ignored if already busy.
    pub fn start(&mut self, setup: VoiceSetup, deps: VoiceDeps, notify: Notify) {
        if self.busy() {
            return;
        }
        self.error = None;
        // Fresh flags: an older cancelled thread keeps its own.
        self.stop = Arc::new(AtomicBool::new(false));
        self.cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let (stop, cancel) = (self.stop.clone(), self.cancel.clone());
        let spawned = std::thread::Builder::new()
            .name("glide-voice".into())
            .spawn(move || {
                let out = work(&setup, deps, &stop, &cancel, &tx, &notify);
                let _ = tx.send(VoiceEvent::Done(out));
                notify();
            });
        match spawned {
            Ok(_) => {
                self.rx = Some(rx);
                self.phase = VoicePhase::Recording;
                self.started = Some(Instant::now());
            }
            Err(e) => self.error = Some(format!("Voice input failed: {e}")),
        }
    }

    /// Stops recording; the clip is then transcribed.
    pub fn stop(&mut self) {
        if self.phase == VoicePhase::Recording {
            self.stop.store(true, Ordering::SeqCst);
        }
    }

    /// Discards the recording (or the transcription in progress).
    /// The 🎤 button stays disabled until the thread reports Done, so two
    /// recordings (or models) never overlap.
    pub fn cancel(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.started = None;
        if self.rx.is_some() {
            self.phase = VoicePhase::Cancelling;
        }
    }

    /// Shows an error without starting anything.
    pub fn fail(&mut self, msg: String) {
        self.error = Some(msg);
    }

    /// Applies the thread's news; a transcript goes into `task`.
    pub fn poll(&mut self, task: &mut String) {
        let Some(rx) = &self.rx else {
            return;
        };
        loop {
            match rx.try_recv() {
                Ok(VoiceEvent::Transcribing) => {
                    if self.phase != VoicePhase::Cancelling {
                        self.phase = VoicePhase::Transcribing;
                    }
                }
                Ok(VoiceEvent::Done(out)) => {
                    let out = if self.phase == VoicePhase::Cancelling {
                        None
                    } else {
                        out
                    };
                    match out {
                        Some(Ok(t)) => insert_transcript(task, &t),
                        Some(Err(e)) => self.error = Some(e),
                        None => {}
                    }
                    self.finish();
                    return;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    if self.phase != VoicePhase::Cancelling {
                        self.error = Some("Voice input stopped unexpectedly".into());
                    }
                    self.finish();
                    return;
                }
            }
        }
    }

    fn finish(&mut self) {
        self.rx = None;
        self.phase = VoicePhase::Idle;
        self.started = None;
    }
}

/// The voice thread: record until stopped, then transcribe and clean.
/// `None` = cancelled. The audio never leaves this function.
fn work(
    setup: &VoiceSetup,
    deps: VoiceDeps,
    stop: &AtomicBool,
    cancel: &AtomicBool,
    tx: &Sender<VoiceEvent>,
    notify: &Notify,
) -> Option<Result<String, String>> {
    if !setup.installed {
        return Some(Err(model_missing_message(&setup.model)));
    }
    let opts = RecordOptions {
        max_seconds: setup.max_seconds,
        auto_stop: setup.auto_stop,
        ..Default::default()
    };
    let recorded = match (deps.make_source)(setup) {
        Ok(mut src) => record(src.as_mut(), &opts, &mut || {
            stop.load(Ordering::SeqCst) || cancel.load(Ordering::SeqCst)
        }),
        Err(e) => Err(e),
    };
    if cancel.load(Ordering::SeqCst) {
        return None;
    }
    let audio = match recorded {
        Ok((audio, _)) => audio,
        Err(e) => return Some(Err(error_message(&e))),
    };
    let _ = tx.send(VoiceEvent::Transcribing);
    notify();
    let mut stt = match (deps.load_stt)(setup) {
        Ok(s) => s,
        Err(e) => return Some(Err(error_message(&e))),
    };
    if cancel.load(Ordering::SeqCst) {
        return None;
    }
    let topts = TranscribeOptions {
        language: setup.language.clone(),
        threads: None,
    };
    let text = transcribe_audio(stt.as_mut(), &audio, &topts);
    drop(audio);
    drop(stt);
    if cancel.load(Ordering::SeqCst) {
        return None;
    }
    Some(text.map_err(|e| error_message(&e)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use glide_voice::testkit::MockTranscriber;
    use glide_voice::{FakeAudioSource, Format};
    use std::sync::Mutex;
    use std::time::Duration;

    const MONO16: Format = Format {
        sample_rate: 16_000,
        channels: 1,
    };

    fn setup() -> VoiceSetup {
        VoiceSetup {
            model: "base".into(),
            models_dir: PathBuf::from("/nonexistent"),
            installed: true,
            language: None,
            max_seconds: 30,
            auto_stop: false,
            device: None,
        }
    }

    fn notify() -> Notify {
        Arc::new(|| {})
    }

    /// One second of quiet audio, then the source ends.
    fn one_second() -> FakeAudioSource {
        FakeAudioSource::new(MONO16, vec![vec![0.0; 1600]; 10])
    }

    /// Records how many samples the transcriber got.
    struct Shared(MockTranscriber, Arc<Mutex<Vec<usize>>>);

    impl Transcriber for Shared {
        fn transcribe(
            &mut self,
            audio: &[f32],
            opts: &TranscribeOptions,
        ) -> Result<String, VoiceError> {
            self.1.lock().unwrap().push(audio.len());
            self.0.transcribe(audio, opts)
        }
    }

    fn deps(src: FakeAudioSource, stt: MockTranscriber) -> (VoiceDeps, Arc<Mutex<Vec<usize>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let c = calls.clone();
        let d = VoiceDeps {
            make_source: Box::new(move |_| Ok(Box::new(src) as Box<dyn AudioSource>)),
            load_stt: Box::new(move |_| Ok(Box::new(Shared(stt, c)) as Box<dyn Transcriber>)),
        };
        (d, calls)
    }

    /// Polls until the voice thread is done.
    fn settle(v: &mut VoiceState, task: &mut String) {
        for _ in 0..500 {
            v.poll(task);
            if !v.busy() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("voice thread did not finish");
    }

    fn speak(task: &str, src: FakeAudioSource, stt: MockTranscriber) -> (String, VoiceState) {
        let mut v = VoiceState::default();
        let mut task = task.to_string();
        let (d, _) = deps(src, stt);
        v.start(setup(), d, notify());
        assert_eq!(v.phase(), VoicePhase::Recording);
        settle(&mut v, &mut task);
        (task, v)
    }

    #[test]
    fn transcript_lands_in_an_empty_task_box() {
        let (task, v) = speak(
            "",
            one_second(),
            MockTranscriber::says(" open the  calculator "),
        );
        assert_eq!(task, "open the calculator");
        assert_eq!(v.error, None);
        assert_eq!(v.phase(), VoicePhase::Idle);
    }

    #[test]
    fn transcript_is_appended_on_a_new_line() {
        let (task, _) = speak(
            "open firefox\n",
            one_second(),
            MockTranscriber::says("then go to example.org"),
        );
        assert_eq!(task, "open firefox\nthen go to example.org");
        let (task, _) = speak("  \n", one_second(), MockTranscriber::says("hi there"));
        assert_eq!(task, "hi there");
    }

    #[test]
    fn insert_transcript_rules() {
        let mut t = String::new();
        insert_transcript(&mut t, "  ");
        assert_eq!(t, "");
        insert_transcript(&mut t, "a");
        insert_transcript(&mut t, "b");
        assert_eq!(t, "a\nb");
    }

    #[test]
    fn errors_surface_and_leave_the_box_alone() {
        let (task, v) = speak("keep", one_second(), MockTranscriber::says("[BLANK_AUDIO]"));
        assert_eq!(task, "keep");
        assert!(
            v.error.as_deref().unwrap().starts_with("Heard nothing"),
            "{:?}",
            v.error
        );

        let (task, v) = speak("", one_second(), MockTranscriber::fails("boom"));
        assert_eq!(task, "");
        assert!(v.error.as_deref().unwrap().contains("boom"));

        let (_, v) = speak(
            "",
            FakeAudioSource::stalled(MONO16),
            MockTranscriber::says("x"),
        );
        assert!(v
            .error
            .as_deref()
            .unwrap()
            .contains("no audio from the microphone"));

        let mut v = VoiceState::default();
        let mut task = String::new();
        v.start(
            setup(),
            VoiceDeps {
                make_source: Box::new(|_| Err(VoiceError::NoDevice)),
                load_stt: Box::new(|_| {
                    Ok(Box::new(MockTranscriber::says("x")) as Box<dyn Transcriber>)
                }),
            },
            notify(),
        );
        settle(&mut v, &mut task);
        assert!(v.error.as_deref().unwrap().contains("no microphone found"));
    }

    #[test]
    fn missing_model_is_reported_before_the_mic_opens() {
        let opened = Arc::new(AtomicBool::new(false));
        let o = opened.clone();
        let mut v = VoiceState::default();
        let mut task = String::new();
        v.start(
            VoiceSetup {
                installed: false,
                ..setup()
            },
            VoiceDeps {
                make_source: Box::new(move |_| {
                    o.store(true, Ordering::SeqCst);
                    Ok(Box::new(one_second()) as Box<dyn AudioSource>)
                }),
                load_stt: Box::new(|_| {
                    Ok(Box::new(MockTranscriber::says("x")) as Box<dyn Transcriber>)
                }),
            },
            notify(),
        );
        settle(&mut v, &mut task);
        assert_eq!(
            v.error.as_deref(),
            Some("Voice model not installed: run `glide voice download-model base` (or open Settings)")
        );
        assert!(!opened.load(Ordering::SeqCst));
        assert_eq!(
            error_message(&VoiceError::ModelMissing {
                name: "small".into()
            }),
            model_missing_message("small")
        );
    }

    /// Endless quiet audio, slowly, until stopped.
    struct Endless(Arc<AtomicBool>);

    impl AudioSource for Endless {
        fn start(&mut self) -> Result<Format, VoiceError> {
            Ok(MONO16)
        }
        fn read(&mut self, _t: Duration) -> Result<Option<Vec<f32>>, VoiceError> {
            // 0.1 s of audio per read: enough for the 0.3 s minimum even on a
            // slow CI machine where the sleep below takes much longer.
            std::thread::sleep(Duration::from_millis(5));
            Ok(Some(vec![0.0; 1600]))
        }
        fn stop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    fn endless_deps(stopped: Arc<AtomicBool>) -> (VoiceDeps, Arc<Mutex<Vec<usize>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let c = calls.clone();
        let d = VoiceDeps {
            make_source: Box::new(move |_| Ok(Box::new(Endless(stopped)) as Box<dyn AudioSource>)),
            load_stt: Box::new(move |_| {
                Ok(Box::new(Shared(MockTranscriber::says("spoken"), c)) as Box<dyn Transcriber>)
            }),
        };
        (d, calls)
    }

    #[test]
    fn stop_transcribes_what_was_recorded() {
        let stopped = Arc::new(AtomicBool::new(false));
        let (d, calls) = endless_deps(stopped.clone());
        let mut v = VoiceState::default();
        let mut task = String::new();
        v.start(setup(), d, notify());
        std::thread::sleep(Duration::from_millis(400));
        v.stop();
        settle(&mut v, &mut task);
        assert_eq!(task, "spoken");
        assert!(stopped.load(Ordering::SeqCst), "the microphone is closed");
        assert_eq!(calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn cancel_discards_the_audio() {
        let stopped = Arc::new(AtomicBool::new(false));
        let (d, calls) = endless_deps(stopped.clone());
        let mut v = VoiceState::default();
        let mut task = "typed".to_string();
        v.start(setup(), d, notify());
        std::thread::sleep(Duration::from_millis(400));
        v.cancel();
        // Until the old thread reports Done, nothing new can start.
        assert_eq!(v.phase(), VoicePhase::Cancelling);
        assert!(!v.active(), "Go is not blocked");
        assert!(!mic_button(true, true, v.phase()).enabled);
        let (again, _) = endless_deps(Arc::new(AtomicBool::new(false)));
        v.start(setup(), again, notify());
        assert_eq!(v.phase(), VoicePhase::Cancelling, "no second mic");
        settle(&mut v, &mut task);
        assert_eq!(v.phase(), VoicePhase::Idle);
        assert!(stopped.load(Ordering::SeqCst), "the microphone is closed");
        assert_eq!(task, "typed");
        assert_eq!(v.error, None);
        assert!(calls.lock().unwrap().is_empty(), "nothing was transcribed");
    }

    #[test]
    fn button_states() {
        let off = mic_button(false, true, VoicePhase::Idle);
        assert!(!off.enabled);
        assert_eq!(off.tooltip, NO_VOICE_TOOLTIP);
        assert!(
            !mic_button(true, false, VoicePhase::Idle).enabled,
            "locked during runs"
        );
        assert!(!mic_button(false, false, VoicePhase::Idle).enabled);
        assert!(mic_button(true, true, VoicePhase::Idle).enabled);
        let rec = mic_button(true, true, VoicePhase::Recording);
        assert!(rec.enabled);
        assert_eq!(rec.tooltip, "● Recording… click to stop");
        assert!(!mic_button(true, true, VoicePhase::Transcribing).enabled);
        assert!(!mic_button(true, true, VoicePhase::Cancelling).enabled);
        assert_eq!(VOICE_BUILT, cfg!(feature = "voice"));
        assert_eq!(default_deps().is_some(), VOICE_BUILT);
    }
}
