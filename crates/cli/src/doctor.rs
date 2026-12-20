//! `contractlens doctor` (§13, §17.4): versions and architecture, the pinned solver and a
//! solver smoke query under the proof profile's caps, the WASM runtime and a sandbox
//! self-test, memory and disk, the effective proof profile, capabilities, the offline
//! guarantee and store permissions. A failed *required* check (solver, solver smoke, runtime,
//! sandbox, store) makes the command exit 5; the others are warnings.
use crate::project::Project;
use contractlens_compile::{host, runtime};
use contractlens_verify::smt::Profile;
use contractlens_verify::solver::Answer;
use contractlens_verify::{Solver, SolverInfo};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;

/// Solver name and version of reference results (Dockerfiles and CI install exactly this).
pub const PINNED_SOLVER: (&str, &str) = ("z3", "4.13.3");

/// Platforms by support level (§2 Delivery: Linux x86_64 reference, macOS arm64 and Windows
/// toolchain smoke). Anything else is untested.
pub fn support_level(os: &str, arch: &str) -> &'static str {
    match (os, arch) {
        ("linux", "x86_64") => "reference",
        ("macos", "aarch64") | ("windows", "x86_64") => "toolchain smoke",
        _ => "untested",
    }
}

/// Free disk below this at the store directory is a warning.
pub const MIN_FREE_DISK: u64 = 512 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Check {
    pub name: String,
    pub ok: bool,
    pub detail: String,
    /// A failed required check is an infrastructure error (exit 5).
    #[serde(default)]
    pub required: bool,
}

fn check(name: &str, ok: bool, required: bool, detail: impl Into<String>) -> Check {
    Check {
        name: name.into(),
        ok,
        detail: detail.into(),
        required,
    }
}

/// True when every required check passed.
pub fn healthy(checks: &[Check]) -> bool {
    checks.iter().all(|c| c.ok || !c.required)
}

fn mib(b: u64) -> String {
    format!("{} MiB", b / (1024 * 1024))
}

/// Total and available physical memory in bytes, when this platform can tell.
pub fn memory() -> Option<(u64, Option<u64>)> {
    if cfg!(target_os = "linux") {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        let field = |k: &str| {
            text.lines()
                .find(|l| l.starts_with(k))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse::<u64>().ok())
                .map(|kb| kb * 1024)
        };
        return Some((field("MemTotal:")?, field("MemAvailable:")));
    }
    if cfg!(target_os = "macos") {
        let o = Command::new("sysctl")
            .args(["-n", "hw.memsize"])
            .output()
            .ok()?;
        let total = String::from_utf8_lossy(&o.stdout).trim().parse().ok()?;
        return Some((total, None));
    }
    if cfg!(windows) {
        let o = Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$o = Get-CimInstance Win32_OperatingSystem; \"$($o.TotalVisibleMemorySize) $($o.FreePhysicalMemory)\"",
            ])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&o.stdout);
        let mut it = text.split_whitespace().map(|v| v.parse::<u64>().ok());
        let total = it.next()?? * 1024;
        return Some((total, it.next().flatten().map(|kb| kb * 1024)));
    }
    None
}

/// Free bytes on the file system holding `dir`, when this platform can tell.
pub fn free_disk(dir: &Path) -> Option<u64> {
    if cfg!(windows) {
        let p = dir.display().to_string().replace('\'', "''");
        let script = format!(
            "([System.IO.DriveInfo]::new([System.IO.Path]::GetPathRoot([System.IO.Path]::GetFullPath('{p}')))).AvailableFreeSpace"
        );
        let o = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()
            .ok()?;
        return String::from_utf8_lossy(&o.stdout).trim().parse().ok();
    }
    // POSIX `df -P -k`: the second line's fourth column is the available space in KiB.
    let o = Command::new("df")
        .arg("-P")
        .arg("-k")
        .arg(dir)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&o.stdout);
    let kb: u64 = text
        .lines()
        .nth(1)?
        .split_whitespace()
        .nth(3)?
        .parse()
        .ok()?;
    Some(kb * 1024)
}

/// The first Python 3 interpreter found: `python3`, then `python`, then `py -3` (Windows).
pub fn python() -> Option<(String, String)> {
    let mut cands: Vec<Vec<&str>> = vec![vec!["python3"], vec!["python"]];
    if cfg!(windows) {
        cands.push(vec!["py", "-3"]);
    }
    for c in cands {
        if let Ok(o) = Command::new(c[0]).args(&c[1..]).arg("--version").output()
            && o.status.success()
        {
            let v = format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            if v.contains("Python 3") {
                return Some((c.join(" "), v.trim().to_string()));
            }
        }
    }
    None
}

/// A satisfiable and an unsatisfiable query under the profile's per-query caps (at most 10 s):
/// the solver must answer both correctly.
pub fn solver_smoke(s: &Solver, profile: &Profile) -> Result<String, String> {
    let timeout = profile.timeout_ms.clamp(1_000, 10_000);
    let t0 = std::time::Instant::now();
    let sat = s.check(
        "(declare-const x Int)\n(assert (> x 41))\n",
        &["x".to_string()],
        timeout,
        profile.memory_mb,
        None,
    );
    if !matches!(sat, Answer::Sat(_)) {
        return Err(format!("expected sat, got {sat:?}"));
    }
    let unsat = s.check(
        "(declare-const x Int)\n(assert (> x 1))\n(assert (< x 0))\n",
        &[],
        timeout,
        profile.memory_mb,
        None,
    );
    if unsat != Answer::Unsat {
        return Err(format!("expected unsat, got {unsat:?}"));
    }
    Ok(format!(
        "sat and unsat answered in {} ms (timeout {timeout} ms, memory {} MB)",
        t0.elapsed().as_millis(),
        profile.memory_mb
    ))
}

/// Instantiate the runtime import-free under small fuel and memory caps and call `cl_info`.
pub fn sandbox_self_test(rt: &[u8]) -> Result<String, String> {
    let limits = host::Limits {
        fuel: 50_000_000,
        memory_bytes: 32 * 1024 * 1024,
        ..host::Limits::default()
    };
    let a = host::Artifact::load(rt, &limits)?;
    a.info()?;
    Ok(format!(
        "runtime instantiated without imports and answered under fuel {} and memory {}",
        limits.fuel,
        mib(limits.memory_bytes as u64)
    ))
}

/// The local CLI's capabilities (the same lists as the server's `/v1/capabilities`).
pub fn capabilities() -> String {
    "schema formats jsonschema, openapi, graphql, sqlddl, odata, csv, schema-ir; compile targets wasm, python, typescript; \
     certified proof fragment and unsupported constructs: docs/proof-scope.md (unsupported constructs are UNKNOWN)"
        .into()
}

pub fn doctor(project: &Project) -> Vec<Check> {
    doctor_with(project, Solver::from_env())
}

/// [`doctor`] with an explicit solver lookup result (tests).
pub fn doctor_with(project: &Project, solver: Result<Solver, String>) -> Vec<Check> {
    let mut out = vec![];
    out.push(check(
        "compiler",
        true,
        false,
        format!(
            "contractlens {} (compiler {}, semantics {}, IR {})",
            env!("CARGO_PKG_VERSION"),
            contractlens_core::COMPILER_VERSION,
            contractlens_core::SEMANTICS_VERSION,
            contractlens_core::IR_VERSION
        ),
    ));
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let level = support_level(os, arch);
    out.push(check(
        "platform",
        level != "untested",
        false,
        format!("{os}-{arch} ({level} platform)"),
    ));
    let profile = project.profile();
    match &solver {
        Ok(s) => {
            out.push(check(
                "solver",
                true,
                true,
                format!("{} {} via {}", s.info.name, s.info.version, s.info.mode),
            ));
            out.push(solver_version(&s.info));
            out.push(match solver_smoke(s, &profile) {
                Ok(d) => check("solver-smoke", true, true, d),
                Err(e) => check("solver-smoke", false, true, e),
            });
        }
        Err(e) => out.push(check(
            "solver",
            false,
            true,
            format!("{e}; proofs will be UNKNOWN (set CONTRACTLENS_SOLVER)"),
        )),
    }
    // Pin status first: a build that requires the pin refuses to load any other runtime.
    if let Ok(b) = runtime::locate().and_then(|p| std::fs::read(&p).map_err(|e| e.to_string())) {
        let (ok, detail) = runtime::pin_status(&b);
        out.push(check("wasm-runtime-pin", ok, true, detail));
    }
    match runtime::locate().and_then(|p| runtime::load().map(|b| (p, b))) {
        Ok((p, rt)) => {
            out.push(check(
                "wasm-runtime",
                true,
                true,
                format!(
                    "{} ({})",
                    p.display(),
                    contractlens_core::digest::sha256(&rt)
                ),
            ));
            out.push(match sandbox_self_test(&rt) {
                Ok(d) => check("sandbox", true, true, d),
                Err(e) => check("sandbox", false, true, format!("self-test failed: {e}")),
            });
        }
        Err(e) => out.push(check("wasm-runtime", false, true, e)),
    }
    out.push(match python() {
        Some((cmd, v)) => check("python", true, false, format!("{v} ({cmd})")),
        None => check(
            "python",
            false,
            false,
            "python3/python not found (needed only to use generated python wrappers)",
        ),
    });
    let node = Command::new("node").arg("--version").output();
    out.push(match node {
        Ok(o) if o.status.success() => check(
            "node",
            true,
            false,
            String::from_utf8_lossy(&o.stdout).trim().to_string(),
        ),
        _ => check(
            "node",
            false,
            false,
            "node not found (needed only to use generated node wrappers)",
        ),
    });
    out.push(check(
        "project",
        true,
        false,
        match &project.file {
            Some(f) => format!("{} at {}", f.name, project.root.display()),
            None => format!(
                "no {} (ad hoc mode in {})",
                crate::project::PROJECT_FILE,
                project.root.display()
            ),
        },
    ));
    let mem = memory();
    out.push(profile_check(&profile, mem));
    out.push(match mem {
        Some((total, Some(avail))) => check(
            "memory",
            avail >= profile.memory_mb * 1024 * 1024,
            false,
            format!(
                "{} total, {} available (solver cap {} MB per query)",
                mib(total),
                mib(avail),
                profile.memory_mb
            ),
        ),
        Some((total, None)) => check(
            "memory",
            true,
            false,
            format!("{} total (available memory not measured here)", mib(total)),
        ),
        None => check("memory", true, false, "not measured on this platform"),
    });
    let store = project.store_dir();
    let writable = std::fs::create_dir_all(&store)
        .and_then(|_| std::fs::write(store.join(".probe"), b"ok"))
        .is_ok();
    let _ = std::fs::remove_file(store.join(".probe"));
    out.push(check(
        "store",
        writable,
        true,
        format!(
            "{} ({})",
            store.display(),
            if writable { "writable" } else { "not writable" }
        ),
    ));
    let probe = if store.is_dir() {
        store.clone()
    } else {
        project.root.clone()
    };
    out.push(match free_disk(&probe) {
        Some(b) => check(
            "disk",
            b >= MIN_FREE_DISK,
            false,
            format!(
                "{} free at {} (warning below {})",
                mib(b),
                probe.display(),
                mib(MIN_FREE_DISK)
            ),
        ),
        None => check(
            "disk",
            true,
            false,
            "free space not measured on this platform",
        ),
    });
    out.push(check("capabilities", true, false, capabilities()));
    out.push(check(
        "network",
        true,
        false,
        "not required: the local CLI is offline (doctor, check, plan, verify, test, compile, bundle and drift make no network calls)",
    ));
    out.push(check(
        "model-provider",
        true,
        false,
        "off: the local CLI never calls a model; model-backed suggestions go through the API or MCP `suggest_mapping` with project consent",
    ));
    out
}

/// The configured solver against [`PINNED_SOLVER`]: another version still proves, but its
/// results are not reference-certified (a warning, not a failure).
pub fn solver_version(s: &SolverInfo) -> Check {
    let (name, version) = PINNED_SOLVER;
    if s.name == name && s.version == version {
        check(
            "solver-version",
            true,
            false,
            format!("{name} {version} (pinned reference version)"),
        )
    } else {
        check(
            "solver-version",
            false,
            false,
            format!(
                "solver version mismatch: {} {} differs from the pinned {name} {version}; results are not reference-certified",
                s.name, s.version
            ),
        )
    }
}

/// The effective proof profile, and whether its per-query memory cap fits this machine.
pub fn profile_check(p: &Profile, mem: Option<(u64, Option<u64>)>) -> Check {
    let detail = format!(
        "maxVectorItems {}, timeoutMs {}, memoryMb {}, maxObligations {}, totalBudgetMs {}",
        p.max_vector_items, p.timeout_ms, p.memory_mb, p.max_obligations, p.total_budget_ms
    );
    match mem {
        Some((total, _)) if p.memory_mb * 1024 * 1024 > total => check(
            "profile",
            false,
            false,
            format!(
                "{detail}; memoryMb exceeds this machine's {} of memory",
                mib(total)
            ),
        ),
        _ => check("profile", true, false, detail),
    }
}
