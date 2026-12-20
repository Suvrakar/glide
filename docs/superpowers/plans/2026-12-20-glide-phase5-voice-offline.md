# Glide Phase 5: Voice + Offline Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Two things:
1. `glide listen`: you talk to Glide. You press Enter, speak, and press Enter again. Glide transcribes the speech **locally** with whisper.cpp, shows you the transcript, and runs it as a `glide do` task only after you confirm it (or edit it and then confirm).
2. **Offline preset:** `glide do --offline` / `glide listen --offline` / `[model] preset = "offline"` guarantees that a run never leaves the machine:
   - the only model allowed is Ollama on a loopback address;
   - the HTTP client ignores proxy env vars, refuses redirects and pins `localhost` to 127.0.0.1;
   - speech-to-text is local;
   - cloud providers are rejected.

   The docs list recommended local vision models.

**Release:** v0.6. Branch `phase5-voice-offline`, cut from `main` after Phase 3 (and ideally Phase 4) has merged.

Touch points with earlier phases:
- Every caller of `config::build_provider` must go through the new `config::prepare_model`. Today that is only `run_do`. After Phase 3 it also includes `glide run` healing.
- Phase 4's overlay or hotkey may later drive `glide_voice::record` through the same `AudioSource` API. This plan doesn't wire a global hotkey.

**Architecture:**
- **New crate `glide-voice`.** Its default build is a pure-Rust core with no C deps, which builds and tests on all three CI OSes:
  - `audio`: `Audio { samples, sample_rate }` (mono f32), `downmix`, `resample_to_16k`, `rms`.
  - `source`: `trait AudioSource` and `FakeAudioSource`.
  - `record`: the push-to-talk loop: stop flag, optional silence auto-stop, max duration, stall detection. It's deterministic because time = samples / rate.
  - `transcribe`: `trait Transcriber`, `TranscribeOptions`, `clean_transcript`.
  - `review`: `review_transcript`, the confirm/edit/cancel dialogue, with injected I/O.
  - `models`: the pinned registry of whisper.cpp ggml models (URL at a fixed Hugging Face commit, SHA-256, size), `verify_file`, and a streaming verified downloader.
  - `wav`: `read_wav` (hound).
  - `testkit`: `MockTranscriber`.
- **Opt-in heavy backends behind cargo features:**
  - `mic` → `cpal` (`CpalSource`, `list_input_devices`);
  - `whisper` → `whisper-rs` (`WhisperTranscriber`).

  The binary crate `glide-agent` exposes one feature, `voice = ["glide-voice/mic", "glide-voice/whisper"]`. It's **off by default**, so `cargo install glide-agent` needs no cmake or C++ toolchain. Release binaries (Phase 6 cargo-dist) turn it on. Without it, `glide listen` exits 1 with "built without voice support; reinstall with `cargo install glide-agent --features voice`". `glide voice list` and `glide voice download-model` always work.
- **Offline enforcement** has two layers:
  - `glide` binary: `config::prepare_model(cfg, offline)` refuses non-Ollama providers and non-loopback base URLs before any backend or portal is opened.
  - `glide-models`: `OpenAiCompat::local(..)` re-checks loopback and builds a client with `.no_proxy()`, `redirect::Policy::none()` and `localhost` resolved to 127.0.0.1 (no DNS lookup).
- **Safety:** a transcript is **untrusted input, exactly like a typed task.**
  - It's cleaned (non-speech tags removed, control/bidi/zero-width characters stripped, capped at 500 chars), always shown, and run only after an explicit `y`.
  - Lines typed before the prompt appeared are discarded.
  - The task then goes through the unchanged `glide do` path: policy, local confirmation, step limit, audit.
  - An audit entry records the confirmed transcript.
  - Audio stays in memory only. It's never written to disk and never sent anywhere.

**Tech stack (with reasons):**

| Need | Choice | Why / alternatives rejected |
|---|---|---|
| Mic capture | `cpal = "0.18"` (Apache-2.0, MSRV 1.85), default features | The standard cross-platform audio I/O crate: WASAPI, CoreAudio, ALSA (PipeWire and Pulse reach it through their ALSA plugins). On Linux it **always** needs `libasound2-dev` at build time and libasound at runtime (present on every desktop). Its optional `pipewire` feature uses pipewire 0.10, the version the workspace already has, but ALSA stays mandatory, so the feature adds nothing; leave it off. |
| Local STT | `whisper-rs = "0.16"` (Unlicense) → `whisper-rs-sys 0.15` (Unlicense, MSRV 1.88) → vendored whisper.cpp/ggml (MIT), CPU-only, statically linked | whisper.cpp is the fastest CPU Whisper (hand-tuned SIMD, quantized q5_1 models). The model is a single file. About 20 normal transitive crates (51 including build deps: bindgen and cmake are already in our lockfile). Cost: cmake and a C++ compiler at build time, plus libclang for bindgen (clang is already in CI; bindgen falls back to bundled bindings if libclang is missing). That cost is why it sits behind a feature. |
| (rejected) pure-Rust STT | `candle-core`/`candle-transformers 0.11` + `tokenizers` | MIT/Apache, and no cmake. But it's about **180 crates** (gemm, half, safetensors, tokenizers + regex stack), no declared MSRV, three files per model (weights + config.json + tokenizer.json), and slower than whisper.cpp on CPU, with a larger binary and much longer compile and disk use. That's a bad trade on a 15 GB disk. Also rejected: `vosk` (needs a prebuilt shared libvosk) and `sherpa-rs` (downloads onnxruntime). |
| WAV I/O | `hound = "3.5"` (Apache-2.0, pure Rust, no deps) | Fixture loading and `glide voice transcribe <wav>`. |
| Resampling | hand-written (≈40 lines): moving-average low-pass + linear interpolation to 16 kHz | Speech-grade quality is enough for Whisper. `rubato` would add a dependency for no gain. |
| Hashing | `sha2 = "0.11"` (MIT/Apache, MSRV 1.88, already in Cargo.lock) | Verify the model on download **and before every load**. whisper.cpp parses the file in C, so never feed it an unverified file. Hex-encode with `format!("{:02x}")`; no `hex` crate. |
| Download | existing `reqwest 0.13` (`chunk()` streaming, `https_only`, custom redirect policy) + `tokio` | No new HTTP stack. |
| URL parsing | `reqwest::Url` (re-export of `url 2.5`, already locked) | Correct userinfo, IPv6 and host handling for the loopback check. It replaces the hand parser in `key_safe_for_ollama`. |

**Pinned models** come from `https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/<file>`. The model weights are MIT (OpenAI Whisper). Quantized q5_1 keeps disk use low and is faster on CPU, with minimal accuracy loss. The values below were taken from the HF API (`lfs.oid` = SHA-256) on 2026-12-20:

| name | file | bytes | sha256 |
|---|---|---|---|
| `tiny` | `ggml-tiny-q5_1.bin` | 32152673 | `818710568da3ca15689e31a743197b520007872ff9576237bda97bd1b469c3d7` |
| `tiny.en` | `ggml-tiny.en-q5_1.bin` | 32166155 | `c77c5766f1cef09b6b7d47f21b546cbddd4157886b3b5d6d4f709e91e66c7c2b` |
| `base` (default) | `ggml-base-q5_1.bin` | 59707625 | `422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898` |
| `base.en` | `ggml-base.en-q5_1.bin` | 59721011 | `4baf70dd0d7c4247ba2b81fafd9c01005ac77c2f9ef064e00dcf195d0e2fdd2f` |
| `small` | `ggml-small-q5_1.bin` | 190085487 | `ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb` |
| `small.en` | `ggml-small.en-q5_1.bin` | 190098681 | `bfdff4894dcb76bbf647d56263ea2a96645423f1669176f4844a1bf8e478ad30` |

## Global Constraints

- MSRV stays 1.94.1. Every new dependency is at or below it: cpal 1.85, whisper-rs-sys 1.88, sha2 1.88; hound declares none. License `MIT OR Apache-2.0`. New crates inherit `[workspace.package]`. Dependency licenses: Apache-2.0 (cpal, hound), Unlicense (whisper-rs), and MIT (whisper.cpp/ggml, which we statically link). Add whisper.cpp's MIT notice to `NOTICE`.
- **No new `unsafe` in Glide code.** whisper-rs and cpal contain the FFI. The cpal callback is safe Rust that sends `Vec<f32>` over `std::sync::mpsc`.
- **Tests never open the real microphone, never load a real whisper model, never touch the network beyond wiremock on 127.0.0.1, and never run `#[ignore]` tests in automation.** Use `FakeAudioSource`, `MockTranscriber`, a committed tiny fixture WAV, and wiremock.
- **Model files are never bundled or auto-downloaded.**
  - Only `glide voice download-model <name>` downloads. It uses HTTPS only (redirects too), the pinned URL, streams into `<file>.part` while hashing, aborts once the expected size is exceeded, checks size and SHA-256, then renames atomically. On any failure it deletes the `.part` file.
  - Models live in `<data dir>/models/whisper/` (`~/.local/share/glide/models/whisper/` on Linux, through `config::dirs()`).
  - Only registry names can be loaded; there's no arbitrary model path. The file is re-verified before every load.
- **Offline guarantees (`--offline` or `preset = "offline"`):**
  - Provider must be `ollama`. Any other provider is an error, never silently rewritten.
  - Base URL scheme must be `http`/`https`. The host must be `localhost`, `127.0.0.0/8` or `[::1]`. Anything else is an error, including LAN IPs, `0.0.0.0` and `localhost.evil.com`. A URL with userinfo is parsed by `Url`, so `http://localhost@evil.com` resolves to host `evil.com` and is rejected.
  - The client uses no proxies, no redirects, and pins `localhost` → `127.0.0.1`.
  - `glide listen --offline` never downloads. A missing model gives the error "run `glide voice download-model base` while online".
  - All checks happen before any capture backend or portal dialog opens, and before the mic opens.
- **Transcript safety:**
  - Always shown. Run only on an explicit `y`/`yes`. The default and EOF both mean No.
  - An edited task is shown again and needs its own `y`.
  - Lines buffered before the prompt appeared are drained and ignored.
  - `glide listen` refuses to run without an interactive stdin.
  - There's no `--yes`.
  - The run goes through the unchanged agent path (same `Policy`, `TerminalConfirmer`, step limit, audit).
- Privacy:
  - The mic opens only after the user presses Enter, and stderr shows `● recording` while it's open.
  - Audio is held in memory only and dropped after transcription.
  - The audit log records only the confirmed transcript (`thought = "[voice] task: <text>"`).
- Recording bounds: `max_seconds` defaults to 30 and is clamped to 1..=300. Clips shorter than 0.3 s fail with "too short". The sample buffer is capped at max_seconds × native rate × channels.
- whisper.cpp's `GGML_NATIVE` defaults to ON (`-march=native`). CI and future release builds must set `GGML_NATIVE=OFF`, which whisper-rs-sys forwards from the environment, so binaries run on any x86-64 CPU. Local `cargo install` keeps native for speed.
- Dev machine note: this workstation currently has **neither `cmake` nor `libasound2-dev`**. Install them with `sudo apt install cmake libasound2-dev`; that's a user action, so ask. Otherwise rely on the CI `voice` job for `--features voice` builds. All non-feature tasks build locally without them. The whisper.cpp build adds roughly 300 MB to `target/`.

---

### Task 1: `glide-voice` core: audio, sources, recorder, transcript cleanup, review

**Files:**
- Create: `crates/glide-voice/Cargo.toml`, `src/lib.rs`, `src/audio.rs`, `src/source.rs`, `src/record.rs`, `src/transcribe.rs`, `src/review.rs`, `src/wav.rs`, `src/testkit.rs`, `src/error.rs`
- Create: `crates/glide-voice/examples/make_fixture.rs`, which writes `tests/fixtures/tone-48k-stereo.wav`: 0.3 s at 48 kHz, stereo, i16, with 0.15 s of 440 Hz tone at amplitude 0.3 followed by 0.15 s of silence (about 58 KB). Commit both the generator and the WAV.
- Create: `crates/glide-voice/tests/pipeline.rs`
- Modify: root `Cargo.toml`: add `glide-voice = { path = "crates/glide-voice", version = "0.1.0" }`, `hound = "3.5"`, `sha2 = "0.11"`, `cpal = "0.18"` and `whisper-rs = { version = "0.16", default-features = false }` to `[workspace.dependencies]`.

`Cargo.toml` (crate):
```toml
[features]
default = []
mic = ["dep:cpal"]
whisper = ["dep:whisper-rs"]
[dependencies]
glide-safety.workspace = true   # strip_invisible / sanitize
thiserror.workspace = true
hound.workspace = true
sha2.workspace = true
reqwest.workspace = true
tokio.workspace = true
cpal = { workspace = true, optional = true }
whisper-rs = { workspace = true, optional = true }
[dev-dependencies]
wiremock.workspace = true
```

**Interfaces:**
```rust
// error.rs
#[derive(Debug, thiserror::Error)]
pub enum VoiceError {
    #[error("no microphone found")] NoDevice,
    #[error("microphone error: {0}")] Device(String),
    #[error("no audio from the microphone (check permissions / mute)")] Stalled,
    #[error("recording too short")] TooShort,
    #[error("heard nothing")] Empty,
    #[error("unknown voice model {0:?} (try: tiny, base, small, tiny.en, base.en, small.en)")] UnknownModel(String),
    #[error("voice model {name} not installed: run `glide voice download-model {name}` while online")] ModelMissing { name: String },
    #[error("checksum mismatch for {0}")] Checksum(String),
    #[error("download failed: {0}")] Download(String),
    #[error("transcription failed: {0}")] Stt(String),
    #[error("wav: {0}")] Wav(String),
    #[error(transparent)] Io(#[from] std::io::Error),
}

// audio.rs
pub const WHISPER_RATE: u32 = 16_000;
#[derive(Debug, Clone, PartialEq)]
pub struct Audio { pub samples: Vec<f32>, pub sample_rate: u32 }   // mono
impl Audio { pub fn seconds(&self) -> f32; }
pub fn downmix(interleaved: &[f32], channels: u16) -> Vec<f32>;     // channel average
pub fn resample_to_16k(a: &Audio) -> Audio;                         // identity at 16k
pub fn rms(s: &[f32]) -> f32;
pub fn i16_to_f32(s: i16) -> f32; pub fn u16_to_f32(s: u16) -> f32;

// source.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format { pub sample_rate: u32, pub channels: u16 }
pub trait AudioSource {
    fn start(&mut self) -> Result<Format, VoiceError>;
    /// Interleaved f32 captured since the last call. `Ok(Some(empty))` = nothing yet
    /// (waited up to `timeout`); `Ok(None)` = source ended.
    fn read(&mut self, timeout: std::time::Duration) -> Result<Option<Vec<f32>>, VoiceError>;
    fn stop(&mut self);
}
pub struct FakeAudioSource { /* format, chunks: VecDeque<Vec<f32>>, then_silence: bool */ }
impl FakeAudioSource {
    pub fn new(format: Format, chunks: Vec<Vec<f32>>) -> Self;          // ends after chunks
    pub fn from_audio(a: &Audio, channels: u16, chunk_frames: usize) -> Self;
    pub fn stalled(format: Format) -> Self;                             // always Some(empty)
}

// record.rs
#[derive(Debug, Clone)]
pub struct RecordOptions {
    pub max_seconds: u32,          // clamp 1..=300
    pub auto_stop: bool,
    pub silence_ms: u32,           // default 1500
    pub threshold: f32,            // RMS, default 0.01 (~-40 dBFS)
    pub poll: std::time::Duration, // default 50 ms
    pub stall_reads: u32,          // default 100 (= 5 s at 50 ms)
    pub min_seconds: f32,          // default 0.3
}
impl Default for RecordOptions { .. }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason { User, Silence, MaxDuration, SourceEnded }
/// Records mono audio at the source's native rate. `stop()` is polled after every read.
/// Duration is counted from samples, never from the wall clock.
pub fn record(src: &mut dyn AudioSource, opts: &RecordOptions, stop: &mut dyn FnMut() -> bool)
    -> Result<(Audio, StopReason), VoiceError>;
```
VAD rule: split the mono audio into 30 ms frames. Speech starts after ≥ 3 consecutive frames with `rms ≥ threshold`. With `auto_stop`, stop once `silence_ms` of consecutive sub-threshold frames follow speech. Leading silence never stops a recording.
```rust
// transcribe.rs
#[derive(Debug, Clone, Default)]
pub struct TranscribeOptions { pub language: Option<String> /* None = auto */, pub threads: Option<u32> }
pub trait Transcriber {
    /// `audio` is 16 kHz mono f32.
    fn transcribe(&mut self, audio: &[f32], opts: &TranscribeOptions) -> Result<String, VoiceError>;
}
pub const MAX_TRANSCRIPT_CHARS: usize = 500;
/// Drops whisper non-speech tags ([BLANK_AUDIO], [Music], (silence), (wind blowing), *laughs*),
/// strips control/bidi/zero-width (glide_safety::strip_invisible), collapses whitespace,
/// trims, caps at 500 chars. None if nothing is left.
pub fn clean_transcript(raw: &str) -> Option<String>;
/// Full offline pipeline used by the CLI: resample → transcribe → clean.
pub fn transcribe_audio(t: &mut dyn Transcriber, a: &Audio, o: &TranscribeOptions) -> Result<String, VoiceError>;

// review.rs
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Review { Run { task: String, edited: bool }, Cancelled }
/// Shows `Heard: "<t>"` then `Run this task? [y]es / [e]dit / [N]o: `.
/// y/yes (any case) → Run; e/edit → "New task: " + line, cleaned with clean_transcript,
/// then shown again and asked again (at most 3 edits); anything else, empty, or None (EOF) → Cancelled.
pub fn review_transcript(transcript: &str, next_line: &mut dyn FnMut() -> Option<String>,
                         out: &mut dyn std::io::Write) -> Review;

// wav.rs
pub fn read_wav(path: &std::path::Path) -> Result<(Audio, u16 /*orig channels*/), VoiceError>; // downmixed; i16/i32/f32

// testkit.rs
pub struct MockTranscriber { pub reply: Result<String, String>, pub calls: Vec<usize> /* sample counts */ }
impl MockTranscriber { pub fn says(text: &str) -> Self; pub fn fails(msg: &str) -> Self; }
impl Transcriber for MockTranscriber { .. }   // records audio.len(); Err → VoiceError::Stt
```

- [ ] **Step 1: Failing tests.**

  Unit tests in each module:
  - `audio`:
    - `downmix_averages_channels`: `[1.0, 0.0, 0.5, 0.5]`, 2 channels → `[0.5, 0.5]`.
    - `resample_48k_to_16k_keeps_length_and_pitch`: 1 s of 1 kHz sine at 48 k → 16000 ± 1 samples. The zero-crossing count is 2000 ± 20.
    - `resample_44100_length`: 44100 → 16000 ± 1.
    - `resample_identity_at_16k`.
    - `int_conversion_bounds`: `i16::MIN` → -1.0, `i16::MAX` ≈ 1.0, `u16` midpoint ≈ 0.0.
  - `record`:
    - `stops_when_user_flag_set`: the flag returns true on the 3rd call → `StopReason::User`, with exactly 3 chunks of audio.
    - `stops_at_max_duration`: a fake gives 10 s at 16 k in 0.1 s chunks with `max_seconds = 2` → `MaxDuration`, `samples.len() == 32000`.
    - `auto_stop_after_speech_then_silence`: 0.5 s silence + 1 s tone + 3 s silence, `auto_stop`, `silence_ms = 1500` → `Silence`, duration ≈ 3.0 s (±0.1).
    - `leading_silence_does_not_auto_stop`: 2.5 s silence then the source ends → `SourceEnded`.
    - `stall_is_an_error`: `FakeAudioSource::stalled` with `stall_reads: 3` → `Err(Stalled)`.
    - `too_short_is_an_error`: a 0.1 s clip → `Err(TooShort)`.
    - `stereo_48k_is_downmixed`: the output `sample_rate` is 48000 and the length is half the interleaved length.
  - `transcribe`:
    - `clean_drops_nonspeech_tags`: `" [BLANK_AUDIO] "` → None; `"(music) open the calculator [Music]"` → `"open the calculator"`.
    - `clean_strips_escapes_and_bidi`: `"open\x1b[2J \u{202E}notepad\u{200B}"` → `"open notepad"`.
    - `clean_caps_length`: 2000 chars → ≤ 500.
    - `clean_empty_is_none`.
    - `transcribe_audio_resamples_to_16k`: MockTranscriber gets 16000 ± 1 samples for 1 s at 48 k. A Mock returning `"  hello   world "` → `"hello world"`. Mock `says("[BLANK_AUDIO]")` → `Err(Empty)`.
  - `review`:
    - `yes_runs`: `"y"` and `"YES"` → `Run{task, edited: false}`.
    - `default_is_no`: `""` → Cancelled.
    - `eof_is_no`: None → Cancelled.
    - `other_text_is_no`: `"sure"` → Cancelled.
    - `edit_then_confirm`: `["e", "open firefox", "y"]` → `Run{"open firefox", edited: true}`, and the output contains `Heard: "open firefox"` the second time.
    - `edit_then_decline`: `["e", "x", "n"]` → Cancelled.
    - `edit_limit`: 4× edit → Cancelled.
    - `edit_text_is_cleaned`: an edit containing `\x1b` doesn't reach the task.

  Integration test `tests/pipeline.rs`:
  - `fixture_wav_through_fake_mic_and_mock_stt`:
    1. `read_wav("tests/fixtures/tone-48k-stereo.wav")` → `(audio @48k, channels 2)`.
    2. `FakeAudioSource::from_audio(&audio, 2, 480)` → `record(.., max 5 s, stop = never)` → `SourceEnded`, about 0.3 s.
    3. `transcribe_audio(MockTranscriber::says(" Open the calculator. "))` → `"Open the calculator."`. The mock saw 4800 ± 2 samples.
    4. `review_transcript(.., ["y"])` → `Run`.
- [ ] **Step 2:** Run `cargo test -p glide-voice` and confirm everything fails (it won't compile).
- [ ] **Step 3:** Implement.
  - Resampler: when `rate > 16k`, apply a moving-average low-pass with window `round(rate/16000)`, then linear interpolation at step `rate/16000`, output length `floor(len * 16000 / rate)`.
  - `record` loop:
    1. `start()`.
    2. Loop: `read(poll)`. On `Some(chunk)`, append to a bounded buffer and run the VAD on newly completed frames. Count consecutive empty reads against `stall_reads`.
    3. Check `stop()`. Check the duration as samples / (rate × channels).
    4. Always call `src.stop()` on exit, including error paths (use a guard struct or explicit calls).
- [ ] **Step 4:** `cargo run -p glide-voice --example make_fixture`, then `cargo test --workspace`, `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo +1.94.1 check --workspace --locked`. Commit `feat(voice): glide-voice core: audio pipeline, fake source, push-to-talk recorder, transcript review`.

---

### Task 2: Pinned model registry and verified downloader

**Files:**
- Create: `crates/glide-voice/src/models.rs`
- Modify: `crates/glide-voice/src/lib.rs` (export)

**Interfaces:**
```rust
pub const HF_REVISION: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelSpec { pub name: &'static str, pub file: &'static str, pub size: u64,
                       pub sha256: &'static str, pub english_only: bool }
pub const MODELS: &[ModelSpec] = &[ /* the 6 rows from the table above */ ];
pub const DEFAULT_MODEL: &str = "base";
impl ModelSpec {
    pub fn by_name(name: &str) -> Result<&'static ModelSpec, VoiceError>;
    pub fn url(&self) -> String;   // https://huggingface.co/ggerganov/whisper.cpp/resolve/{HF_REVISION}/{file}
    pub fn path_in(&self, dir: &Path) -> PathBuf;   // dir.join(file)
}
/// Streaming SHA-256 + size check. Ok(false) on mismatch, Err only for I/O.
pub fn verify_file(path: &Path, spec: &ModelSpec) -> Result<bool, VoiceError>;
/// Returns the installed, verified model path or ModelMissing / Checksum (corrupt file: tell user to re-download with --force).
pub fn installed_model(dir: &Path, spec: &ModelSpec) -> Result<PathBuf, VoiceError>;
pub enum DownloadOutcome { AlreadyInstalled(PathBuf), Downloaded(PathBuf) }
/// Production entry: https-only client (https_only(true), connect_timeout 30 s, read_timeout 60 s,
/// redirect policy: follow ≤ 10 and only https). Skips if a verified file exists and !force.
pub async fn download_model(spec: &ModelSpec, dir: &Path, force: bool,
                            progress: &mut dyn FnMut(u64, u64)) -> Result<DownloadOutcome, VoiceError>;
/// Testable core: fetch `url` with `client` into `dest` (via `dest.part`), hashing while streaming;
/// abort when bytes exceed spec.size; on any failure remove `.part`; rename only after size+hash match.
pub async fn fetch_verified(client: &reqwest::Client, url: &str, spec: &ModelSpec, dest: &Path,
                            progress: &mut dyn FnMut(u64, u64)) -> Result<(), VoiceError>;
pub fn language_ok(spec: &ModelSpec, language: Option<&str>) -> Result<(), String>; // .en models need None or "en"
```

- [ ] **Step 1: Failing tests:**
  - `registry_is_pinned_and_well_formed`: every URL starts with `https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c…/`. Every `sha256` is 64 lowercase hex chars. Names are unique. Every `.en` name has `english_only`. `by_name("huge")` → `UnknownModel`.
  - `verify_file_checks_size_and_hash`: write `b"hello"` to a temp file and use a test `ModelSpec` (leaked or `const`) with size 5 and sha `2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824` → true. One flipped byte → false. A different size → false.
  - `installed_model_missing_and_corrupt`: no file → `ModelMissing`. Wrong content → `Checksum`.
  - `#[tokio::test] fetch_verified_happy_path`: wiremock serves `b"hello"` at `/m.bin` → the file exists with the content, and `.part` is gone.
  - `fetch_verified_bad_hash_leaves_nothing`: served `b"hellO"` → `Err(Checksum)`; neither `dest` nor `.part` exists.
  - `fetch_verified_oversize_aborts`: serves 6 bytes when 5 are expected → `Err(Download)`, no files.
  - `fetch_verified_http_error`: 404 → `Err(Download)` naming the status.
  - `download_skips_verified_existing`: pre-place a valid file under the real spec name? There's no test spec for that. Instead, test the skip logic through a pure helper `fn needs_download(dir, spec, force) -> Result<bool>` with the `hello` spec.
  - `language_rules`: `base.en` + `Some("de")` → Err. `base.en` + None → Ok. `base` + `Some("de")` → Ok.
- [ ] **Step 2:** Run the tests and verify they fail.
- [ ] **Step 3:** Implement:
  - `fetch_verified` uses `resp.chunk().await` in a loop with `sha2::Sha256::update` and `std::fs::File` writes.
  - `create_dir_all(dir)` runs first.
  - `download_model`'s redirect policy is `reqwest::redirect::Policy::custom(|a| if a.url().scheme() != "https" { a.error("non-https redirect") } else if a.previous().len() >= 10 { a.stop() } else { a.follow() })`.
  - Progress callback is `(done, total)`. The CLI prints at 5 % steps to stderr.
- [ ] **Step 4:** Tests, fmt, clippy, MSRV check. Commit `feat(voice): pinned whisper model registry with SHA-256 verified download`.

---

### Task 3: Offline preset (config, loopback enforcement, local-only HTTP client)

**Files:**
- Modify: `crates/glide-models/src/lib.rs`: add `pub fn is_loopback_url(url: &str) -> bool` and `pub(crate) fn local_http_client(base_url: &str) -> Result<reqwest::Client, ModelError>`.
- Modify: `crates/glide-models/src/openai.rs`: add `OpenAiCompat::local(..)`.
- Create: `crates/glide-models/tests/offline_proxy.rs`. It must be the only test in its binary, because it sets env vars.
- Modify: `crates/glide/src/config.rs`, `crates/glide/src/cli.rs`, `crates/glide/src/main.rs`.

**Interfaces:**
```rust
// glide-models
/// http/https URL whose host is `localhost`, an IPv4 in 127.0.0.0/8, or IPv6 ::1 (parsed with reqwest::Url).
pub fn is_loopback_url(url: &str) -> bool;
impl OpenAiCompat {
    /// Offline-safe client: rejects non-loopback `base_url` (ModelError::Config), ignores
    /// HTTP(S)_PROXY/ALL_PROXY (`.no_proxy()`), never follows redirects (`Policy::none()`),
    /// resolves "localhost" to 127.0.0.1 without DNS (`.resolve("localhost", 127.0.0.1:0)`), 300 s timeout.
    pub fn local(base_url: impl Into<String>, api_key: Option<String>, model: impl Into<String>)
        -> Result<OpenAiCompat, ModelError>;
}

// glide config.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Preset { Offline }
// ModelConfig gains: pub preset: Option<Preset>   (Debug impl updated)
#[derive(Debug, Clone, Deserialize)] #[serde(default)]
pub struct VoiceConfig { pub model: String /* "base" */, pub language: String /* "auto" */,
                         pub max_seconds: u32 /* 30 */, pub auto_stop: bool /* false */,
                         pub device: Option<String> }
// Config gains: pub voice: VoiceConfig
/// Error (never rewrite) unless provider == Ollama and is_loopback_url(base_url).
pub fn enforce_offline(r: &Resolved) -> Result<()>;
pub struct PreparedModel { pub resolved: Resolved, pub provider: Box<dyn ModelProvider>, pub offline: bool }
/// The only way to build a provider for a run: resolve → (offline? enforce + OpenAiCompat::local : build_provider).
pub fn prepare_model(cfg: &ModelConfig, offline_flag: bool) -> Result<PreparedModel>;
// key_safe_for_ollama: keep semantics (https → true; http → is_loopback_url) but delegate to glide_models::is_loopback_url.
```

Error texts (pinned by tests):
- `offline mode needs provider = "ollama" (got openai); pass --provider ollama or remove --offline / preset`
- `offline mode only allows a local Ollama (localhost, 127.0.0.1, ::1); base_url http://192.168.1.5:11434/v1 is not local`

CLI refactor: move the `Do` flags into a shared struct so `listen` reuses them.
```rust
#[derive(Debug, clap::Args, Clone, Default)]
pub struct RunOpts {
    #[arg(long, value_enum)] pub provider: Option<Provider>,
    #[arg(long)] pub model: Option<String>,
    #[arg(long)] pub base_url: Option<String>,
    #[arg(long)] pub max_steps: Option<u32>,
    #[arg(long)] pub config: Option<PathBuf>,
    /// Guarantee nothing leaves this machine: local Ollama only, no proxies, no redirects.
    #[arg(long)] pub offline: bool,
}
// Command::Do { task: String, #[command(flatten)] opts: RunOpts }
```

In `main.rs`, split `run_do` into two functions:
- `prepare_run(opts) -> (Config, PreparedModel)`: load the config, apply the CLI overrides, call `prepare_model(&cfg.model, opts.offline)`, and print the key-withheld note.
- `execute_task(dry_run, task, &cfg, prepared, opts.max_steps, pre_audit: Option<AuditEntry>) -> Result<i32>`: the rest of today's `run_do`. The backend still opens only after model preparation.

Offline mode prints `glide: offline mode: Ollama at <url> (no proxies, no redirects; nothing leaves this machine)`.

- [ ] **Step 1: Failing tests:**
  - glide-models:
    - `loopback_detection`: true for `http://localhost:11434/v1`, `http://LOCALHOST:1/`, `http://127.0.0.1/`, `http://127.8.9.10:5/`, `http://[::1]:11434/v1`, `https://localhost/`. False for `http://localhost.evil.com/`, `http://localhost@evil.com/`, `http://evil.com/?localhost`, `http://0.0.0.0:11434/`, `http://192.168.1.5:11434/`, `http://[::ffff:8.8.8.8]/`, `ftp://localhost/`, `file:///x` and `""`.
    - `local_rejects_remote_base_url` → `ModelError::Config`.
    - `#[tokio::test] local_does_not_follow_redirects`: wiremock A returns 302 → wiremock B. The local client gets an error or non-success result and B received 0 requests. Sanity check: `OpenAiCompat::new` against the same A reaches B.
  - `tests/offline_proxy.rs`: one `#[tokio::test]`:
    1. Start a target wiremock that returns a valid chat completion, and a "proxy" wiremock that returns 200 for anything.
    2. Call `std::env::set_var("HTTP_PROXY", proxy_uri)` and `set_var("http_proxy", ..)`. This is safe in edition 2021, and it's the only test in this binary.
    3. `OpenAiCompat::local(target)` completes, and the proxy received 0 requests.
    4. Then `OpenAiCompat::new(target)` sends a request, and the proxy received ≥ 1. This documents the threat the local client closes.
  - glide config:
    - `parses_offline_preset_and_voice_section`: `[model] preset = "offline"`, plus a `[voice]` section with `model = "small.en"`, `max_seconds = 10`.
    - `voice_defaults`: base / auto / 30 / false.
    - `offline_accepts_default_ollama`: `prepare_model(&mc(Ollama), true)` is Ok and `offline == true`.
    - `offline_rejects_cloud_providers`: Openai/Anthropic/Gemini with a model set → the error contains `provider = "ollama"`.
    - `offline_rejects_remote_ollama`: the base URL `http://192.168.1.5:11434/v1` → the error contains "not local".
    - `preset_in_config_is_offline_without_flag`: `preset: Some(Offline)` with flag false still enforces.
    - `key_safe_for_ollama` tests still pass unchanged.
  - CLI (`crates/glide/tests/cli.rs`, assert_cmd):
    - `do_offline_rejects_openai`: `glide do --offline --provider openai --model x "t"` exits 1 and stderr contains "offline mode".
    - `do_offline_rejects_remote_base_url`: `--provider ollama --base-url http://example.com:11434/v1` exits 1 with "not local".
    - `do_help_lists_offline`.

    Both rejections happen before any backend opens, so these are safe in CI. Pass `XDG_CONFIG_HOME=<tempdir>` so the developer's real config can't interfere.
- [ ] **Step 2:** Run the tests and verify they fail.
- [ ] **Step 3:** Implement.
  - `is_loopback_url`: `Url::parse`, scheme check, then `match url.host() { Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"), Some(Host::Ipv4(ip)) => ip.is_loopback(), Some(Host::Ipv6(ip)) => ip.is_loopback(), _ => false }`. Note that `Url` normalizes the host to lowercase.
  - `local_http_client` is `Client::builder().no_proxy().redirect(Policy::none()).resolve("localhost", SocketAddr::from(([127,0,0,1], 0))).timeout(300 s).build()`.
  - Keep `Command::to_action` matching on the new `Do { .. }` shape.
- [ ] **Step 4:** Tests, fmt, clippy, MSRV check. Commit `feat(offline): offline preset: local-only Ollama, no proxies/redirects, fail-closed config checks`.

---

### Task 4: Real backends behind features: cpal mic and whisper.cpp; CI voice job

**Files:**
- Create: `crates/glide-voice/src/mic.rs` (`#[cfg(feature = "mic")]`) and `crates/glide-voice/src/whisper.rs` (`#[cfg(feature = "whisper")]`)
- Create: `crates/glide-voice/tests/real_whisper.rs`, every test `#[ignore]` and `#![cfg(feature = "whisper")]`
- Modify: `crates/glide/Cargo.toml` (`glide-voice.workspace = true`; `[features] voice = ["glide-voice/mic", "glide-voice/whisper"]`), `.github/workflows/ci.yml`, `NOTICE`

**Interfaces:**
```rust
// mic.rs
pub struct InputDevice { pub name: String, pub is_default: bool }
pub fn list_input_devices() -> Result<Vec<InputDevice>, VoiceError>;
pub struct CpalSource { /* device_hint: Option<String>, stream: Option<cpal::Stream>, rx: Option<mpsc::Receiver<Vec<f32>>>, max_samples */ }
impl CpalSource { pub fn new(device_hint: Option<String>, max_seconds: u32) -> Self; }
impl AudioSource for CpalSource { .. }
```
- `start` steps:
  1. Pick a device: the hint is a case-insensitive substring of `device.description()` (cpal 0.18 replaced `name()`); otherwise use `default_host().default_input_device()`. If none → `NoDevice`.
  2. Get `default_input_config()` and build a stream with `build_input_stream::<f32|i16|u16>(cfg.config(), cb, err_cb, None)`, chosen by `sample_format()`. Any other format → `Device("unsupported sample format")`.
  3. The callback converts the samples to f32 and calls `tx.send(vec)`. Send errors are ignored, because the receiver is dropped after stop. The error callback sends nothing; it sets an `Arc<AtomicBool>` that `read` reports as `Device(..)`.
  4. Call `play()` and return the `Format`.
- `read` is `rx.recv_timeout(timeout)`: a chunk → `Some(chunk)`, `Timeout` → `Some(vec![])`, `Disconnected` → `None`.
- `stop` drops the stream, which closes the mic.
- cpal's `Stream` may be `!Send` on some platforms, so use `CpalSource` only on the thread that created it. The CLI records on the main thread.
```rust
// whisper.rs
pub struct WhisperTranscriber { ctx: whisper_rs::WhisperContext }
impl WhisperTranscriber {
    /// Calls `installed_model` (verifies SHA-256) first, then loads; silences whisper.cpp logging via
    /// `whisper_rs::install_logging_hooks()` (no log backend = discarded).
    pub fn load(models_dir: &Path, spec: &ModelSpec) -> Result<Self, VoiceError>;
}
impl Transcriber for WhisperTranscriber { .. }
```
- `transcribe` steps:
  1. `ctx.create_state()`.
  2. `FullParams::new(SamplingStrategy::Greedy { best_of: 1 })`.
  3. Set the options: language `opts.language` (None → `"auto"`), `set_translate(false)`, `set_no_context(true)`, `set_suppress_blank(true)`, all `set_print_*` false, `set_n_threads(opts.threads.unwrap_or(min(available_parallelism, 8)))`.
  4. `state.full(params, audio)`, then join `get_segment(i).to_str_lossy()` over `0..full_n_segments()`.
  5. Map errors to `Stt`. Glide code contains no `unsafe`.

CI (`.github/workflows/ci.yml`):
- The existing matrix is unchanged. It builds and tests `glide-voice` without features on all three OSes.
- Add a job:
```yaml
  voice:
    runs-on: ubuntu-24.04
    env: { GGML_NATIVE: "OFF" }
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with: { components: "clippy" }
      - uses: Swatinem/rust-cache@v2
      - name: Linux deps
        run: |
          sudo apt-get update
          sudo apt-get install -y pkg-config libxcb1-dev libxrandr-dev libdbus-1-dev \
            libpipewire-0.3-dev libwayland-dev libegl-dev libgbm-dev libxdo-dev clang \
            cmake libasound2-dev
      - run: cargo clippy -p glide-voice -p glide-agent --all-targets --features glide-agent/voice -- -D warnings
      - run: cargo test -p glide-voice --all-features
      - run: cargo test -p glide-agent --features voice
```
- In the `msrv` job, add `cmake libasound2-dev` to the apt line, set `env: GGML_NATIVE: "OFF"`, and add a step `cargo +1.94.1 check --workspace --locked --features glide-agent/voice`.
- macOS and Windows `voice` builds are not in CI this phase; they're covered when Phase 6 adds cargo-dist. Document this in the README.

`NOTICE`: add "whisper.cpp and ggml (https://github.com/ggml-org/whisper.cpp), MIT License, Copyright (c) 2023-2024 The ggml authors, statically linked when built with the `voice` feature." Also add a pointer to cpal and hound (Apache-2.0).

- [ ] **Step 1: Failing tests:**
  - `whisper.rs`, under the feature, without a model: `load_refuses_missing_model`: an empty temp dir → `ModelMissing`. `load_refuses_corrupt_model`: write 10 bytes under `base`'s file name → `Checksum`. **Nothing is ever passed to whisper.cpp unverified.**
  - `mic.rs`: there's no mic test. A pure test, `pick_device_by_hint`, covers a helper `fn choose(names: &[String], default: Option<usize>, hint: Option<&str>) -> Option<usize>` (substring match is case-insensitive; otherwise the default).
  - `tests/real_whisper.rs` (`#[ignore]`, never in automation): `transcribes_real_speech` reads env `GLIDE_SPEECH_WAV` and the installed `base` model, and asserts the result is non-empty. It's for the manual smoke test only.
  - glide-agent with `--features voice`: `cargo test -p glide-agent --features voice` compiles. Task 5 adds the CLI tests.
- [ ] **Step 2:** Verify they fail. This needs `cmake` and `libasound2-dev` locally. If they aren't installed, push the branch and use the CI `voice` job.
- [ ] **Step 3:** Implement. Check the exact cpal 0.18.2 and whisper-rs 0.16.0 signatures against `~/.cargo/registry/src/*/cpal-0.18.2/src/traits.rs` (`build_input_stream(config: StreamConfig, data_cb, err_cb, timeout: Option<Duration>)`, `Device::description()`) and `whisper-rs-0.16.0/src/{whisper_ctx_wrapper.rs,whisper_params.rs,whisper_state/mod.rs}`, and adapt.
- [ ] **Step 4:** Run `cargo test --workspace`, the feature-on clippy and tests, and the MSRV check both with and without `--features glide-agent/voice`. Record the release binary size with and without `voice` (`cargo build --release -p glide-agent [--features voice]`, `ls -l target/release/glide`) in the commit body. The expected delta is a few MB. Commit `feat(voice): cpal microphone and whisper.cpp transcriber behind the voice feature; CI voice job`.

---

### Task 5: `glide listen` and `glide voice` commands

**Files:**
- Modify: `crates/glide/src/cli.rs`, `crates/glide/src/main.rs`
- Create: `crates/glide/src/voice_cmd.rs`. Everything that touches the real mic or whisper is `#[cfg(feature = "voice")]`.
- Modify: `crates/glide/tests/cli.rs`

**Interfaces:**
```rust
// cli.rs
/// Speak a task: press Enter, talk, press Enter. Transcribed locally, shown, and run only if you confirm.
Listen {
    #[command(flatten)] opts: RunOpts,
    /// Whisper model (tiny, base, small, tiny.en, base.en, small.en). Default: [voice] model or base.
    #[arg(long)] voice_model: Option<String>,
    /// Spoken language code (e.g. en, de) or auto.
    #[arg(long)] language: Option<String>,
    /// Stop recording after N seconds (1-300).
    #[arg(long)] max_seconds: Option<u32>,
    /// Also stop after 1.5 s of silence.
    #[arg(long)] auto_stop: bool,
    /// Microphone: part of the device name (see `glide voice devices`).
    #[arg(long)] device: Option<String>,
},
/// Manage local speech-to-text.
Voice { #[command(subcommand)] cmd: VoiceCmd },

#[derive(Debug, Subcommand)]
pub enum VoiceCmd {
    /// List voice models and whether they are installed.
    List,
    /// Download a voice model (verified by SHA-256). The only Glide command that downloads.
    DownloadModel { name: String, #[arg(long)] force: bool },
    /// Transcribe a WAV file locally (needs the voice feature).
    Transcribe { wav: PathBuf, #[arg(long)] voice_model: Option<String>, #[arg(long)] language: Option<String> },
    /// List microphones (needs the voice feature).
    Devices,
}
```
`voice_cmd.rs`:
- `pub fn models_dir() -> Result<PathBuf>` = `config::dirs()…data_dir().join("models/whisper")`.
- `list` prints each name, its size in MB, `installed` / `not installed` / `corrupt`, and the path.
- `download_model` calls `glide_voice::download_model` with stderr progress.
- Without the feature, `listen`, `transcribe` and `devices` call `bail!(NO_VOICE)`, where `NO_VOICE = "this glide was built without voice support; reinstall with: cargo install glide-agent --features voice (needs cmake and a C++ compiler; libasound2-dev on Linux)"`.

`run_listen` (feature `voice`), in this order:
1. stdin and stderr must be terminals; otherwise error "glide listen needs an interactive terminal".
2. `prepare_run(&opts)`: config, offline enforcement, provider. The model fails fast here, before the mic.
3. Resolve the voice settings: CLI over `[voice]`. Check `ModelSpec::by_name` and `language_ok`. Language `"auto"` → None.
4. `WhisperTranscriber::load(models_dir, spec)` verifies and loads. A missing model gives the `ModelMissing` hint, which already says "while online".
5. Spawn **one** stdin line-reader thread → `mpsc::Receiver<String>`. It's used for both push-to-talk and review, so no second reader can steal the confirmation.
6. Print `Press Enter to start talking (Ctrl+C to quit).` and wait for a line.
7. Print `● recording… press Enter to stop (max N s)`. Run `glide_voice::record(&mut CpalSource::new(device, max), &opts, &mut || rx.try_recv().is_ok())` on the main thread. Then print `■ stopped (<reason>, X.X s)`.
8. `transcribe_audio`, then drop the audio. `Empty` → "heard nothing", exit 1.
9. **Drain** `rx` (`while rx.try_recv().is_ok() {}`), so type-ahead can't confirm.
10. `review_transcript(&t, &mut || rx.recv().ok(), &mut stderr)`. `Cancelled` → `glide: cancelled`, exit 130 (the same code as a Ctrl+C cancel).
11. `Run{task, edited}` → `execute_task(cli.dry_run, &task, &cfg, prepared, opts.max_steps, Some(AuditEntry { step: 0, thought: format!("[voice] task{}: {}", if edited {" (edited)"} else {""}, task), action: None, risk: "n/a".into(), decision: "confirmed".into(), result: String::new() }))`. `execute_task` writes `pre_audit` to the audit log before the agent starts.

The Ctrl+C handler is installed inside `execute_task`, as today. During recording, default SIGINT kills the process, which closes the mic. That's acceptable.

- [ ] **Step 1: Failing tests:**
  - Unit tests in `voice_cmd.rs`:
    - `voice_settings_precedence`: the CLI `voice_model` beats config, and config beats the default `base`. `language "auto"` → None. `max_seconds` is clamped to 1..=300.
    - `bad_voice_settings_rejected`: `base.en` + `de` → error.

    Put these in a pure `fn voice_settings(cli…, &VoiceConfig) -> Result<VoiceSettings>`.
  - `main.rs`: `pre_audit_entry_text`: the edited and unedited wording, with the task sanitized through `strip_invisible`.
  - CLI (assert_cmd; never opens the mic):
    - `listen_help_lists_flags`: `--offline`, `--voice-model`, `--max-seconds`, `--auto-stop`.
    - `voice_list_shows_models`: with `XDG_DATA_HOME=<temp>` and `HOME=<temp>`, stdout contains `base` and `not installed`. Exit 0.
    - `download_unknown_model_fails`: `glide voice download-model huge` exits 1, and stderr names the valid choices. This is checked before any network access.
    - `#[cfg(not(feature = "voice"))] listen_without_feature_explains`: exits 1, and stderr contains `--features voice`.
    - `#[cfg(feature = "voice")] listen_requires_tty`: stdin piped from `/dev/null` → exits 1 with "interactive terminal". The TTY check runs first, so the mic is never opened.
    - `#[cfg(feature = "voice")] listen_offline_missing_model_fails_before_mic`: this test only makes sense once the TTY check passes, so don't write it as a CLI test. Instead, unit-test the ordering with a `ListenDeps` seam? **Decision: skip it.** Steps 2–4 are plain function calls, already covered by the `prepare_model` tests (Task 3) and the `installed_model` tests (Task 2). Assert the call order in code review.
- [ ] **Step 2:** Run the tests and verify they fail.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test --workspace`, `cargo test -p glide-agent --features voice` (local if cmake is present, otherwise CI), fmt, clippy (with and without the feature) and the MSRV check. Commit `feat(cli): glide listen (local push-to-talk, confirm transcript) and glide voice list/download-model/transcribe/devices`.

**Manual smoke test** (controller, real hardware, never in CI):
1. `cargo build --release -p glide-agent --features voice`.
2. `glide voice download-model base`: about 60 MB, verified.
3. `glide voice transcribe some.wav`.
4. `glide voice devices`.
5. `glide --dry-run listen --offline` with Ollama running: speak "open the calculator", check the transcript, test the `e` edit path, then `y` → one dry-run step.
6. Repeat with `HTTP_PROXY=http://127.0.0.1:9` exported, and check that the run still works (the proxy is ignored).
7. Note the transcription time for a 5 s clip on this CPU for the README.

---

### Task 6: Docs, threat model, recommended local vision models, release notes

**Files:**
- Modify: `README.md`, `CHANGELOG.md`, `docs/superpowers/specs/2026-12-18-glide-design.md` (threat model, config, roadmap row), `CONTRIBUTING.md` (voice build deps)

**Content:**
- README `## Voice (local speech-to-text)`:
  - Install with `cargo install glide-agent --features voice`. Build deps: cmake, a C++ compiler, libclang; on Linux also `libasound2-dev`. CI tests Linux; macOS and Windows build but are untested in CI until v1.0.
  - `glide voice download-model base` (table: tiny 32 MB / base 60 MB / small 190 MB; `.en` variants are English-only and slightly more accurate).
  - Usage: `glide listen`. Press Enter, speak, press Enter, review, `y`.
  - Microphone permissions: macOS asks on first use (for your terminal app). Windows: Settings → Privacy → Microphone → "Let desktop apps access your microphone". Linux: PipeWire/Pulse through ALSA.
  - Privacy: audio never leaves memory and is never saved. Only the confirmed task text is audited.
- README `## Offline mode`:
  - `glide do --offline "..."` / `[model] preset = "offline"`.
  - What it guarantees (the list from Global Constraints), and what it doesn't cover: other software on your machine; the one-time `download-model` command, which is explicitly online; a local Ollama you've configured to proxy to the cloud.
  - Ollama on another LAN machine isn't "offline". Use an SSH tunnel to localhost.
  - Setup: `ollama pull qwen2.5vl:7b`.
- README `### Recommended local vision models (Ollama)`. Give the table with a caveat: grounding quality varies, so try a dry run first. All of these go through the OpenAI-compatible endpoint `http://localhost:11434/v1`.

  | Model | Size (q4) | RAM/VRAM guide | Notes |
  |---|---|---|---|
  | `qwen2.5vl:7b` (default) | ~6 GB | 8 GB+ GPU or 16 GB RAM | Trained for absolute pixel grounding; best default |
  | `qwen2.5vl:3b` | ~3 GB | 8 GB RAM | Low-end machines; weaker on dense UIs |
  | `qwen3-vl:8b` (if in your Ollama version) | ~6 GB | as 7b | Newer Qwen VL; verify grounding with `--dry-run` |
  | `gemma3:12b` / `gemma3:4b` | ~8 / ~3 GB | 16 / 8 GB | Good reading of screen text, looser click coordinates |
  | `llama3.2-vision:11b` | ~8 GB | 16 GB | Works; coordinate accuracy lower than Qwen-VL |

  Tip: CPU-only inference of 7B vision models can take 30–120 s per step. The 300 s HTTP timeout already allows for this.
- Spec updates:
  - §4 threat model gets two bullets:
    - **Voice transcripts:** speech can be misheard, or injected by audio playing nearby. Mitigations: the transcript is cleaned, always shown and explicitly confirmed (edit-and-reconfirm); type-ahead is drained; it then gets the same agent safety path. Known gap: the user may confirm without reading.
    - **Offline mode:** the guarantees and their limits, as above, plus the proxy/redirect/DNS hardening.
  - §6 config gets `preset` and `[voice]`.
  - §8 marks the Phase 5 row as done when it merges.
- CHANGELOG Unreleased (v0.6): `glide listen`, `glide voice …`, `--offline` / `preset = "offline"`, and the offline hardening of the Ollama client.
- README roadmap: v0.6 Voice + Offline → ✅ (main branch). Comparison table "Offline" row → ✅, with whisper.cpp named.
- Tests: none new (docs only). Run `cargo test --workspace` to be sure nothing moved.
- [ ] Steps: write the docs, run the full verification (fmt, clippy with and without voice, tests, MSRV both ways). Commit `docs: voice, offline mode, local vision models, threat model for Phase 5`.

---

### Notes on the research behind this plan

- **Proxy leak:** reqwest 0.13's system proxy support has no automatic localhost bypass (checked in `reqwest-0.13.5/src/proxy.rs`). With `HTTP_PROXY` or `ALL_PROXY` set, today's `OpenAiCompat::new` would send localhost Ollama traffic, including screenshots, through the proxy. reqwest also follows up to 10 redirects by default. Both are closed only for offline runs. Consider making `.no_proxy()` the default for loopback URLs in general as a follow-up.
- **`GGML_NATIVE`:** whisper-rs-sys builds whisper.cpp through cmake with `BUILD_SHARED_LIBS=OFF` and forwards `GGML_*`, `WHISPER_*` and `CMAKE_*` env vars. Its bindgen step falls back to bundled bindings when libclang is missing.
- **Local toolchain:** this workstation has clang 18 and libclang, but no cmake and no ALSA dev headers. Disk is 15 GB free. The candle route (≈180 crates) was rejected partly on build and disk cost.

### Critical Files for Implementation
- /home/bs01107/Desktop/Personal/skydrive/crates/glide/src/main.rs
- /home/bs01107/Desktop/Personal/skydrive/crates/glide/src/config.rs
- /home/bs01107/Desktop/Personal/skydrive/crates/glide/src/cli.rs
- /home/bs01107/Desktop/Personal/skydrive/crates/glide-models/src/openai.rs (plus `crates/glide-models/src/lib.rs`)
- /home/bs01107/Desktop/Personal/skydrive/.github/workflows/ci.yml (plus `Cargo.toml` and the new `crates/glide-voice/`)
