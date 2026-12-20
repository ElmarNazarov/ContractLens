//! Cancellation by signal (§17.1: "cancellation separate documented signal/128+ convention").
//!
//! SIGINT (Ctrl-C) and SIGTERM, and on Windows Ctrl-C, Ctrl-Break and console close, set a
//! flag that the verifier checks between obligations. The running solver children are
//! killed (Linux; elsewhere they are bounded by their own timeout and receive the console's
//! Ctrl-C themselves). No partial result is stored, and the process exits 128 + the signal
//! number: 130 for SIGINT/Ctrl-C, 143 for SIGTERM/Ctrl-Break/close. A second signal skips
//! the grace period.
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const SIGINT: i32 = 2;
pub const SIGTERM: i32 = 15;

static SIGNAL: AtomicI32 = AtomicI32::new(0);
static COUNT: AtomicU32 = AtomicU32::new(0);
static FLAG: OnceLock<Arc<AtomicBool>> = OnceLock::new();
static BUSY: AtomicBool = AtomicBool::new(false);
/// Held while a result is written to the store; a forced exit waits for it.
pub static STORE_LOCK: Mutex<()> = Mutex::new(());
/// How long a cancellable operation may take to wind down after the first signal.
const GRACE: Duration = Duration::from_secs(5);

/// The cancellation flag the verifier polls.
pub fn flag() -> Arc<AtomicBool> {
    FLAG.get_or_init(|| Arc::new(AtomicBool::new(false)))
        .clone()
}

/// Exit code for signal `sig` (128 + n).
pub fn exit_code(sig: i32) -> u8 {
    u8::try_from(128 + sig).unwrap_or(128)
}

/// The exit code of a pending cancellation, if a signal arrived.
pub fn requested() -> Option<u8> {
    match SIGNAL.load(Ordering::SeqCst) {
        0 => None,
        s => Some(exit_code(s)),
    }
}

pub fn signal_name(sig: i32) -> &'static str {
    match sig {
        SIGINT => "SIGINT (Ctrl-C)",
        SIGTERM => "SIGTERM",
        _ => "a signal",
    }
}

/// Only atomic stores: safe in a signal handler.
fn raise(sig: i32) {
    let _ = SIGNAL.compare_exchange(0, sig, Ordering::SeqCst, Ordering::SeqCst);
    COUNT.fetch_add(1, Ordering::SeqCst);
    if let Some(f) = FLAG.get() {
        f.store(true, Ordering::SeqCst);
    }
}

/// Marks a cancellable operation (verification) as running: the watchdog gives it the grace
/// period to stop at the next obligation instead of exiting at once.
pub struct Busy;

impl Busy {
    pub fn start() -> Busy {
        BUSY.store(true, Ordering::SeqCst);
        Busy
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
    }
}

/// Install the handlers and start the watchdog thread.
pub fn install() {
    let _ = flag();
    #[cfg(unix)]
    for sig in [SIGINT, SIGTERM] {
        // SAFETY: the action only performs atomic operations, which are async-signal-safe.
        let _ = unsafe { signal_hook_registry::register(sig, move || raise(sig)) };
    }
    #[cfg(windows)]
    win::install();
    std::thread::spawn(watchdog);
}

fn watchdog() {
    loop {
        std::thread::sleep(Duration::from_millis(20));
        let sig = SIGNAL.load(Ordering::SeqCst);
        if sig == 0 {
            continue;
        }
        kill_children();
        let start = Instant::now();
        while BUSY.load(Ordering::SeqCst)
            && COUNT.load(Ordering::SeqCst) < 2
            && start.elapsed() < GRACE
        {
            std::thread::sleep(Duration::from_millis(20));
            kill_children();
        }
        // Never leave a partial result: a write in progress completes first.
        let _guard = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        eprintln!(
            "cancelled by {}: no result stored (exit {})",
            signal_name(sig),
            exit_code(sig)
        );
        std::process::exit(i32::from(exit_code(sig)));
    }
}

/// Kill this process's direct children (the solver processes) on Linux.
fn kill_children() {
    #[cfg(target_os = "linux")]
    if let Ok(tasks) = std::fs::read_dir("/proc/self/task") {
        for t in tasks.flatten() {
            let Ok(list) = std::fs::read_to_string(t.path().join("children")) else {
                continue;
            };
            for pid in list
                .split_whitespace()
                .filter_map(|p| p.parse::<i32>().ok())
            {
                // SAFETY: kill(2) on a pid listed as our own child.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
    }
}

#[cfg(windows)]
mod win {
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler,
    };

    unsafe extern "system" fn handler(ctrl: u32) -> windows_sys::core::BOOL {
        super::raise(if ctrl == CTRL_C_EVENT {
            super::SIGINT
        } else {
            super::SIGTERM
        });
        if ctrl != CTRL_C_EVENT && ctrl != CTRL_BREAK_EVENT {
            // Close, logoff or shutdown: the system ends the process when this returns, so
            // wait here for the watchdog to exit with the documented code.
            std::thread::sleep(super::GRACE);
        }
        1
    }

    pub fn install() {
        // SAFETY: registers a handler with the documented signature.
        unsafe {
            SetConsoleCtrlHandler(Some(handler), 1);
        }
    }
}
