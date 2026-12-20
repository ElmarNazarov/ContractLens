//! Isolated solver supervisor (ADR-0002, CL-NFR-03/CL-SEC). Every query runs in a fresh
//! child process with a wall-clock timeout, an output cap and a memory cap. Any malformed or
//! truncated answer is UNKNOWN, never SAT/UNSAT.
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MAX_OUTPUT: usize = 4 * 1024 * 1024;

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
        let out = match self.run(&script, timeout_ms, memory_mb, wall) {
            Ok(o) => o,
            Err(e) => return Answer::Unknown(e),
        };
        parse_answer(&out, terms.len())
    }

    fn run(
        &self,
        script: &str,
        timeout_ms: u64,
        memory_mb: u64,
        wall: Duration,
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
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => {
                    if start.elapsed() > wall {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err("solver wall-clock timeout".into());
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => return Err(format!("solver wait failed: {e}")),
            }
        }
        let _ = writer.join();
        let buf = reader.join().map_err(|_| "reader panicked".to_string())??;
        String::from_utf8(buf).map_err(|_| "solver output is not UTF-8".into())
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

fn parse_answer(out: &str, nterms: usize) -> Answer {
    let mut lines = out.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.next().unwrap_or("");
    match first {
        "unsat" => Answer::Unsat,
        "sat" => {
            if nterms == 0 {
                return Answer::Sat(vec![]);
            }
            let rest: String = lines.collect::<Vec<_>>().join("\n");
            let Some(items) = parse_sexps(&rest) else {
                return Answer::Unknown("malformed model".into());
            };
            let Some(Sexp::List(pairs)) = items.into_iter().next() else {
                return Answer::Unknown("missing model".into());
            };
            if pairs.len() != nterms {
                return Answer::Unknown("incomplete model".into());
            }
            let mut vals = vec![];
            for p in pairs {
                match p {
                    Sexp::List(mut v) if v.len() == 2 => vals.push(v.pop().expect("pair")),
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
    #[test]
    fn parses_answers() {
        assert_eq!(
            parse_answer("unsat\n(error \"model is not available\")", 2),
            Answer::Unsat
        );
        let a = parse_answer("sat\n((v0 5)\n (v1 (- 3))\n ((slen v2) 4))", 3);
        let Answer::Sat(v) = a else { panic!() };
        assert_eq!(v[1].as_int(), Some(-3));
        assert_eq!(v[2].as_int(), Some(4));
        assert!(matches!(parse_answer("sat\n((v0", 1), Answer::Unknown(_)));
        assert!(matches!(parse_answer("", 0), Answer::Unknown(_)));
    }
}
