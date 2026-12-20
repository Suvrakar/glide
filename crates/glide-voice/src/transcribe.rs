//! Speech-to-text trait and transcript cleanup.
use crate::audio::resample_to_16k;
use crate::{Audio, VoiceError};

#[derive(Debug, Clone, Default)]
pub struct TranscribeOptions {
    /// Spoken language code; None = auto-detect.
    pub language: Option<String>,
    pub threads: Option<u32>,
}

pub trait Transcriber {
    /// `audio` is 16 kHz mono f32.
    fn transcribe(&mut self, audio: &[f32], opts: &TranscribeOptions)
        -> Result<String, VoiceError>;
}

pub const MAX_TRANSCRIPT_CHARS: usize = 500;

/// Drops whisper non-speech tags ([BLANK_AUDIO], [Music], (silence), (wind blowing), *laughs*),
/// strips control/bidi/zero-width (glide_safety::strip_invisible), collapses whitespace,
/// trims, caps at 500 chars. None if nothing is left.
pub fn clean_transcript(raw: &str) -> Option<String> {
    clean(raw, true)
}

fn clean(raw: &str, tags: bool) -> Option<String> {
    let no_escapes = strip_escape_sequences(raw);
    // Whitespace controls become spaces so words do not run together.
    let spaced: String = no_escapes
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    let visible = glide_safety::strip_invisible(&spaced);
    let text = if tags { drop_tags(&visible) } else { visible };
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let capped: String = collapsed.chars().take(MAX_TRANSCRIPT_CHARS).collect();
    let capped = capped.trim().to_string();
    if capped.chars().any(char::is_alphanumeric) {
        Some(capped)
    } else {
        None
    }
}

/// Cleans text the user typed (an edited task): like [`clean_transcript`]
/// (escapes, control/bidi/zero-width characters, whitespace, 500-char cap)
/// but keeps `[…]`, `(…)` and `*…*`, which are the user's own words.
pub fn clean_typed(raw: &str) -> Option<String> {
    clean(raw, false)
}

/// Full offline pipeline used by the CLI: resample → transcribe → clean.
pub fn transcribe_audio(
    t: &mut dyn Transcriber,
    a: &Audio,
    o: &TranscribeOptions,
) -> Result<String, VoiceError> {
    let pcm = resample_to_16k(a);
    if pcm.samples.is_empty() {
        return Err(VoiceError::Empty);
    }
    let raw = t.transcribe(&pcm.samples, o)?;
    clean_transcript(&raw).ok_or(VoiceError::Empty)
}

/// Removes terminal escape sequences: CSI (`ESC [ … final`), OSC
/// (`ESC ] … BEL` or `ESC \`) and two-character escapes.
fn strip_escape_sequences(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('[') => {
                for n in it.by_ref() {
                    if ('@'..='~').contains(&n) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(n) = it.next() {
                    if n == '\x07' {
                        break;
                    }
                    if n == '\x1b' && it.peek() == Some(&'\\') {
                        it.next();
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Drops `[…]`, `(…)` and `*…*` groups: whisper's non-speech annotations.
/// An unmatched opener is kept as text.
fn drop_tags(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let close = match chars[i] {
            '[' => Some(']'),
            '(' => Some(')'),
            '*' => Some('*'),
            _ => None,
        };
        if let Some(close) = close {
            if let Some(len) = chars[i + 1..].iter().position(|&c| c == close) {
                i += len + 2;
                out.push(' ');
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::sine;
    use crate::testkit::MockTranscriber;

    #[test]
    fn clean_drops_nonspeech_tags() {
        assert_eq!(clean_transcript(" [BLANK_AUDIO] "), None);
        assert_eq!(
            clean_transcript("(music) open the calculator [Music]").as_deref(),
            Some("open the calculator")
        );
        assert_eq!(
            clean_transcript("*laughs* (wind blowing) hi").as_deref(),
            Some("hi")
        );
    }

    #[test]
    fn clean_strips_escapes_and_bidi() {
        assert_eq!(
            clean_transcript("open\x1b[2J \u{202E}notepad\u{200B}").as_deref(),
            Some("open notepad")
        );
        assert_eq!(
            clean_transcript("open\nthe\tfile").as_deref(),
            Some("open the file")
        );
    }

    #[test]
    fn clean_typed_keeps_tags_but_strips_escapes() {
        assert_eq!(
            clean_typed("open\x1b[2J (the)  [draft]\u{202E}\n").as_deref(),
            Some("open (the) [draft]")
        );
        assert_eq!(clean_typed(" \u{200B} "), None);
        assert!(clean_typed(&"ab ".repeat(400)).unwrap().chars().count() <= MAX_TRANSCRIPT_CHARS);
    }

    #[test]
    fn clean_caps_length() {
        let long = "word ".repeat(400);
        let c = clean_transcript(&long).unwrap();
        assert!(c.chars().count() <= MAX_TRANSCRIPT_CHARS, "{}", c.len());
    }

    #[test]
    fn clean_empty_is_none() {
        assert_eq!(clean_transcript(""), None);
        assert_eq!(clean_transcript("   \n "), None);
        assert_eq!(clean_transcript(" . "), None);
    }

    #[test]
    fn transcribe_audio_resamples_to_16k() {
        let a = Audio {
            samples: sine(440.0, 1.0, 48_000, 0.3),
            sample_rate: 48_000,
        };
        let mut m = MockTranscriber::says("  hello   world ");
        let t = transcribe_audio(&mut m, &a, &TranscribeOptions::default()).unwrap();
        assert_eq!(t, "hello world");
        assert_eq!(m.calls.len(), 1);
        assert!(m.calls[0].abs_diff(16_000) <= 1, "{}", m.calls[0]);

        let mut blank = MockTranscriber::says("[BLANK_AUDIO]");
        assert!(matches!(
            transcribe_audio(&mut blank, &a, &TranscribeOptions::default()),
            Err(VoiceError::Empty)
        ));

        let mut bad = MockTranscriber::fails("boom");
        assert!(matches!(
            transcribe_audio(&mut bad, &a, &TranscribeOptions::default()),
            Err(VoiceError::Stt(m)) if m == "boom"
        ));
    }
}
