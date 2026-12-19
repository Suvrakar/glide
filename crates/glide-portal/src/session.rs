//! The shared RemoteDesktop+ScreenCast portal session.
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
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::{PersistMode, Session};
use glide_input::PortalCmd;

use crate::frames::{self, FrameStore, PipeWireThread};

const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(5);
const NEWER_FRAME_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Debug, thiserror::Error)]
pub enum PortalError {
    #[error("portal: {0}")]
    Portal(String),
    #[error("pipewire: {0}")]
    PipeWire(String),
    #[error("timeout: {0}")]
    Timeout(String),
    #[error("io: {0}")]
    Io(String),
}

impl From<ashpd::Error> for PortalError {
    fn from(e: ashpd::Error) -> Self {
        PortalError::Portal(e.to_string())
    }
}

impl From<std::io::Error> for PortalError {
    fn from(e: std::io::Error) -> Self {
        PortalError::Io(e.to_string())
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

/// One live RemoteDesktop+ScreenCast session: frames in, input out.
pub struct PortalSession {
    // Field order matters for Drop: stop PipeWire first, then close the portal
    // session by dropping the job sender and joining the worker.
    pipewire: Option<PipeWireThread>,
    jobs: Option<Mutex<mpsc::Sender<Job>>>,
    worker: Option<JoinHandle<()>>,
    store: Arc<FrameStore>,
    last_seen: Mutex<u64>,
    size: (u32, u32),
}

impl PortalSession {
    /// Opens the session. Blocks until the portal session has started (this
    /// may show the desktop's consent dialog), saves the new restore token
    /// (mode 0600) to `restore_token_file`, starts the PipeWire frame thread
    /// and waits up to 5 s for the first frame.
    pub fn open(restore_token_file: Option<PathBuf>) -> Result<Arc<PortalSession>, PortalError> {
        let token = restore_token_file.as_deref().and_then(read_token);
        let (job_tx, job_rx) = mpsc::channel::<Job>();
        let (start_tx, start_rx) = mpsc::channel::<Result<Started, PortalError>>();

        let worker = thread::Builder::new()
            .name("glide-portal-session".into())
            .spawn(move || worker_main(token, start_tx, job_rx))?;

        let started = match start_rx.recv() {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                let _ = worker.join();
                return Err(e);
            }
            Err(_) => {
                let _ = worker.join();
                return Err(PortalError::Portal("session worker exited".into()));
            }
        };

        let mut session = PortalSession {
            pipewire: None,
            jobs: Some(Mutex::new(job_tx)),
            worker: Some(worker),
            store: Arc::new(FrameStore::default()),
            last_seen: Mutex::new(0),
            size: started.size.unwrap_or((0, 0)),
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
    pub fn run(&self, cmds: Vec<PortalCmd>) -> Result<(), PortalError> {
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
    let opened = rt.block_on(start_session(token.as_deref()));
    let (rd, session, started) = match opened {
        Ok(v) => v,
        Err(e) => {
            let _ = start_tx.send(Err(e));
            return;
        }
    };
    let node_id = started.node_id;
    if start_tx.send(Ok(started)).is_err() {
        let _ = rt.block_on(session.close());
        return;
    }
    // Runs until every job sender is dropped (PortalSession dropped).
    while let Ok(job) = job_rx.recv() {
        match job {
            Job::Run(cmds, reply) => {
                let res = rt.block_on(run_cmds(&rd, &session, node_id, &cmds));
                let _ = reply.send(res);
            }
        }
    }
    let _ = rt.block_on(session.close());
}

async fn start_session(
    token: Option<&str>,
) -> Result<(RemoteDesktop, Session<RemoteDesktop>, Started), PortalError> {
    let rd = RemoteDesktop::new().await?;
    let sc = Screencast::new().await?;
    let session = rd.create_session(Default::default()).await?;

    rd.select_devices(
        &session,
        SelectDevicesOptions::default()
            .set_devices(DeviceType::KEYBOARD | DeviceType::POINTER)
            .set_persist_mode(PersistMode::ExplicitlyRevoked)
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
    let stream = resp.streams().first().ok_or_else(|| {
        PortalError::Portal(
            "RemoteDesktop session has no ScreenCast stream (portal too old?)".into(),
        )
    })?;
    let size = stream
        .size()
        .and_then(|(w, h)| Some((u32::try_from(w).ok()?, u32::try_from(h).ok()?)))
        .filter(|&(w, h)| w > 0 && h > 0);
    // Sandboxed apps can only reach the stream through this fd; outside a
    // sandbox the default daemon works too, so failure is not fatal.
    let remote = sc
        .open_pipe_wire_remote(&session, Default::default())
        .await
        .ok();
    let started = Started {
        node_id: stream.pipe_wire_node_id(),
        size,
        restore_token: resp.restore_token().map(str::to_string),
        remote,
    };
    Ok((rd, session, started))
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
    #[ignore = "shows the desktop permission dialog; run manually on Wayland"]
    fn open_session_and_grab_frame() {
        let token = std::env::temp_dir().join("glide-portal-manual-token");
        let s = PortalSession::open(Some(token)).expect("open portal session");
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
