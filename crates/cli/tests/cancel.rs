//! CL-FR-31 (§17.1 "cancellation separate documented signal/128+ convention"): SIGINT and
//! SIGTERM cancel a running verification with exit 130 / 143, store no result and leave no
//! solver process behind (Linux: the solver children are killed through /proc; elsewhere they
//! are bounded by their own timeout).
#![cfg(target_os = "linux")]
mod common;
use common::*;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A solver that answers `--version` like the pinned Z3 and then hangs on every query,
/// recording its pid.
fn slow_solver(dir: &std::path::Path) -> std::path::PathBuf {
    let f = dir.join("slow-z3");
    std::fs::write(
        &f,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'Z3 version 4.13.3 - 64 bit'; exit 0; fi\necho $$ > {}\nexec sleep 120\n",
            dir.join("solver.pid").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
    f
}

fn alive(pid: i32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        // A zombie is gone for our purposes (it only waits to be reaped).
        Ok(s) => !s.contains(") Z "),
        Err(_) => false,
    }
}

fn cancel_with(sig: i32, want: i32, tag: &str) {
    let dir = example("status-collision", tag);
    let solver = slow_solver(&dir);
    let mut child = Command::new(bin())
        .args(["verify", "mappings/order-to-invoice.yaml", "--samples", "0"])
        .current_dir(&dir)
        .env("CONTRACTLENS_SOLVER", &solver)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pidfile = dir.join("solver.pid");
    let t0 = Instant::now();
    while !pidfile.exists() {
        assert!(
            t0.elapsed() < Duration::from_secs(30),
            "solver never started"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(100));
    let solver_pid: i32 = std::fs::read_to_string(&pidfile)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(alive(solver_pid));
    unsafe {
        libc::kill(child.id() as i32, sig);
    }
    let t1 = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        assert!(
            t1.elapsed() < Duration::from_secs(20),
            "contractlens did not stop after the signal"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let out = child.wait_with_output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(status.code(), Some(want), "{text}");
    assert!(text.contains("cancel"), "{text}");
    assert_eq!(stored_results(&dir), 0, "a cancelled run stored a result");
    let t2 = Instant::now();
    while alive(solver_pid) && t2.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !alive(solver_pid),
        "solver process {solver_pid} left running"
    );
}

#[test]
fn sigint_cancels_verification_with_exit_130() {
    cancel_with(libc::SIGINT, 130, "cancel-int");
}

#[test]
fn sigterm_cancels_verification_with_exit_143() {
    cancel_with(libc::SIGTERM, 143, "cancel-term");
}
