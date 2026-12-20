//! The portal session: ScreenCast only (capture-only), or RemoteDesktop with a
//! ScreenCast stream (capture + control).
//!
//! A worker thread owns the ashpd proxies and the portal `Session` and runs a
//! tokio current-thread runtime to drive them. ashpd itself is built with its
//! `async-io` feature (zbus runs its own I/O thread), because xcap enables that
//! feature and ashpd refuses `tokio` and `async-io` together.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::os::fd::OwnedFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use ashpd::desktop::remote_desktop::{
    Axis, DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions,
};
use ashpd::desktop::screencast::{
    CursorMode, Screencast, SelectSourcesOptions, SourceType, Stream,
};
use ashpd::desktop::{PersistMode, Session};
use glide_input::PortalCmd;

use crate::frames::{self, FrameStore, PipeWireThread};

const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(5);
const NEWER_FRAME_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Debug, thiserror::Error)]
pub enum PortalError {
    #[error("portal: {0}")]
    Portal(String),
    /// The user dismissed the portal dialog.
    #[error("portal: {0}")]
    Cancelled(String),
    /// The portal answered a request with a failure (no reason given). With
    /// a saved restore token this is how a stale token shows up (GNOME:
    /// "No remote desktop session found").
    #[error("portal: {0}")]
    Rejected(String),
    #[error("pipewire: {0}")]
    PipeWire(String),
    #[error("timeout: {0}")]
    Timeout(String),
    #[error("io: {0}")]
    Io(String),
}

impl From<ashpd::Error> for PortalError {
    fn from(e: ashpd::Error) -> Self {
        match e {
            ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled) => {
                PortalError::Cancelled(e.to_string())
            }
            ashpd::Error::Response(ashpd::desktop::ResponseError::Other) => {
                PortalError::Rejected(e.to_string())
            }
            e => PortalError::Portal(e.to_string()),
        }
    }
}

impl From<std::io::Error> for PortalError {
    fn from(e: std::io::Error) -> Self {
        PortalError::Io(e.to_string())
    }
}

/// What a [`PortalSession`] may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionMode {
    /// A plain ScreenCast session: frames only, no input, never persisted.
    CaptureOnly,
    /// RemoteDesktop + ScreenCast: frames and pointer/keyboard input. May be
    /// remembered with a restore token.
    Control,
}

/// The restore token file actually used: only control sessions read or write
/// one, so a capture-only run never touches remote-control permission.
fn token_file_for(mode: SessionMode, file: Option<PathBuf>) -> Option<PathBuf> {
    match mode {
        SessionMode::Control => file,
        SessionMode::CaptureOnly => None,
    }
}

/// Whether a session that failed to start should be retried once without
/// the saved restore token: only when a token was offered and the portal
/// answered the session start with a failure (a stale token makes GNOME fail
/// with "no information"); never when the user cancelled the dialog, the
/// worker died, D-Bus is unreachable or for local errors.
fn retry_without_token(used_token: bool, err: &PortalError) -> bool {
    used_token && matches!(err, PortalError::Rejected(_))
}

/// Set when a stale token was dropped and the dialog asked again.
static STALE_TOKEN_RETRIED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Whether a saved Wayland permission was found stale (and the dialog asked
/// again) since the last call; for front ends that don't show stderr.
pub fn take_stale_token_notice() -> bool {
    STALE_TOKEN_RETRIED.swap(false, std::sync::atomic::Ordering::SeqCst)
}

/// Persist only a control session that has somewhere to store the token.
fn persist_mode(mode: SessionMode, has_token_file: bool) -> PersistMode {
    if mode == SessionMode::Control && has_token_file {
        PersistMode::ExplicitlyRevoked
    } else {
        PersistMode::DoNot
    }
}

/// The live portal session, owned by the worker thread.
enum Live {
    Capture(Session<Screencast>),
    Control(RemoteDesktop, Session<RemoteDesktop>),
}

impl Live {
    async fn close(&self) {
        let _ = match self {
            Live::Capture(s) => s.close().await,
            Live::Control(_, s) => s.close().await,
        };
    }
}

enum Job {
    Run(Vec<PortalCmd>, mpsc::Sender<Result<(), PortalError>>),
}

struct Started {
    node_id: u32,
    size: Option<(u32, u32)>,
    restore_token: Option<String>,
    remote: Option<OwnedFd>,
}

/// One live portal session: frames in, and (in [`SessionMode::Control`])
/// input out.
pub struct PortalSession {
    // Field order matters for Drop: stop PipeWire first, then close the portal
    // session by dropping the job sender and joining the worker.
    pipewire: Option<PipeWireThread>,
    jobs: Option<Mutex<mpsc::Sender<Job>>>,
    worker: Option<JoinHandle<()>>,
    store: Arc<FrameStore>,
    last_seen: Mutex<u64>,
    size: (u32, u32),
    mode: SessionMode,
}

impl PortalSession {
    /// Opens the session. Blocks until the portal session has started (this
    /// may show the desktop's consent dialog), starts the PipeWire frame
    /// thread and waits up to 5 s for the first frame.
    ///
    /// In [`SessionMode::Control`] with a `restore_token_file`, the session is
    /// persisted: the saved token is offered to skip the dialog, and the new
    /// one is saved (mode 0600). Without a file, or in
    /// [`SessionMode::CaptureOnly`] (which ignores the file), nothing is
    /// persisted, read or written.
    pub fn open(
        mode: SessionMode,
        restore_token_file: Option<PathBuf>,
    ) -> Result<Arc<PortalSession>, PortalError> {
        let restore_token_file = token_file_for(mode, restore_token_file);
        let persist = persist_mode(mode, restore_token_file.is_some());
        let token = restore_token_file.as_deref().and_then(read_token);
        let (started, worker, job_tx) = match start_worker(mode, persist, token.clone()) {
            Ok(s) => s,
            Err(e) if retry_without_token(token.is_some(), &e) => {
                if let Some(path) = &restore_token_file {
                    let _ = std::fs::remove_file(path);
                }
                eprintln!("glide: saved Wayland permission was stale; asking again");
                STALE_TOKEN_RETRIED.store(true, std::sync::atomic::Ordering::SeqCst);
                start_worker(mode, persist, None)?
            }
            Err(e) => return Err(e),
        };

        let mut session = PortalSession {
            pipewire: None,
            jobs: Some(Mutex::new(job_tx)),
            worker: Some(worker),
            store: Arc::new(FrameStore::default()),
            last_seen: Mutex::new(0),
            size: started.size.unwrap_or((0, 0)),
            mode,
        };

        if let (Some(path), Some(tok)) = (&restore_token_file, &started.restore_token) {
            if let Err(e) = write_token(path, tok) {
                eprintln!("glide: warning: could not save portal restore token: {e}");
            }
        }

        session.pipewire = Some(frames::spawn(
            started.node_id,
            started.remote,
            session.store.clone(),
        )?);

        // A transient error (e.g. one bad buffer) does not end the wait; the
        // store only reports it if no good frame arrives before the deadline.
        let first = session
            .store
            .wait_newer(0, FIRST_FRAME_TIMEOUT)
            .map_err(PortalError::PipeWire)?
            .ok_or_else(|| {
                PortalError::Timeout(format!(
                    "no frame from PipeWire node {} within {FIRST_FRAME_TIMEOUT:?}",
                    started.node_id
                ))
            })?;
        if session.size == (0, 0) {
            // The portal did not report a logical size; fall back to pixels.
            session.size = (first.width, first.height);
        }
        Ok(Arc::new(session))
    }

    /// Logical stream size: the coordinate space of pointer motion.
    pub fn stream_size(&self) -> (u32, u32) {
        self.size
    }

    /// The most recent frame as `(width, height, rgba)`. Waits up to 1 s for a
    /// frame newer than the one returned by the previous call.
    pub fn latest_frame(&self) -> Result<(u32, u32, Vec<u8>), PortalError> {
        let mut last = self.last_seen.lock().unwrap_or_else(|e| e.into_inner());
        let frame = self
            .store
            .wait_newer(*last, NEWER_FRAME_TIMEOUT)
            .map_err(PortalError::PipeWire)?
            .ok_or_else(|| PortalError::Timeout("no frame received yet".into()))?;
        *last = frame.seq;
        Ok((frame.width, frame.height, frame.rgba))
    }

    /// Executes `cmds` in order on the session worker. On error, pressed keys
    /// and buttons are released (best effort) before the error is returned.
    /// A capture-only session refuses all input.
    pub fn run(&self, cmds: Vec<PortalCmd>) -> Result<(), PortalError> {
        if self.mode == SessionMode::CaptureOnly {
            return Err(PortalError::Portal("capture-only session".into()));
        }
        let (tx, rx) = mpsc::channel();
        let gone = || PortalError::Portal("session worker exited".into());
        self.jobs
            .as_ref()
            .ok_or_else(gone)?
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(Job::Run(cmds, tx))
            .map_err(|_| gone())?;
        rx.recv().map_err(|_| gone())?
    }
}

impl Drop for PortalSession {
    fn drop(&mut self) {
        self.pipewire.take();
        self.jobs.take();
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

type StartedWorker = (Started, thread::JoinHandle<()>, mpsc::Sender<Job>);

/// Starts the session worker and waits until the portal session has started.
fn start_worker(
    mode: SessionMode,
    persist: PersistMode,
    token: Option<String>,
) -> Result<StartedWorker, PortalError> {
    let (job_tx, job_rx) = mpsc::channel::<Job>();
    let (start_tx, start_rx) = mpsc::channel::<Result<Started, PortalError>>();
    let worker = thread::Builder::new()
        .name("glide-portal-session".into())
        .spawn(move || worker_main(mode, persist, token, start_tx, job_rx))?;
    match start_rx.recv() {
        Ok(Ok(s)) => Ok((s, worker, job_tx)),
        Ok(Err(e)) => {
            let _ = worker.join();
            Err(e)
        }
        Err(_) => {
            let _ = worker.join();
            Err(PortalError::Portal("session worker exited".into()))
        }
    }
}

fn read_token(path: &Path) -> Option<String> {
    let s = fs::read_to_string(path).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

fn write_token(path: &Path, token: &str) -> Result<(), PortalError> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            fs::create_dir_all(dir)?;
        }
    }
    let mut tmp_name = path.as_os_str().to_owned();
    tmp_name.push(".tmp");
    let tmp = PathBuf::from(tmp_name);
    let res = (|| -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        // `mode` only applies on creation; tighten a stale temp file too.
        f.set_permissions(fs::Permissions::from_mode(0o600))?;
        f.write_all(token.as_bytes())?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    Ok(res?)
}

fn worker_main(
    mode: SessionMode,
    persist: PersistMode,
    token: Option<String>,
    start_tx: mpsc::Sender<Result<Started, PortalError>>,
    job_rx: mpsc::Receiver<Job>,
) {
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            let _ = start_tx.send(Err(PortalError::Io(e.to_string())));
            return;
        }
    };
    let opened = rt.block_on(async {
        match mode {
            SessionMode::CaptureOnly => start_capture().await,
            SessionMode::Control => start_control(persist, token.as_deref()).await,
        }
    });
    let (live, started) = match opened {
        Ok(v) => v,
        Err(e) => {
            let _ = start_tx.send(Err(e));
            return;
        }
    };
    let node_id = started.node_id;
    if start_tx.send(Ok(started)).is_err() {
        rt.block_on(live.close());
        return;
    }
    // Runs until every job sender is dropped (PortalSession dropped).
    while let Ok(job) = job_rx.recv() {
        match job {
            Job::Run(cmds, reply) => {
                let res = match &live {
                    Live::Control(rd, session) => {
                        rt.block_on(run_cmds(rd, session, node_id, &cmds))
                    }
                    Live::Capture(_) => Err(PortalError::Portal("capture-only session".into())),
                };
                let _ = reply.send(res);
            }
        }
    }
    rt.block_on(live.close());
}

/// Builds [`Started`] from the first stream of a started session.
fn started_from(
    streams: &[Stream],
    restore_token: Option<&str>,
    remote: Option<OwnedFd>,
    what: &str,
) -> Result<Started, PortalError> {
    let stream = streams
        .first()
        .ok_or_else(|| PortalError::Portal(format!("{what} session has no ScreenCast stream")))?;
    let size = stream
        .size()
        .and_then(|(w, h)| Some((u32::try_from(w).ok()?, u32::try_from(h).ok()?)))
        .filter(|&(w, h)| w > 0 && h > 0);
    Ok(Started {
        node_id: stream.pipe_wire_node_id(),
        size,
        restore_token: restore_token.map(str::to_string),
        remote,
    })
}

/// A plain ScreenCast session: one monitor, embedded cursor, not persisted.
async fn start_capture() -> Result<(Live, Started), PortalError> {
    let sc = Screencast::new().await?;
    let session = sc.create_session(Default::default()).await?;
    sc.select_sources(
        &session,
        SelectSourcesOptions::default()
            .set_sources(SourceType::MONITOR)
            .set_multiple(false)
            .set_cursor_mode(CursorMode::EMBEDDED)
            .set_persist_mode(PersistMode::DoNot),
    )
    .await?
    .response()?;
    let resp = sc
        .start(&session, None, Default::default())
        .await?
        .response()?;
    // Sandboxed apps can only reach the stream through this fd; outside a
    // sandbox the default daemon works too, so failure is not fatal.
    let remote = sc
        .open_pipe_wire_remote(&session, Default::default())
        .await
        .ok();
    // No restore token is kept for capture-only sessions.
    let started = started_from(resp.streams(), None, remote, "ScreenCast")?;
    Ok((Live::Capture(session), started))
}

async fn start_control(
    persist: PersistMode,
    token: Option<&str>,
) -> Result<(Live, Started), PortalError> {
    let rd = RemoteDesktop::new().await?;
    let sc = Screencast::new().await?;
    let session = rd.create_session(Default::default()).await?;

    rd.select_devices(
        &session,
        SelectDevicesOptions::default()
            .set_devices(DeviceType::KEYBOARD | DeviceType::POINTER)
            .set_persist_mode(persist)
            .set_restore_token(token),
    )
    .await?
    .response()?;

    // Persistence for a combined session is requested on SelectDevices only;
    // the portal rejects persist_mode on SelectSources for RemoteDesktop
    // sessions.
    sc.select_sources(
        &session,
        SelectSourcesOptions::default()
            .set_sources(SourceType::MONITOR)
            .set_multiple(false)
            .set_cursor_mode(CursorMode::EMBEDDED),
    )
    .await?
    .response()?;

    let resp = rd
        .start(&session, None, Default::default())
        .await?
        .response()?;
    let remote = sc
        .open_pipe_wire_remote(&session, Default::default())
        .await
        .ok();
    let started = started_from(
        resp.streams(),
        resp.restore_token(),
        remote,
        "RemoteDesktop (portal too old?)",
    )?;
    Ok((Live::Control(rd, session), started))
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Held {
    Key(i32),
    Button(i32),
}

async fn run_cmds(
    rd: &RemoteDesktop,
    session: &Session<RemoteDesktop>,
    node_id: u32,
    cmds: &[PortalCmd],
) -> Result<(), PortalError> {
    let mut held = BTreeSet::new();
    for cmd in cmds {
        if let Err(e) = run_one(rd, session, node_id, *cmd, &mut held).await {
            for h in held.iter().rev() {
                let _ = match *h {
                    Held::Key(sym) => {
                        rd.notify_keyboard_keysym(
                            session,
                            sym,
                            KeyState::Released,
                            Default::default(),
                        )
                        .await
                    }
                    Held::Button(code) => {
                        rd.notify_pointer_button(
                            session,
                            code,
                            KeyState::Released,
                            Default::default(),
                        )
                        .await
                    }
                };
            }
            return Err(e);
        }
    }
    Ok(())
}

fn state(pressed: bool) -> KeyState {
    if pressed {
        KeyState::Pressed
    } else {
        KeyState::Released
    }
}

async fn run_one(
    rd: &RemoteDesktop,
    session: &Session<RemoteDesktop>,
    node_id: u32,
    cmd: PortalCmd,
    held: &mut BTreeSet<Held>,
) -> Result<(), PortalError> {
    match cmd {
        PortalCmd::Motion { x, y } => {
            rd.notify_pointer_motion_absolute(session, node_id, x, y, Default::default())
                .await?
        }
        PortalCmd::Button { code, pressed } => {
            rd.notify_pointer_button(session, code, state(pressed), Default::default())
                .await?;
            track(held, Held::Button(code), pressed);
        }
        PortalCmd::Keysym { sym, pressed } => {
            rd.notify_keyboard_keysym(session, sym, state(pressed), Default::default())
                .await?;
            track(held, Held::Key(sym), pressed);
        }
        PortalCmd::Axis { vertical, steps } => {
            let axis = if vertical {
                Axis::Vertical
            } else {
                Axis::Horizontal
            };
            rd.notify_pointer_axis_discrete(session, axis, steps, Default::default())
                .await?
        }
        PortalCmd::Sleep { ms } => tokio::time::sleep(Duration::from_millis(ms)).await,
    }
    Ok(())
}

fn track(held: &mut BTreeSet<Held>, h: Held, pressed: bool) {
    if pressed {
        held.insert(h);
    } else {
        held.remove(&h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_file_roundtrip_is_0600() {
        let dir = std::env::temp_dir().join(format!("glide-portal-test-{}", std::process::id()));
        let path = dir.join("sub").join("token");
        write_token(&path, "abc-123").unwrap();
        assert_eq!(read_token(&path).as_deref(), Some("abc-123"));
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        fs::write(&path, "  \n").unwrap();
        assert_eq!(read_token(&path), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn capture_only_never_uses_a_restore_token() {
        let f = Some(PathBuf::from("/tmp/tok"));
        assert_eq!(token_file_for(SessionMode::CaptureOnly, f.clone()), None);
        assert_eq!(token_file_for(SessionMode::Control, f.clone()), f);
        assert_eq!(token_file_for(SessionMode::Control, None), None);
    }

    #[test]
    fn stale_token_is_retried_once_only_when_the_session_start_failed() {
        let failed =
            PortalError::from(ashpd::Error::Response(ashpd::desktop::ResponseError::Other));
        assert!(retry_without_token(true, &failed));
        assert!(!retry_without_token(false, &failed), "no token was used");
        let cancelled = PortalError::Cancelled("Portal request was cancelled".into());
        assert!(!retry_without_token(true, &cancelled), "the user said no");
        for other in [
            // The worker thread died / D-Bus is down: not a stale token.
            PortalError::Portal("session worker exited".into()),
            PortalError::Portal("ZBus Error: no session bus".into()),
            PortalError::Io("x".into()),
            PortalError::PipeWire("x".into()),
            PortalError::Timeout("x".into()),
        ] {
            assert!(!retry_without_token(true, &other), "{other}");
        }
    }

    #[test]
    fn portal_answers_are_classified() {
        use ashpd::desktop::ResponseError;
        let e = PortalError::from(ashpd::Error::Response(ResponseError::Cancelled));
        assert!(matches!(e, PortalError::Cancelled(_)), "{e:?}");
        assert_eq!(e.to_string(), "portal: Portal request was cancelled");
        let e = PortalError::from(ashpd::Error::Response(ResponseError::Other));
        assert!(matches!(e, PortalError::Rejected(_)), "{e:?}");
        assert_eq!(
            e.to_string(),
            "portal: Portal request didn't succeed with no information"
        );
        assert!(matches!(
            PortalError::from(ashpd::Error::NoResponse),
            PortalError::Portal(_)
        ));
    }

    #[test]
    fn stale_notice_is_taken_once() {
        STALE_TOKEN_RETRIED.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(take_stale_token_notice());
        assert!(!take_stale_token_notice());
    }

    #[test]
    fn persist_only_for_control_with_a_token_file() {
        assert_eq!(
            persist_mode(SessionMode::Control, true),
            PersistMode::ExplicitlyRevoked
        );
        assert_eq!(
            persist_mode(SessionMode::Control, false),
            PersistMode::DoNot
        );
        assert_eq!(
            persist_mode(SessionMode::CaptureOnly, true),
            PersistMode::DoNot
        );
        assert_eq!(
            persist_mode(SessionMode::CaptureOnly, false),
            PersistMode::DoNot
        );
    }

    #[test]
    #[ignore = "shows the desktop permission dialog; run manually on Wayland"]
    fn open_session_and_grab_frame() {
        let token = std::env::temp_dir().join("glide-portal-manual-token");
        let s =
            PortalSession::open(SessionMode::Control, Some(token)).expect("open portal session");
        let (w, h) = s.stream_size();
        assert!(w > 0 && h > 0, "stream size {w}x{h}");
        let (fw, fh, rgba) = s.latest_frame().expect("frame");
        assert_eq!(rgba.len(), fw as usize * fh as usize * 4);
        s.run(vec![PortalCmd::Motion {
            x: w as f64 / 2.0,
            y: h as f64 / 2.0,
        }])
        .expect("pointer motion");
    }
}
