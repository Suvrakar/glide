//! The real microphone, via cpal (feature `mic`).
//!
//! The cpal callback is safe Rust: it converts samples to f32 and sends them
//! over a channel. cpal's `Stream` may be `!Send`, so use a `CpalSource` only
//! on the thread that created it.
use crate::audio::{i16_to_f32, u16_to_f32};
use crate::{AudioSource, Format, VoiceError};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputDevice {
    pub name: String,
    pub is_default: bool,
}

pub fn list_input_devices() -> Result<Vec<InputDevice>, VoiceError> {
    let host = cpal::default_host();
    let default_id = host.default_input_device().and_then(|d| d.id().ok());
    Ok(host
        .input_devices()
        .map_err(device_err)?
        .map(|d| InputDevice {
            name: device_name(&d),
            is_default: default_id.is_some() && d.id().ok() == default_id,
        })
        .collect())
}

fn device_name(d: &cpal::Device) -> String {
    d.description()
        .map(|x| x.name().to_string())
        .unwrap_or_else(|_| "(unnamed device)".into())
}

fn device_err(e: impl std::fmt::Display) -> VoiceError {
    VoiceError::Device(e.to_string())
}

/// Index of the device to use: the first whose name contains `hint`
/// (case-insensitive), or `default` when there is no hint. A hint that
/// matches nothing gives `None` (never silently another microphone).
pub fn choose(names: &[String], default: Option<usize>, hint: Option<&str>) -> Option<usize> {
    match hint.map(str::trim).filter(|h| !h.is_empty()) {
        Some(h) => {
            let h = h.to_lowercase();
            names.iter().position(|n| n.to_lowercase().contains(&h))
        }
        None => default.filter(|&i| i < names.len()),
    }
}

/// Whether a stream error should end the recording. Glitches (buffer
/// over/underruns, a rerouted default device, refused real-time priority, a
/// momentarily busy device) don't; unknown kinds do.
pub fn is_fatal(kind: cpal::ErrorKind) -> bool {
    use cpal::ErrorKind::*;
    !matches!(kind, Xrun | DeviceChanged | RealtimeDenied | DeviceBusy)
}

/// Builds an input stream for sample type `T`, converting to f32 in the callback.
fn build_stream<T: cpal::SizedSample + Send + 'static>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    convert: fn(T) -> f32,
    tx: Sender<Vec<f32>>,
    failed: Arc<AtomicBool>,
    max_samples: usize,
) -> Result<cpal::Stream, VoiceError> {
    let mut sent = 0usize;
    let warned = AtomicBool::new(false);
    device
        .build_input_stream::<T, _, _>(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                if sent >= max_samples {
                    return;
                }
                let take = data.len().min(max_samples - sent);
                sent += take;
                // The receiver is gone after stop(); nothing to do then.
                let _ = tx.send(data[..take].iter().map(|&s| convert(s)).collect());
            },
            move |err: cpal::Error| {
                if is_fatal(err.kind()) {
                    failed.store(true, Ordering::SeqCst);
                } else if !warned.swap(true, Ordering::SeqCst) {
                    eprintln!("glide: microphone glitch ignored: {}", err.kind());
                }
            },
            None,
        )
        .map_err(device_err)
}

pub struct CpalSource {
    device_hint: Option<String>,
    max_seconds: u32,
    stream: Option<cpal::Stream>,
    rx: Option<Receiver<Vec<f32>>>,
    failed: Arc<AtomicBool>,
}

impl CpalSource {
    pub fn new(device_hint: Option<String>, max_seconds: u32) -> Self {
        CpalSource {
            device_hint: device_hint.filter(|h| !h.trim().is_empty()),
            max_seconds: max_seconds.clamp(1, 300),
            stream: None,
            rx: None,
            failed: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl AudioSource for CpalSource {
    fn start(&mut self) -> Result<Format, VoiceError> {
        let host = cpal::default_host();
        let device = match &self.device_hint {
            None => host.default_input_device().ok_or(VoiceError::NoDevice)?,
            Some(hint) => {
                let devices: Vec<cpal::Device> =
                    host.input_devices().map_err(device_err)?.collect();
                if devices.is_empty() {
                    return Err(VoiceError::NoDevice);
                }
                let names: Vec<String> = devices.iter().map(device_name).collect();
                let i = choose(&names, None, Some(hint)).ok_or_else(|| {
                    VoiceError::Device(format!(
                        "no microphone matches {hint:?} (see `glide voice devices`)"
                    ))
                })?;
                devices.into_iter().nth(i).ok_or(VoiceError::NoDevice)?
            }
        };
        let supported = device.default_input_config().map_err(device_err)?;
        let config = supported.config();
        let format = Format {
            sample_rate: config.sample_rate,
            channels: config.channels,
        };
        // A little over the recorder's own cap, which is the real limit.
        let max_samples = (self.max_seconds as usize + 1)
            * format.sample_rate as usize
            * usize::from(format.channels.max(1));
        let (tx, rx) = mpsc::channel();
        self.failed.store(false, Ordering::SeqCst);
        let failed = self.failed.clone();
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => {
                build_stream::<f32>(&device, config, |s| s, tx, failed, max_samples)?
            }
            cpal::SampleFormat::I16 => {
                build_stream::<i16>(&device, config, i16_to_f32, tx, failed, max_samples)?
            }
            cpal::SampleFormat::U16 => {
                build_stream::<u16>(&device, config, u16_to_f32, tx, failed, max_samples)?
            }
            _ => return Err(VoiceError::Device("unsupported sample format".into())),
        };
        stream.play().map_err(device_err)?;
        self.stream = Some(stream);
        self.rx = Some(rx);
        Ok(format)
    }

    fn read(&mut self, timeout: Duration) -> Result<Option<Vec<f32>>, VoiceError> {
        if self.failed.load(Ordering::SeqCst) {
            return Err(VoiceError::Device("the audio stream failed".into()));
        }
        let Some(rx) = &self.rx else {
            return Ok(None);
        };
        match rx.recv_timeout(timeout) {
            Ok(chunk) => Ok(Some(chunk)),
            Err(RecvTimeoutError::Timeout) => Ok(Some(Vec::new())),
            Err(RecvTimeoutError::Disconnected) => Ok(None),
        }
    }

    /// Drops the stream, which closes the microphone.
    fn stop(&mut self) {
        self.stream = None;
        self.rx = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fatal_stream_errors_stop_recording() {
        use cpal::ErrorKind::*;
        for k in [
            DeviceNotAvailable,
            HostUnavailable,
            PermissionDenied,
            StreamInvalidated,
            BackendError,
            Other,
        ] {
            assert!(is_fatal(k), "{k:?} must stop the recording");
        }
        for k in [Xrun, DeviceChanged, RealtimeDenied, DeviceBusy] {
            assert!(!is_fatal(k), "{k:?} is a glitch, not a failure");
        }
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn pick_device_by_hint() {
        let n = names(&["Built-in Audio", "USB Headset Mic", "HDMI"]);
        assert_eq!(choose(&n, Some(0), Some("headset")), Some(1));
        assert_eq!(choose(&n, Some(0), Some("USB HEADSET")), Some(1));
        assert_eq!(choose(&n, Some(2), None), Some(2));
        assert_eq!(choose(&n, None, None), None);
        assert_eq!(choose(&n, Some(0), Some("webcam")), None);
        assert_eq!(choose(&n, Some(0), Some("  ")), Some(0));
    }
}
