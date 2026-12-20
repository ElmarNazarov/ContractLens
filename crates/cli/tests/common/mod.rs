//! Helpers shared by the CLI integration tests: run the binary, copy an example project.
#![allow(dead_code)]
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_contractlens")
}

/// Run `contractlens <args>` in `dir`; returns the exit code and stdout+stderr.
pub fn cl(dir: &Path, args: &[&str]) -> (i32, String) {
    cl_env(dir, args, &[])
}

pub fn cl_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (i32, String) {
    let mut c = Command::new(bin());
    c.args(args).current_dir(dir);
    for (k, v) in env {
        c.env(k, v);
    }
    let o = c.output().expect("run contractlens");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    (o.status.code().unwrap_or(-1), text)
}

/// stdout only, parsed as JSON.
pub fn cl_json(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (i32, serde_json::Value) {
    let mut c = Command::new(bin());
    c.arg("--json").args(args).current_dir(dir);
    for (k, v) in env {
        c.env(k, v);
    }
    let o = c.output().expect("run contractlens");
    let v = serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
        panic!(
            "not JSON ({e}): {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    });
    (o.status.code().unwrap_or(-1), v)
}

pub fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let to = dst.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to);
        } else {
            std::fs::copy(e.path(), to).unwrap();
        }
    }
}

pub fn repo() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

/// A fresh copy of `examples/<name>` (without a result store) in a unique temp directory.
pub fn example(name: &str, tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "cl-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&repo().join("examples").join(name), &dir);
    let _ = std::fs::remove_dir_all(dir.join(".contractlens"));
    dir
}

/// True when the configured SMT solver runs (tests that need proofs skip otherwise).
pub fn have_solver() -> bool {
    let ok = contractlens_verify::Solver::from_env().is_ok();
    if !ok {
        eprintln!("skipping: no SMT solver (set CONTRACTLENS_SOLVER=z3)");
    }
    ok
}

/// True when the WASM runtime module is available (compile/generate need it).
pub fn have_runtime() -> bool {
    let ok = contractlens_compile::runtime::locate().is_ok();
    if !ok {
        eprintln!("skipping: WASM runtime not built (set CONTRACTLENS_RUNTIME_WASM)");
    }
    ok
}

/// Number of stored results in a project directory.
pub fn stored_results(dir: &Path) -> usize {
    std::fs::read_dir(dir.join(".contractlens/results"))
        .map(|d| d.count())
        .unwrap_or(0)
}
