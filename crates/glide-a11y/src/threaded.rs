//! Runs a blocking accessibility backend on its own thread, with a timeout.
use crate::{A11yError, A11yProvider, ElementTree};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::Duration;

/// A backend that lives on one thread (it may hold non-`Send` COM or D-Bus state).
pub trait Backend {
    fn snapshot(&mut self, max_elements: usize) -> Result<ElementTree, A11yError>;
}

type Reply = Result<ElementTree, A11yError>;

struct Request {
    max_elements: usize,
    reply: mpsc::SyncSender<Reply>,
}

/// An [`A11yProvider`] whose backend runs on a dedicated thread.
///
/// A snapshot that takes longer than `timeout` returns [`A11yError::Timeout`]
/// and disables the provider: every later call returns `Unavailable` at once,
/// so a hung backend costs the agent at most one timeout. A backend that fails
/// to start, or a thread that dies, disables it the same way.
pub struct ThreadedProvider {
    tx: Sender<Request>,
    timeout: Duration,
    /// Why the provider was disabled; `None` while it works.
    disabled: Mutex<Option<String>>,
}

impl ThreadedProvider {
    /// Starts the thread; `init` creates the backend on it.
    pub fn spawn<B, F>(name: &str, timeout: Duration, init: F) -> ThreadedProvider
    where
        B: Backend + 'static,
        F: FnOnce() -> Result<B, A11yError> + Send + 'static,
    {
        let (tx, rx) = mpsc::channel::<Request>();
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
                }
            });
        let disabled = match spawned {
            Ok(_) => None,
            Err(e) => Some(format!("could not start thread: {e}")),
        };
        ThreadedProvider {
            tx,
            timeout,
            disabled: Mutex::new(disabled),
        }
    }

    fn disable(&self, why: String) {
        if let Ok(mut d) = self.disabled.lock() {
            d.get_or_insert(why);
        }
    }
}

impl A11yProvider for ThreadedProvider {
    fn snapshot(&self, max_elements: usize) -> Result<ElementTree, A11yError> {
        if let Some(why) = self.disabled.lock().ok().and_then(|d| d.clone()) {
            return Err(A11yError::Unavailable(why));
        }
        let (reply, rx) = mpsc::sync_channel(1);
        if self
            .tx
            .send(Request {
                max_elements,
                reply,
            })
            .is_err()
        {
            self.disable("backend thread stopped".into());
            return Err(A11yError::Unavailable("backend thread stopped".into()));
        }
        match rx.recv_timeout(self.timeout) {
            Ok(Err(A11yError::Unavailable(why))) => {
                self.disable(why.clone());
                Err(A11yError::Unavailable(why))
            }
            Ok(r) => r,
            Err(RecvTimeoutError::Timeout) => {
                self.disable(format!(
                    "a snapshot took longer than {} ms",
                    self.timeout.as_millis()
                ));
                Err(A11yError::Timeout)
            }
            Err(RecvTimeoutError::Disconnected) => {
                self.disable("backend thread stopped".into());
                Err(A11yError::Unavailable("backend thread stopped".into()))
            }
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
    fn timeout_disables_the_provider() {
        let p = ThreadedProvider::spawn("t", Duration::from_millis(50), || Ok(Slow));
        assert_eq!(p.snapshot(10), Err(A11yError::Timeout));
        let start = Instant::now();
        assert!(matches!(p.snapshot(10), Err(A11yError::Unavailable(_))));
        assert!(start.elapsed() < Duration::from_millis(50));
    }
}
