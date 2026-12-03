//! Ordering of the work done when the application shuts down.
//!
//! Closing the SSH `ControlMaster` sockets and taking RustConn's keys out of the
//! agent both talk to things outside the process that can hang (each is bounded
//! per socket or per key, not as a whole). Neither touches application state,
//! so they run on their own threads while the persistence flush runs on the
//! calling (GTK) thread, which owns that state. A hung step can therefore
//! neither delay nor cancel the flush; the caller only waits for the two steps
//! afterwards, up to a shared budget, and then leaves them behind: the process
//! is exiting.

use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

/// How long [`run`] waits, in total, for the two background steps once the
/// flush is done. A socket step with many hung masters needs 3 s per batch of 10.
pub(crate) const STEP_BUDGET: Duration = Duration::from_secs(10);

/// How a background step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepEnd {
    Done,
    /// Still running when the budget ran out; left behind.
    TimedOut,
    /// The step panicked, or its thread could not be started.
    Panicked,
}

/// How the two background steps ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Outcome {
    pub sockets: StepEnd,
    pub keys: StepEnd,
}

impl Outcome {
    /// A shutdown is clean when no step panicked. A step that is merely slow
    /// is not a crash.
    pub(crate) fn is_clean(self) -> bool {
        self.sockets != StepEnd::Panicked && self.keys != StepEnd::Panicked
    }
}

fn spawn_step(name: &str, step: impl FnOnce() + Send + 'static) -> Receiver<StepEnd> {
    let (tx, rx) = mpsc::channel();
    let tx_thread = tx.clone();
    let started = thread::Builder::new().name(name.into()).spawn(move || {
        let end = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(step)) {
            Ok(()) => StepEnd::Done,
            Err(_) => StepEnd::Panicked,
        };
        let _ = tx_thread.send(end);
    });
    if started.is_err() {
        let _ = tx.send(StepEnd::Panicked);
    }
    rx
}

fn wait(rx: &Receiver<StepEnd>, deadline: Instant) -> StepEnd {
    let left = deadline.saturating_duration_since(Instant::now());
    rx.recv_timeout(left).unwrap_or(StepEnd::TimedOut)
}

/// Runs the shutdown steps. `sockets` and `keys` start first on their own
/// threads; `flush` runs on this thread at once, whatever they do; then both
/// are awaited up to `budget`. `finish` runs last, and only when no step
/// panicked.
pub(crate) fn run(
    sockets: impl FnOnce() + Send + 'static,
    keys: impl FnOnce() + Send + 'static,
    flush: impl FnOnce(),
    finish: impl FnOnce(),
    budget: Duration,
) -> Outcome {
    let deadline = Instant::now() + budget;
    let sockets_rx = spawn_step("shutdown-sockets", sockets);
    let keys_rx = spawn_step("shutdown-keys", keys);
    flush();
    // One shared deadline, so the two waits cannot add up to twice the budget;
    // a step that finished meanwhile is still read at zero time left.
    let outcome = Outcome {
        sockets: wait(&sockets_rx, deadline),
        keys: wait(&keys_rx, deadline),
    };
    if outcome.is_clean() {
        finish();
    }
    outcome
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    type Log = Arc<Mutex<Vec<&'static str>>>;

    fn log() -> Log {
        Arc::default()
    }

    fn note(log: &Log, what: &'static str) {
        log.lock().unwrap().push(what);
    }

    #[test]
    fn flush_and_finish_run_after_quick_steps() {
        let seen_log = log();
        let (s_log, k_log, f_log, e_log) = (
            seen_log.clone(),
            seen_log.clone(),
            seen_log.clone(),
            seen_log.clone(),
        );
        let out = run(
            move || note(&s_log, "sockets"),
            move || note(&k_log, "keys"),
            move || note(&f_log, "flush"),
            move || note(&e_log, "finish"),
            Duration::from_secs(5),
        );
        assert_eq!(out.sockets, StepEnd::Done);
        assert_eq!(out.keys, StepEnd::Done);
        let seen = seen_log.lock().unwrap().clone();
        assert_eq!(seen.last(), Some(&"finish"));
        assert_eq!(seen.len(), 4);
        assert!(seen.contains(&"flush"));
    }

    #[test]
    fn a_hung_step_does_not_stop_the_flush() {
        let l = log();
        let (a, c, d) = (l.clone(), l.clone(), l.clone());
        let started = Instant::now();
        let out = run(
            || thread::sleep(Duration::from_secs(30)),
            move || note(&a, "keys"),
            move || note(&c, "flush"),
            move || note(&d, "finish"),
            Duration::from_millis(300),
        );
        assert_eq!(out.sockets, StepEnd::TimedOut);
        assert_eq!(out.keys, StepEnd::Done);
        // Bounded by the budget, not by the hung step.
        assert!(started.elapsed() < Duration::from_secs(5));
        let seen = l.lock().unwrap().clone();
        assert!(seen.contains(&"flush"));
        assert_eq!(seen.last(), Some(&"finish"));
    }

    #[test]
    fn both_steps_hung_still_flush_once_and_wait_one_budget() {
        let l = log();
        let (c, d) = (l.clone(), l.clone());
        let started = Instant::now();
        let out = run(
            || thread::sleep(Duration::from_secs(30)),
            || thread::sleep(Duration::from_secs(30)),
            move || note(&c, "flush"),
            move || note(&d, "finish"),
            Duration::from_millis(400),
        );
        assert_eq!(out.sockets, StepEnd::TimedOut);
        assert_eq!(out.keys, StepEnd::TimedOut);
        assert!(started.elapsed() < Duration::from_millis(1500));
        assert_eq!(*l.lock().unwrap(), vec!["flush", "finish"]);
    }

    #[test]
    fn a_slow_flush_is_not_cut_short_by_a_step_timeout() {
        let l = log();
        let (c, d) = (l.clone(), l.clone());
        let out = run(
            || thread::sleep(Duration::from_secs(30)),
            || {},
            move || {
                thread::sleep(Duration::from_millis(500));
                note(&c, "flush");
            },
            move || note(&d, "finish"),
            Duration::from_millis(100),
        );
        assert_eq!(out.sockets, StepEnd::TimedOut);
        assert_eq!(*l.lock().unwrap(), vec!["flush", "finish"]);
    }

    #[test]
    fn a_panicking_step_skips_finish_but_not_the_flush() {
        let l = log();
        let (c, d) = (l.clone(), l.clone());
        let out = run(
            || panic!("simulated step panic"),
            || {},
            move || note(&c, "flush"),
            move || note(&d, "finish"),
            Duration::from_secs(5),
        );
        assert_eq!(out.sockets, StepEnd::Panicked);
        assert!(!out.is_clean());
        assert_eq!(*l.lock().unwrap(), vec!["flush"]);
    }

    /// Measurement, not a gate: a real hung `ControlMaster` socket and a silent
    /// agent, quit time sequential (the old order) versus [`run`]. Needs
    /// `XDG_RUNTIME_DIR` pointing at an empty private directory, which the
    /// real `close_all_control_sockets` scans:
    /// `XDG_RUNTIME_DIR=/tmp/rcq cargo test -p rustconn shutdown::tests::hung -- --ignored --nocapture`
    #[cfg(unix)]
    #[test]
    #[ignore = "measurement; needs XDG_RUNTIME_DIR set to an empty private directory"]
    #[expect(
        clippy::print_stdout,
        reason = "a measurement: the timings are its output, read with --nocapture"
    )]
    fn hung_socket_and_silent_agent_quit_time() {
        use std::io::Read as _;
        use std::os::unix::net::{UnixListener, UnixStream};

        let dir = std::path::PathBuf::from(std::env::var("XDG_RUNTIME_DIR").unwrap());
        let mut held: Vec<UnixListener> = Vec::new();
        let mut make_hung_socket = |name: &str| {
            let path = dir.join(name);
            let _ = std::fs::remove_file(&path);
            // Listens, never accepts: `ssh -O exit` connects and then waits.
            held.push(UnixListener::bind(&path).unwrap());
        };
        make_hung_socket("rc-hung-22-user");
        let agent_path = dir.join("silent-agent.sock");
        let _ = std::fs::remove_file(&agent_path);
        let agent = UnixListener::bind(&agent_path).unwrap();
        // Same bound as the real agent round trip (3 s read timeout), 1 key.
        let silent_agent = move || {
            let mut s = UnixStream::connect(&agent_path).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let _ = s.read(&mut [0u8; 1]);
        };
        let close_sockets = || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(rustconn_core::close_all_control_sockets());
        };
        let flushed = Arc::new(Mutex::new(None::<Instant>));

        let t = Instant::now();
        close_sockets();
        let after_sockets = t.elapsed();
        silent_agent.clone()();
        let sequential = t.elapsed();
        make_hung_socket("rc-hung-22-user");

        let t = Instant::now();
        let f = flushed.clone();
        let out = run(
            close_sockets,
            silent_agent,
            move || *f.lock().unwrap() = Some(Instant::now()),
            || {},
            STEP_BUDGET,
        );
        let overlapped = t.elapsed();
        let flush_at = flushed.lock().unwrap().unwrap().duration_since(t);
        println!(
            "sockets alone {after_sockets:?}; sequential (old) {sequential:?}; \
             overlapped (new) {overlapped:?}; flush started at {flush_at:?}; {out:?}"
        );
        assert!(flushed.lock().unwrap().is_some());
        // The listeners must outlive the run; they are read here so they do.
        assert!(!held.is_empty());
        drop(agent);
    }
}
