//! Isolated solver supervisor (ADR-0002, CL-NFR-01, CL-NFR-13). Every query runs in a fresh
//! child process with a wall-clock timeout, an output cap, Z3's own memory cap and, on Unix, OS
//! resource limits (address space and CPU time) as a hard backstop. A running query is killed
//! when the caller cancels. Any malformed, truncated or mislabelled answer is UNKNOWN, never
//! SAT/UNSAT.
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const MAX_OUTPUT: usize = 4 * 1024 * 1024;

/// Address space granted to the solver process on top of the profile's memory cap, so Z3's own
/// (soft) limit triggers first and reports a typed failure; the OS limit is the backstop.
pub const MEMORY_HEADROOM_MB: u64 = 512;
/// The Python runner loads an interpreter and libz3: more address space before Z3 allocates.
pub const PYTHON_MEMORY_HEADROOM_MB: u64 = 1024;

/// The OS limits applied to one solver child: (address space in bytes, CPU seconds).
pub fn os_limits(backend: &Backend, timeout_ms: u64, memory_mb: u64) -> (u64, u64) {
    let headroom = match backend {
        Backend::Binary(_) => MEMORY_HEADROOM_MB,
        Backend::Python { .. } => PYTHON_MEMORY_HEADROOM_MB,
    };
    let bytes = memory_mb
        .saturating_add(headroom)
        .saturating_mul(1024 * 1024);
    let cpu = timeout_ms.div_ceil(1000).saturating_add(5);
    (bytes, cpu)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SolverInfo {
    pub name: String,
    pub version: String,
    pub mode: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Sat(Vec<Sexp>),
    Unsat,
    Unknown(String),
}

#[derive(Clone, Debug)]
pub enum Backend {
    /// A native `z3` executable.
    Binary(String),
    /// `python z3_runner.py` (pip `z3-solver` wheel without an executable).
    Python { python: String, runner: String },
}

#[derive(Clone, Debug)]
pub struct Solver {
    pub backend: Backend,
    pub info: SolverInfo,
}

impl Solver {
    /// Resolve the solver from `CONTRACTLENS_SOLVER` (`z3`, a path to a z3 binary, or
    /// `python:<runner.py>`; `CONTRACTLENS_PYTHON` selects the interpreter).
    pub fn from_env() -> Result<Solver, String> {
        let spec = std::env::var("CONTRACTLENS_SOLVER").unwrap_or_else(|_| "z3".into());
        let backend = match spec.strip_prefix("python:") {
            Some(r) => Backend::Python {
                python: std::env::var("CONTRACTLENS_PYTHON").unwrap_or_else(|_| "python3".into()),
                runner: r.to_string(),
            },
            None => Backend::Binary(spec),
        };
        Solver::new(backend)
    }

    pub fn new(backend: Backend) -> Result<Solver, String> {
        let out = match &backend {
            Backend::Binary(b) => Command::new(b).arg("--version").output(),
            Backend::Python { python, runner } => {
                Command::new(python).arg(runner).arg("--version").output()
            }
        }
        .map_err(|e| format!("solver not available: {e}"))?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !out.status.success() || text.is_empty() {
            return Err(format!(
                "solver not available: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        // "Z3 version 4.13.3 - 64 bit" or "4.13.3"
        let version = text
            .split_whitespace()
            .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()))
            .unwrap_or(&text)
            .to_string();
        let mode = match backend {
            Backend::Binary(_) => "binary",
            Backend::Python { .. } => "python-runner",
        };
        Ok(Solver {
            info: SolverInfo {
                name: "z3".into(),
                version,
                mode: mode.into(),
            },
            backend,
        })
    }

    /// Run an SMT-LIB2 script that ends with `(check-sat)` and, when satisfiable,
    /// `(get-value (...))` for `terms`.
    pub fn check(
        &self,
        assertions: &str,
        terms: &[String],
        timeout_ms: u64,
        memory_mb: u64,
        minimize: Option<&str>,
    ) -> Answer {
        self.check_with(assertions, terms, timeout_ms, memory_mb, minimize, None)
    }

    /// As [`check`](Self::check); a set `cancel` flag kills the running solver process and the
    /// answer is UNKNOWN (`cancelled`).
    pub fn check_with(
        &self,
        assertions: &str,
        terms: &[String],
        timeout_ms: u64,
        memory_mb: u64,
        minimize: Option<&str>,
        cancel: Option<&AtomicBool>,
    ) -> Answer {
        let mut script = String::new();
        script.push_str("(set-option :produce-models true)\n");
        script.push_str(&format!("(set-option :timeout {timeout_ms})\n"));
        script.push_str("(set-logic ALL)\n");
        script.push_str(assertions);
        if let Some(obj) = minimize {
            script.push_str(&format!("(minimize {obj})\n"));
        }
        script.push_str("(check-sat)\n");
        if !terms.is_empty() {
            script.push_str(&format!("(get-value ({}))\n", terms.join(" ")));
        }
        script.push_str("(exit)\n");
        let wall = Duration::from_millis(timeout_ms + 5_000);
        let out = match self.run(&script, timeout_ms, memory_mb, wall, cancel) {
            Ok(o) => o,
            Err(e) => return Answer::Unknown(e),
        };
        parse_answer(&out, terms)
    }

    fn run(
        &self,
        script: &str,
        timeout_ms: u64,
        memory_mb: u64,
        wall: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<String, String> {
        let mut cmd = match &self.backend {
            Backend::Binary(b) => {
                let mut c = Command::new(b);
                c.arg("-in")
                    .arg("-smt2")
                    .arg(format!("-T:{}", timeout_ms.div_ceil(1000) + 2))
                    .arg(format!("-memory:{memory_mb}"));
                c
            }
            Backend::Python { python, runner } => {
                let mut c = Command::new(python);
                c.arg(runner)
                    .arg("--timeout-ms")
                    .arg(timeout_ms.to_string())
                    .arg("--memory-mb")
                    .arg(memory_mb.to_string());
                c
            }
        };
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // The solver never needs the environment of the caller (no tokens, no network).
        cmd.env_clear();
        if let Ok(p) = std::env::var("PATH") {
            cmd.env("PATH", p);
        }
        for k in [
            "SYSTEMROOT",
            "PYTHONHOME",
            "PYTHONPATH",
            "VIRTUAL_ENV",
            "LD_LIBRARY_PATH",
        ] {
            if let Ok(v) = std::env::var(k) {
                cmd.env(k, v);
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let (bytes, cpu) = os_limits(&self.backend, timeout_ms, memory_mb);
            // SAFETY: only async-signal-safe calls (setrlimit) run between fork and exec.
            unsafe {
                cmd.pre_exec(move || {
                    let set = |res, soft: u64, hard: u64| {
                        let lim = libc::rlimit {
                            rlim_cur: soft as libc::rlim_t,
                            rlim_max: hard as libc::rlim_t,
                        };
                        if libc::setrlimit(res, &lim) != 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                        Ok(())
                    };
                    // macOS refuses RLIMIT_AS with EINVAL and does not enforce it; there the
                    // memory ceiling passed to the solver itself (-memory / --memory-mb) applies.
                    #[cfg(not(target_os = "macos"))]
                    set(libc::RLIMIT_AS, bytes, bytes)?;
                    #[cfg(target_os = "macos")]
                    let _ = bytes;
                    set(libc::RLIMIT_CPU, cpu, cpu.saturating_add(5))?;
                    Ok(())
                });
            }
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("cannot start solver: {e}"))?;
        let mut stdin = child.stdin.take().ok_or("no stdin")?;
        let script = script.to_string();
        let writer = std::thread::spawn(move || {
            let _ = stdin.write_all(script.as_bytes());
        });
        let mut stdout = child.stdout.take().ok_or("no stdout")?;
        let reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 8192];
            loop {
                match stdout.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.len() > MAX_OUTPUT {
                            return Err("solver output exceeds cap".to_string());
                        }
                    }
                }
            }
            Ok(buf)
        });
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) => {
                    if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err("verification was cancelled (solver process killed)".into());
                    }
                    if start.elapsed() > wall {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err("solver wall-clock timeout".into());
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => return Err(format!("solver wait failed: {e}")),
            }
        };
        let _ = writer.join();
        let buf = reader.join().map_err(|_| "reader panicked".to_string())??;
        let out = String::from_utf8(buf).map_err(|_| "solver output is not UTF-8".to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            // Whatever a killed or crashed solver printed before dying is not an answer.
            if let Some(sig) = status.signal() {
                return Err(format!(
                    "solver process terminated by signal {sig} (memory or CPU limit, or a crash)"
                ));
            }
        }
        #[cfg(not(unix))]
        let _ = status;
        Ok(out)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Sexp {
    Atom(String),
    List(Vec<Sexp>),
}

impl Sexp {
    pub fn as_int(&self) -> Option<i128> {
        match self {
            Sexp::Atom(a) => a.parse().ok(),
            Sexp::List(v) if v.len() == 2 && v[0] == Sexp::Atom("-".into()) => {
                v[1].as_int().map(|x| -x)
            }
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Sexp::Atom(a) if a == "true" => Some(true),
            Sexp::Atom(a) if a == "false" => Some(false),
            _ => None,
        }
    }
}

pub fn parse_sexps(s: &str) -> Option<Vec<Sexp>> {
    let mut stack: Vec<Vec<Sexp>> = vec![vec![]];
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '(' => stack.push(vec![]),
            ')' => {
                let l = stack.pop()?;
                stack.last_mut()?.push(Sexp::List(l));
            }
            c if c.is_whitespace() => {}
            '"' => {
                let mut a = String::from("\"");
                for d in chars.by_ref() {
                    a.push(d);
                    if d == '"' {
                        break;
                    }
                }
                stack.last_mut()?.push(Sexp::Atom(a));
            }
            _ => {
                let mut a = String::from(c);
                while let Some(&d) = chars.peek() {
                    if d == '(' || d == ')' || d.is_whitespace() {
                        break;
                    }
                    a.push(d);
                    chars.next();
                }
                stack.last_mut()?.push(Sexp::Atom(a));
            }
        }
    }
    if stack.len() != 1 {
        return None;
    }
    stack.pop()
}

/// Parse the solver's answer. A model must answer exactly the requested `terms`, in order and
/// by name: a model of another arity or for other terms is malformed (UNKNOWN).
fn parse_answer(out: &str, terms: &[String]) -> Answer {
    let mut lines = out.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.next().unwrap_or("");
    match first {
        // Only the failed `get-value` (no model after `unsat`) may follow.
        "unsat" => match lines.next() {
            Some(l) if !l.starts_with("(error") => {
                Answer::Unknown("malformed answer: output after `unsat`".into())
            }
            _ => Answer::Unsat,
        },
        "sat" => {
            if terms.is_empty() {
                return Answer::Sat(vec![]);
            }
            let rest: String = lines.collect::<Vec<_>>().join("\n");
            let Some(items) = parse_sexps(&rest) else {
                return Answer::Unknown("malformed model".into());
            };
            let mut items = items.into_iter();
            let Some(Sexp::List(pairs)) = items.next() else {
                return Answer::Unknown("missing model".into());
            };
            if items.next().is_some() {
                return Answer::Unknown("malformed model: output after the model".into());
            }
            if pairs.len() != terms.len() {
                return Answer::Unknown("incomplete model".into());
            }
            let mut vals = vec![];
            for (p, term) in pairs.into_iter().zip(terms) {
                match p {
                    Sexp::List(mut v) if v.len() == 2 => {
                        let val = v.pop().expect("pair");
                        let name = v.pop().expect("pair");
                        let want = parse_sexps(term).and_then(|t| t.into_iter().next());
                        if want.as_ref() != Some(&name) {
                            return Answer::Unknown(
                                "malformed model: an entry does not name the requested term".into(),
                            );
                        }
                        vals.push(val);
                    }
                    _ => return Answer::Unknown("malformed model entry".into()),
                }
            }
            Answer::Sat(vals)
        }
        "unknown" => Answer::Unknown(
            "solver returned unknown (timeout, resource limit or incompleteness)".into(),
        ),
        "timeout" => Answer::Unknown("solver timeout".into()),
        other if other.starts_with("(error") => Answer::Unknown(format!(
            "solver error: {}",
            other.chars().take(300).collect::<String>()
        )),
        _ => Answer::Unknown("no answer from solver".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn t(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_answers() {
        assert_eq!(
            parse_answer(
                "unsat\n(error \"model is not available\")",
                &t(&["v0", "v1"])
            ),
            Answer::Unsat
        );
        let terms = t(&["v0", "v1", "(slen v2)"]);
        let a = parse_answer("sat\n((v0 5)\n (v1 (- 3))\n ((slen v2) 4))", &terms);
        let Answer::Sat(v) = a else { panic!() };
        assert_eq!(v[1].as_int(), Some(-3));
        assert_eq!(v[2].as_int(), Some(4));
        assert!(matches!(
            parse_answer("sat\n((v0", &t(&["v0"])),
            Answer::Unknown(_)
        ));
        assert!(matches!(parse_answer("", &[]), Answer::Unknown(_)));
    }

    /// CL-NFR-06: a model that answers other terms than the requested ones (or in another
    /// order) is malformed, never decoded positionally.
    #[test]
    fn model_entries_must_name_the_requested_terms() {
        let terms = t(&["v0", "v1"]);
        assert!(matches!(
            parse_answer("sat\n((v1 5) (v0 6))", &terms),
            Answer::Unknown(_)
        ));
        assert!(matches!(
            parse_answer("sat\n((v0 5) (v7 6))", &terms),
            Answer::Unknown(_)
        ));
        assert!(matches!(
            parse_answer("sat\n((v0 5))", &terms),
            Answer::Unknown(_)
        ));
        assert!(matches!(
            parse_answer("sat\n((v0 5) (v1 6))", &terms),
            Answer::Sat(_)
        ));
    }

    #[test]
    fn os_limits_add_headroom_above_the_profile() {
        let (bytes, cpu) = os_limits(&Backend::Binary("z3".into()), 60_000, 1024);
        assert_eq!(bytes, (1024 + MEMORY_HEADROOM_MB) * 1024 * 1024);
        assert_eq!(cpu, 65);
        let py = Backend::Python {
            python: "python3".into(),
            runner: "r.py".into(),
        };
        assert_eq!(
            os_limits(&py, 1, 1).0,
            (1 + PYTHON_MEMORY_HEADROOM_MB) * 1024 * 1024
        );
    }
}
