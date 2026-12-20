// This file is derived from xcap (Apache-2.0) and is licensed under Apache-2.0 only.
//! PipeWire frame thread for the portal's ScreenCast stream.
//!
//! The stream connect, format negotiation pod and buffer processing are adapted
//! from xcap 0.10.1 `src/linux/wayland_video_recorder.rs`
//! (<https://github.com/nashaofu/xcap>, Apache-2.0). Changes: frames go through
//! [`crate::convert::to_rgba`], which honors the chunk's offset and row stride
//! (xcap ignores the stride); BGRA is also offered; the newest frame is kept in
//! a [`FrameStore`] instead of being sent over a channel; the thread can be
//! stopped through a PipeWire channel.

use std::io::Cursor;
use std::os::fd::OwnedFd;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use pipewire::{
    channel,
    context::ContextRc,
    keys::{MEDIA_CATEGORY, MEDIA_ROLE, MEDIA_TYPE},
    main_loop::MainLoopRc,
    properties,
    spa::{
        buffer::ChunkFlags,
        param::{
            format::{FormatProperties, MediaSubtype, MediaType},
            format_utils,
            video::{VideoFormat, VideoInfoRaw},
            ParamType,
        },
        pod::{self, serialize::PodSerializer, Pod},
        utils::{Direction, Fraction, Rectangle, SpaTypes},
    },
    stream::{StreamFlags, StreamRc, StreamState},
};

use crate::convert::{to_rgba, PixelFormat};

/// One converted frame: tightly packed RGBA.
#[derive(Clone)]
pub(crate) struct Frame {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Default)]
struct StoreState {
    frame: Option<Frame>,
    next_seq: u64,
    /// Transient error (for example one bad buffer); cleared by the next frame.
    error: Option<String>,
    /// The stream ended or failed; sticky, reported even when a frame exists.
    stopped: Option<String>,
}

/// Newest frame plus a condvar to wait for newer ones.
#[derive(Default)]
pub(crate) struct FrameStore {
    state: Mutex<StoreState>,
    cv: Condvar,
}

impl FrameStore {
    fn push(&self, width: u32, height: u32, rgba: Vec<u8>) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.next_seq += 1;
        st.frame = Some(Frame {
            seq: st.next_seq,
            width,
            height,
            rgba,
        });
        st.error = None;
        self.cv.notify_all();
    }

    /// Records that the stream is gone. Unlike [`Self::set_error`] this is
    /// reported even when an older frame exists and is never cleared.
    fn set_stopped(&self, err: String) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.stopped = Some(format!("screen sharing stopped: {err}"));
        self.cv.notify_all();
    }

    fn set_error(&self, err: String) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.error = Some(err);
        self.cv.notify_all();
    }

    /// Waits up to `timeout` for a frame with `seq > after`. Returns the newest
    /// frame either way (possibly an older one). Returns `Err` at once if the
    /// stream stopped, or after the timeout if no frame arrived but a
    /// transient error was recorded; `Ok(None)` if nothing happened at all.
    pub fn wait_newer(&self, after: u64, timeout: Duration) -> Result<Option<Frame>, String> {
        let deadline = Instant::now() + timeout;
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if st.stopped.is_some() {
                break;
            }
            if st.frame.as_ref().is_some_and(|f| f.seq > after) {
                break;
            }
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            st = self
                .cv
                .wait_timeout(st, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        if let Some(e) = &st.stopped {
            return Err(e.clone());
        }
        match (&st.frame, &st.error) {
            (Some(f), _) => Ok(Some(f.clone())),
            (None, Some(e)) => Err(e.clone()),
            (None, None) => Ok(None),
        }
    }
}

/// What a PipeWire stream state change means for the [`FrameStore`].
#[derive(Debug, PartialEq)]
enum StateReport {
    /// The stream ended after it had started: sticky (`set_stopped`).
    Stopped(String),
    /// The stream failed before it started streaming (`set_error`), so
    /// `open` reports this message instead of a generic first-frame timeout.
    Error(String),
}

fn classify_state(old: &StreamState, new: &StreamState) -> Option<StateReport> {
    let started = matches!(old, StreamState::Streaming | StreamState::Paused);
    match new {
        StreamState::Error(msg) if started => Some(StateReport::Stopped(msg.clone())),
        StreamState::Error(msg) => Some(StateReport::Error(msg.clone())),
        StreamState::Unconnected if started => {
            Some(StateReport::Stopped("stream disconnected".into()))
        }
        _ => None,
    }
}

/// Whether a buffer chunk carries pixels worth converting.
fn chunk_is_usable(size: u32, flags_corrupted: bool) -> bool {
    size > 0 && !flags_corrupted
}

fn pixel_format(f: VideoFormat) -> Option<PixelFormat> {
    match f {
        VideoFormat::RGB => Some(PixelFormat::Rgb),
        VideoFormat::RGBA => Some(PixelFormat::Rgba),
        VideoFormat::RGBx => Some(PixelFormat::Rgbx),
        VideoFormat::BGRx => Some(PixelFormat::Bgrx),
        VideoFormat::BGRA => Some(PixelFormat::Bgra),
        _ => None,
    }
}

/// Handle to the running PipeWire thread; dropping it stops the thread.
pub(crate) struct PipeWireThread {
    quit: channel::Sender<()>,
    handle: Option<JoinHandle<()>>,
}

impl Drop for PipeWireThread {
    fn drop(&mut self) {
        let _ = self.quit.send(());
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// Starts the PipeWire thread for `node_id`. `remote` is the fd from the
/// portal's `OpenPipeWireRemote`; `None` connects to the default daemon.
pub(crate) fn spawn(
    node_id: u32,
    remote: Option<OwnedFd>,
    store: Arc<FrameStore>,
) -> std::io::Result<PipeWireThread> {
    let (quit_tx, quit_rx) = channel::channel::<()>();
    let handle = thread::Builder::new()
        .name("glide-portal-pipewire".into())
        .spawn(move || {
            if let Err(e) = run(node_id, remote, quit_rx, store.clone()) {
                store.set_stopped(e);
            }
        })?;
    Ok(PipeWireThread {
        quit: quit_tx,
        handle: Some(handle),
    })
}

struct UserData {
    format: VideoInfoRaw,
}

fn run(
    node_id: u32,
    remote: Option<OwnedFd>,
    quit_rx: channel::Receiver<()>,
    store: Arc<FrameStore>,
) -> Result<(), String> {
    pipewire::init();
    let err = |what: &str| {
        let what = what.to_string();
        move |e: pipewire::Error| format!("{what}: {e}")
    };

    let main_loop = MainLoopRc::new(None).map_err(err("main loop"))?;
    let context = ContextRc::new(&main_loop, None).map_err(err("context"))?;
    let core = match remote {
        Some(fd) => context.connect_fd_rc(fd, None),
        None => context.connect_rc(None),
    }
    .map_err(err("connect"))?;

    let stream = StreamRc::new(
        core.clone(),
        "glide-portal",
        properties::properties! {
            *MEDIA_TYPE => "Video",
            *MEDIA_CATEGORY => "Capture",
            *MEDIA_ROLE => "Screen",
        },
    )
    .map_err(err("stream"))?;

    let process_store = store.clone();
    let state_store = store.clone();
    let _listener = stream
        .add_local_listener_with_user_data(UserData {
            format: Default::default(),
        })
        .param_changed(|_, user_data, id, param| {
            let Some(param) = param else {
                return;
            };
            if id != ParamType::Format.as_raw() {
                return;
            }
            let Ok((media_type, media_subtype)) = format_utils::parse_format(param) else {
                return;
            };
            if media_type != MediaType::Video || media_subtype != MediaSubtype::Raw {
                return;
            }
            let _ = user_data.format.parse(param);
        })
        .state_changed(move |_, _, old, new| match classify_state(&old, &new) {
            Some(StateReport::Stopped(msg)) => state_store.set_stopped(msg),
            Some(StateReport::Error(msg)) => state_store.set_error(msg),
            None => {}
        })
        .process(move |stream, user_data| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let datas = buffer.datas_mut();
            if datas.is_empty() {
                return;
            }
            let Some(fmt) = pixel_format(user_data.format.format()) else {
                process_store.set_error(format!(
                    "unsupported video format {:?}",
                    user_data.format.format()
                ));
                return;
            };
            let size = user_data.format.size();
            let (offset, chunk_size, stride) = {
                let c = datas[0].chunk();
                let corrupted = c.flags().contains(ChunkFlags::CORRUPTED);
                if !chunk_is_usable(c.size(), corrupted) {
                    return;
                }
                (c.offset() as usize, c.size() as usize, c.stride())
            };
            let bpp = if fmt == PixelFormat::Rgb { 3 } else { 4 };
            let stride = if stride > 0 {
                stride as usize
            } else {
                size.width as usize * bpp
            };
            let Some(data) = datas[0].data() else {
                return;
            };
            let end = offset.saturating_add(chunk_size).min(data.len());
            let Some(bytes) = data.get(offset..end) else {
                return;
            };
            match to_rgba(fmt, size.width, size.height, stride, bytes) {
                Ok(rgba) => process_store.push(size.width, size.height, rgba),
                Err(e) => process_store.set_error(e),
            }
        })
        .register()
        .map_err(err("listener"))?;

    let obj = pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::RGB,
            VideoFormat::RGBA,
            VideoFormat::RGBx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
        ),
        pod::property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            Rectangle {
                width: 1920,
                height: 1080
            },
            Rectangle {
                width: 1,
                height: 1
            },
            Rectangle {
                width: 8192,
                height: 8192
            }
        ),
        pod::property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            Fraction { num: 30, denom: 1 },
            Fraction { num: 0, denom: 1 },
            Fraction {
                num: 1000,
                denom: 1
            }
        ),
    );
    let values = PodSerializer::serialize(Cursor::new(Vec::new()), &pod::Value::Object(obj))
        .map_err(|e| format!("format pod: {e:?}"))?
        .0
        .into_inner();
    let mut params = [Pod::from_bytes(&values).ok_or("format pod: invalid bytes")?];

    stream
        .connect(
            Direction::Input,
            Some(node_id),
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
            &mut params,
        )
        .map_err(err("stream connect"))?;

    let ml = main_loop.clone();
    let _quit = quit_rx.attach(main_loop.loop_(), move |()| ml.quit());

    main_loop.run();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_waits_for_newer_frame_and_falls_back_to_latest() {
        let store = Arc::new(FrameStore::default());
        assert!(store
            .wait_newer(0, Duration::from_millis(5))
            .unwrap()
            .is_none());
        store.push(1, 1, vec![1, 2, 3, 4]);
        let f = store
            .wait_newer(0, Duration::from_millis(5))
            .unwrap()
            .unwrap();
        assert_eq!(f.seq, 1);
        // Nothing newer than 1: returns the latest after the timeout.
        let f2 = store
            .wait_newer(1, Duration::from_millis(5))
            .unwrap()
            .unwrap();
        assert_eq!(f2.seq, 1);
        let s2 = store.clone();
        let t = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            s2.push(1, 1, vec![5, 6, 7, 8]);
        });
        let f3 = store
            .wait_newer(1, Duration::from_secs(2))
            .unwrap()
            .unwrap();
        assert_eq!((f3.seq, f3.rgba[0]), (2, 5));
        t.join().unwrap();
    }

    #[test]
    fn store_reports_error_when_no_frame() {
        let store = FrameStore::default();
        store.set_error("boom".into());
        assert_eq!(
            store
                .wait_newer(0, Duration::from_millis(5))
                .err()
                .as_deref(),
            Some("boom")
        );
    }

    #[test]
    fn transient_error_does_not_end_wait_and_good_frame_wins() {
        let store = Arc::new(FrameStore::default());
        store.set_error("bad first buffer".into());
        let s2 = store.clone();
        let t = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            s2.push(1, 1, vec![1, 2, 3, 4]);
        });
        let f = store
            .wait_newer(0, Duration::from_secs(2))
            .unwrap()
            .unwrap();
        assert_eq!(f.seq, 1);
        t.join().unwrap();
    }

    #[test]
    fn stopped_error_wins_over_older_frame() {
        let store = FrameStore::default();
        store.push(1, 1, vec![1, 2, 3, 4]);
        store.set_stopped("node removed".into());
        let err = store.wait_newer(0, Duration::from_secs(5)).err().unwrap();
        assert_eq!(err, "screen sharing stopped: node removed");
        assert!(store.wait_newer(1, Duration::from_millis(5)).is_err());
    }

    #[test]
    fn state_errors_before_streaming_are_recorded_not_dropped() {
        use StreamState::*;
        assert_eq!(
            classify_state(&Connecting, &Error("no node".into())),
            Some(StateReport::Error("no node".into()))
        );
        assert_eq!(
            classify_state(&Streaming, &Error("gone".into())),
            Some(StateReport::Stopped("gone".into()))
        );
        assert_eq!(
            classify_state(&Paused, &Unconnected),
            Some(StateReport::Stopped("stream disconnected".into()))
        );
        assert_eq!(classify_state(&Connecting, &Unconnected), None);
        assert_eq!(classify_state(&Connecting, &Paused), None);
        assert_eq!(classify_state(&Paused, &Streaming), None);
    }

    #[test]
    fn chunk_usability() {
        assert!(chunk_is_usable(10, false));
        assert!(!chunk_is_usable(0, false));
        assert!(!chunk_is_usable(10, true));
    }
}
