//! Runs a blocking accessibility backend on its own thread, with a timeout.
use crate::{A11yError, A11yProvider, ElementTree};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A backend that lives on one thread (it may hold non-`Send` COM or D-Bus state).
pub trait Backend {
    fn snapshot(&mut self, max_elements: usize) -> Result<ElementTree, A11yError>;
}

type Reply = Result<ElementTree, A11yError>;

struct Request {
    max_elements: usize,
    reply: mpsc::SyncSender<Reply>,
}

/// Pause after a timed-out snapshot before the backend is asked again.
pub const DEFAULT_BACKOFF: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Health {
    /// Set for good: the backend can't start or its thread is gone.
    dead: Option<String>,
    /// After a timeout: no requests before this instant.
    paused_until: Option<Instant>,
}

/// An [`A11yProvider`] whose backend runs on a dedicated thread.
///
/// A snapshot that takes longer than `timeout` returns [`A11yError::Timeout`]
/// and pauses the provider: calls return `Unavailable` at once until the
/// backoff has passed *and* the slow request has finished, so a hung backend
/// costs the agent at most one timeout and never piles up requests. A backend
/// that fails to start, or a thread that dies, disables it for good.
pub struct ThreadedProvider {
    tx: Sender<Request>,
    timeout: Duration,
    backoff: Duration,
    /// Requests sent and not yet answered by the backend thread.
    pending: Arc<AtomicUsize>,
    health: Mutex<Health>,
}

impl ThreadedProvider {
    /// Starts the thread; `init` creates the backend on it.
    pub fn spawn<B, F>(name: &str, timeout: Duration, init: F) -> ThreadedProvider
    where
        B: Backend + 'static,
        F: FnOnce() -> Result<B, A11yError> + Send + 'static,
    {
        let (tx, rx) = mpsc::channel::<Request>();
        let pending = Arc::new(AtomicUsize::new(0));
        let thread_pending = pending.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("glide-a11y-{name}"))
            .spawn(move || {
                let mut backend = init();
                while let Ok(req) = rx.recv() {
                    let r = match backend.as_mut() {
                        Ok(b) => b.snapshot(req.max_elements),
                        Err(e) => Err(A11yError::Unavailable(e.to_string())),
                    };
                    let _ = req.reply.send(r);
                    thread_pending.fetch_sub(1, Ordering::SeqCst);
                }
            });
        let dead = spawned
            .err()
            .map(|e| format!("could not start thread: {e}"));
        ThreadedProvider {
            tx,
            timeout,
            backoff: DEFAULT_BACKOFF,
            pending,
            health: Mutex::new(Health {
                dead,
                paused_until: None,
            }),
        }
    }

    /// Sets the pause after a timeout (default [`DEFAULT_BACKOFF`]).
    pub fn with_backoff(mut self, backoff: Duration) -> ThreadedProvider {
        self.backoff = backoff;
        self
    }

    fn kill(&self, why: &str) -> A11yError {
        if let Ok(mut h) = self.health.lock() {
            h.dead.get_or_insert_with(|| why.to_string());
        }
        A11yError::Unavailable(why.to_string())
    }

    /// `Err` while dead or paused; clears a pause that is over.
    fn check(&self) -> Result<(), A11yError> {
        let mut h = self
            .health
            .lock()
            .map_err(|_| A11yError::Unavailable("provider state poisoned".into()))?;
        if let Some(why) = &h.dead {
            return Err(A11yError::Unavailable(why.clone()));
        }
        if let Some(until) = h.paused_until {
            if Instant::now() < until || self.pending.load(Ordering::SeqCst) > 0 {
                return Err(A11yError::Unavailable(
                    "paused after a slow snapshot".into(),
                ));
            }
            h.paused_until = None;
        }
        Ok(())
    }
}

impl A11yProvider for ThreadedProvider {
    fn snapshot(&self, max_elements: usize) -> Result<ElementTree, A11yError> {
        self.check()?;
        let (reply, rx) = mpsc::sync_channel(1);
        self.pending.fetch_add(1, Ordering::SeqCst);
        if self
            .tx
            .send(Request {
                max_elements,
                reply,
            })
            .is_err()
        {
            self.pending.fetch_sub(1, Ordering::SeqCst);
            return Err(self.kill("backend thread stopped"));
        }
        match rx.recv_timeout(self.timeout) {
            Ok(Err(A11yError::Unavailable(why))) => Err(self.kill(&why)),
            Ok(r) => r,
            Err(RecvTimeoutError::Timeout) => {
                if let Ok(mut h) = self.health.lock() {
                    h.paused_until = Some(Instant::now() + self.backoff);
                }
                Err(A11yError::Timeout)
            }
            Err(RecvTimeoutError::Disconnected) => Err(self.kill("backend thread stopped")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::element;
    use glide_core::Rect;
    use std::time::Instant;

    struct Fixed;
    impl Backend for Fixed {
        fn snapshot(&mut self, max: usize) -> Result<ElementTree, A11yError> {
            let e = element(
                "button",
                "OK",
                Rect {
                    x: 0,
                    y: 0,
                    w: 1,
                    h: 1,
                },
                &[0],
            );
            Ok(ElementTree {
                app: "x".into(),
                elements: vec![e; max.min(3)],
                truncated: false,
            })
        }
    }

    struct Slow;
    impl Backend for Slow {
        fn snapshot(&mut self, _max: usize) -> Result<ElementTree, A11yError> {
            std::thread::sleep(Duration::from_millis(500));
            Ok(ElementTree::default())
        }
    }

    struct Flaky(u32);
    impl Backend for Flaky {
        fn snapshot(&mut self, _max: usize) -> Result<ElementTree, A11yError> {
            self.0 += 1;
            if self.0 == 1 {
                Err(A11yError::Backend("no active window".into()))
            } else {
                Ok(ElementTree::default())
            }
        }
    }

    #[test]
    fn passes_trees_through() {
        let p = ThreadedProvider::spawn("t", Duration::from_secs(5), || Ok(Fixed));
        assert_eq!(p.snapshot(2).unwrap().elements.len(), 2);
        assert_eq!(p.snapshot(10).unwrap().elements.len(), 3);
    }

    #[test]
    fn init_failure_is_unavailable_every_time() {
        let p = ThreadedProvider::spawn("t", Duration::from_secs(5), || {
            Err::<Fixed, _>(A11yError::Unavailable("no a11y bus".into()))
        });
        for _ in 0..2 {
            match p.snapshot(10) {
                Err(A11yError::Unavailable(m)) => assert!(m.contains("no a11y bus"), "{m}"),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn transient_backend_errors_do_not_disable() {
        let p = ThreadedProvider::spawn("t", Duration::from_secs(5), || Ok(Flaky(0)));
        assert!(matches!(p.snapshot(10), Err(A11yError::Backend(_))));
        assert!(p.snapshot(10).is_ok());
    }

    #[test]
    fn timeout_pauses_the_provider() {
        let p = ThreadedProvider::spawn("t", Duration::from_millis(50), || Ok(Slow));
        assert_eq!(p.snapshot(10), Err(A11yError::Timeout));
        let start = Instant::now();
        assert!(matches!(p.snapshot(10), Err(A11yError::Unavailable(_))));
        assert!(start.elapsed() < Duration::from_millis(50));
    }

    /// Slow (300 ms) on its first snapshot only.
    struct SlowOnce(u32);
    impl Backend for SlowOnce {
        fn snapshot(&mut self, _max: usize) -> Result<ElementTree, A11yError> {
            self.0 += 1;
            if self.0 == 1 {
                std::thread::sleep(Duration::from_millis(300));
            }
            Ok(ElementTree::default())
        }
    }

    #[test]
    fn re_enables_after_backoff_once_the_slow_request_is_done() {
        let p = ThreadedProvider::spawn("t", Duration::from_millis(50), || Ok(SlowOnce(0)))
            .with_backoff(Duration::from_millis(100));
        assert_eq!(p.snapshot(10), Err(A11yError::Timeout));
        // Backoff over (t≈150 ms) but the slow request is still running: still paused,
        // and no second request is queued behind it.
        std::thread::sleep(Duration::from_millis(100));
        assert!(matches!(p.snapshot(10), Err(A11yError::Unavailable(_))));
        // t≈450 ms: request finished and backoff over: works again.
        std::thread::sleep(Duration::from_millis(300));
        assert!(p.snapshot(10).is_ok());
        assert!(p.snapshot(10).is_ok());
    }

    #[test]
    fn stays_paused_during_backoff() {
        let p = ThreadedProvider::spawn("t", Duration::from_millis(50), || Ok(SlowOnce(0)))
            .with_backoff(Duration::from_secs(60));
        assert_eq!(p.snapshot(10), Err(A11yError::Timeout));
        std::thread::sleep(Duration::from_millis(400));
        assert!(matches!(p.snapshot(10), Err(A11yError::Unavailable(_))));
    }
}
