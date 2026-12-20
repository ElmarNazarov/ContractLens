//! What a run was measured on: CPU, memory, container limits, load, tool versions and the build
//! profile, and whether it is the reference machine of spec §5 (8 vCPU, 32 GiB).
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

pub const REFERENCE_VCPUS: f64 = 8.0;
pub const REFERENCE_MEMORY_GIB: f64 = 32.0;
/// `MemTotal` of a 32 GiB machine is lower: firmware and kernel reserve part of it.
const MEMORY_TOLERANCE_GIB: f64 = 2.0;
/// Largest share of CPU time in use right before and after the measurements of a quiet machine.
pub const QUIET_BUSY: f64 = 0.10;
const GIB: f64 = (1u64 << 30) as f64;

fn read(p: &str) -> Option<String> {
    std::fs::read_to_string(p).ok()
}

/// `key: value` line of /proc/cpuinfo or /proc/meminfo.
fn field(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k.trim() == key).then(|| v.trim().to_string())
    })
}

/// CPU quota in cores from a cgroup v2 `cpu.max` ("max 100000" or "900000 100000").
fn cpu_quota(text: &str) -> Option<f64> {
    let mut it = text.split_whitespace();
    let quota: f64 = it.next()?.parse().ok()?;
    let period: f64 = it.next()?.parse().ok()?;
    (period > 0.0).then_some(quota / period)
}

/// The three load averages of /proc/loadavg.
fn load_average(text: &str) -> Option<[f64; 3]> {
    let v: Vec<f64> = text
        .split_whitespace()
        .take(3)
        .map_while(|x| x.parse().ok())
        .collect();
    v.try_into().ok()
}

/// (busy, total) jiffies of the aggregate `cpu` line of /proc/stat.
fn cpu_times(text: &str) -> Option<(u64, u64)> {
    let l = text.lines().find(|l| l.starts_with("cpu "))?;
    // user nice system idle iowait irq softirq steal; guest time is already part of user.
    let v: Vec<u64> = l
        .split_whitespace()
        .skip(1)
        .take(8)
        .map_while(|x| x.parse().ok())
        .collect();
    let total: u64 = v.iter().sum();
    let idle = v.get(3)? + v.get(4).copied().unwrap_or(0);
    Some((total - idle, total))
}

/// Why this is not the reference machine; empty when it is. Container limits count: a run on a
/// larger host limited to 8 CPUs and 32 GiB has the reference resources.
fn reference_mismatch(os: &str, arch: &str, vcpus: f64, memory_gib: f64) -> Vec<String> {
    let mut why = vec![];
    if (os, arch) != ("linux", "x86_64") {
        why.push(format!("{os}/{arch} instead of linux/x86_64"));
    }
    if (vcpus - REFERENCE_VCPUS).abs() > 0.01 {
        why.push(format!("{vcpus} vCPU instead of {REFERENCE_VCPUS}"));
    }
    if (memory_gib - REFERENCE_MEMORY_GIB).abs() > MEMORY_TOLERANCE_GIB {
        why.push(format!(
            "{memory_gib:.1} GiB memory instead of {REFERENCE_MEMORY_GIB}"
        ));
    }
    why
}

/// Load right now: load averages plus the CPU share in use over one second of waiting.
pub fn load() -> Value {
    let times = || read("/proc/stat").as_deref().and_then(cpu_times);
    let a = times();
    std::thread::sleep(Duration::from_secs(1));
    let busy = match (a, times()) {
        (Some((b0, t0)), Some((b1, t1))) if t1 > t0 => {
            Some(b1.saturating_sub(b0) as f64 / (t1 - t0) as f64)
        }
        _ => None,
    };
    json!({"loadAverage": read("/proc/loadavg").as_deref().and_then(load_average),
        "busyCpuShare": busy.map(|b| (b * 1000.0).round() / 1000.0)})
}

fn version(cmd: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(cmd).args(args).output().ok()?;
    if !o.status.success() {
        return None;
    }
    let t = String::from_utf8_lossy(&o.stdout).trim().to_string();
    (!t.is_empty()).then(|| t.lines().next().unwrap_or_default().to_string())
}

/// Version of a package in Cargo.lock.
fn locked(lock: &str, name: &str) -> Option<String> {
    let mut lines = lock.lines();
    lines.find(|l| *l == format!("name = \"{name}\""))?;
    Some(
        lines
            .next()?
            .strip_prefix("version = \"")?
            .trim_end_matches('"')
            .to_string(),
    )
}

/// The code generation settings that decide how fast a binary is. "default" is the compiler's own
/// choice (no flag passed).
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Profile {
    opt_level: String,
    lto: String,
    codegen_units: String,
}

/// The settings cargo really passed to rustc for `krate`, from the output of `cargo build -v`, so
/// that an override counts wherever it came from (environment, cargo configuration, flags). The
/// flag tells whether cargo applies the LTO setting: it drops it for a crate also built as rlib.
fn effective_profile(log: &str, krate: &str) -> Option<(Profile, bool)> {
    let name = format!("--crate-name {krate} ");
    let line = log
        .lines()
        .rfind(|l| l.contains("Running `") && l.contains(&name))?;
    let mut p = Profile {
        opt_level: "0".into(),
        lto: "default".into(),
        codegen_units: "default".into(),
    };
    let mut words = line.trim_end().trim_end_matches('`').split_whitespace();
    while let Some(w) = words.next() {
        // "-C opt-level=3" and "-Copt-level=3"; the last occurrence wins, as in rustc.
        let flag = match w.strip_prefix("-C") {
            Some("") => words.next().unwrap_or_default(),
            Some(f) => f,
            None => continue,
        };
        let (k, v) = flag.split_once('=').unwrap_or((flag, "fat"));
        match k {
            "opt-level" => p.opt_level = v.into(),
            "lto" => p.lto = v.into(),
            "codegen-units" => p.codegen_units = v.into(),
            _ => {}
        }
    }
    Some((p, !line.contains("--crate-type rlib")))
}

/// The settings of a profile in the repository's Cargo.toml; later `sections` override earlier
/// ones (`release`, then a profile that inherits it).
fn declared_profile(manifest: &str, sections: &[&str]) -> Profile {
    let mut p = Profile {
        opt_level: "3".into(),
        lto: "default".into(),
        codegen_units: "default".into(),
    };
    for s in sections {
        let header = format!("[profile.{s}]");
        let body = manifest
            .lines()
            .map(str::trim)
            .skip_while(|l| *l != header)
            .skip(1)
            .take_while(|l| !l.starts_with('['));
        for (k, v) in body.filter_map(|l| l.split_once('=')) {
            let v = v.trim().trim_matches('"').to_string();
            match k.trim() {
                "opt-level" => p.opt_level = v,
                "lto" => {
                    p.lto = match v.as_str() {
                        "true" => "fat".into(),
                        "false" => "default".into(),
                        _ => v,
                    }
                }
                "codegen-units" => p.codegen_units = v,
                _ => {}
            }
        }
    }
    p
}

/// Effective and declared settings of the measured native binary and WASM runtime. `overridden`
/// is false only when both are known and equal.
fn build_profile(log: &str, manifest: &str) -> Value {
    let one = |krate: &str, sections: &[&str]| {
        let mut want = declared_profile(manifest, sections);
        let got = effective_profile(log, krate).map(|(got, lto_applies)| {
            if !lto_applies {
                want.lto = "default".into();
            }
            got
        });
        json!({"overridden": got.as_ref() != Some(&want), "effective": got, "repository": want})
    };
    json!({"release": one("contractlens_perf", &["release"]),
        "wasm": one("contractlens_wasm_runtime", &["release", "wasm"])})
}

/// Machine, tools and build profile. `build_log` is the output of the `cargo build -v` that built
/// this binary and the WASM runtime.
pub fn describe(root: &Path, build_log: &str) -> Value {
    let cpuinfo = read("/proc/cpuinfo").unwrap_or_default();
    let meminfo = read("/proc/meminfo").unwrap_or_default();
    let host_cpus = cpuinfo
        .lines()
        .filter(|l| l.starts_with("processor"))
        .count();
    // Counts CPU affinity and, rounded down, the container quota.
    let available = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
    let quota = read("/sys/fs/cgroup/cpu.max")
        .as_deref()
        .and_then(cpu_quota);
    // A fractional quota stays visible: 8.5 CPUs are not 8.
    let vcpus = match quota {
        Some(q) if q.floor() <= available => q,
        _ => available,
    };
    let total = field(&meminfo, "MemTotal")
        .and_then(|v| v.split_whitespace().next()?.parse::<f64>().ok())
        .map(|kib| kib * 1024.0 / GIB);
    let limit = read("/sys/fs/cgroup/memory.max")
        .and_then(|t| t.trim().parse::<f64>().ok())
        .map(|b| b / GIB);
    let memory = match (total, limit) {
        (Some(t), Some(l)) => t.min(l),
        (t, l) => t.or(l).unwrap_or(0.0),
    };
    let os_name = read("/etc/os-release").and_then(|t| {
        t.lines()
            .find_map(|l| l.strip_prefix("PRETTY_NAME="))
            .map(|v| v.trim_matches('"').to_string())
    });
    let file = |name: &str| std::fs::read_to_string(root.join(name)).unwrap_or_default();
    let why = reference_mismatch(std::env::consts::OS, std::env::consts::ARCH, vcpus, memory);
    json!({
        "cpu": field(&cpuinfo, "model name"), "hostCpus": host_cpus, "vcpus": vcpus,
        "memoryGib": (memory * 10.0).round() / 10.0,
        "hostMemoryGib": total.map(|t| (t * 10.0).round() / 10.0),
        "containerLimits": {"cpus": quota, "memoryGib": limit},
        "os": os_name, "kernel": read("/proc/sys/kernel/osrelease").map(|s| s.trim().to_string()),
        "arch": std::env::consts::ARCH,
        "reference": {"definition": "8 vCPU, 32 GiB, Linux x86_64 (spec §5)", "matches": why.is_empty(), "differences": why},
        "buildProfile": build_profile(build_log, &file("Cargo.toml")),
        "tools": {
            "contractlens": contractlens_core::COMPILER_VERSION, "semantics": contractlens_core::SEMANTICS_VERSION,
            "commit": std::env::var("PERF_COMMIT").ok().filter(|c| !c.is_empty())
                .or_else(|| version("git", &["-C", root.to_str().unwrap_or("."), "rev-parse", "HEAD"])),
            "rustc": version("rustc", &["--version"]), "python": version("python3", &["--version"]),
            "node": version("node", &["--version"]), "solver": version("z3", &["--version"]),
            "wasmtime": locked(&file("Cargo.lock"), "wasmtime"),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_and_cgroup_files_are_parsed() {
        assert_eq!(cpu_quota("900000 100000\n"), Some(9.0));
        assert_eq!(cpu_quota("150000 100000\n"), Some(1.5));
        assert_eq!(cpu_quota("max 100000\n"), None);
        assert_eq!(
            load_average("0.52 1.04 2.00 1/345 6789\n"),
            Some([0.52, 1.04, 2.0])
        );
        assert_eq!(load_average("garbage"), None);
        // user nice system idle iowait irq softirq steal guest guest_nice
        let stat = "cpu  10 0 5 80 5 0 0 0 10 0\ncpu0 1 1 1 1 1 1 1 1 1 1\n";
        assert_eq!(cpu_times(stat), Some((15, 100)));
        assert_eq!(
            field("model name\t: Example CPU\n", "model name").as_deref(),
            Some("Example CPU")
        );
        let lock = "[[package]]\nname = \"wasmtime-x\"\nversion = \"1.0.0\"\n\n[[package]]\nname = \"wasmtime\"\nversion = \"51.0.0\"\n";
        assert_eq!(locked(lock, "wasmtime").as_deref(), Some("51.0.0"));
        assert_eq!(locked(lock, "absent"), None);
    }

    #[test]
    fn only_the_spec_machine_is_the_reference() {
        assert!(reference_mismatch("linux", "x86_64", 8.0, 31.3).is_empty());
        for (os, arch, cpus, mem) in [
            ("linux", "x86_64", 9.0, 32.0),
            ("linux", "x86_64", 8.5, 32.0),
            ("linux", "x86_64", 4.0, 32.0),
            ("linux", "x86_64", 16.0, 32.0),
            ("linux", "x86_64", 8.0, 15.6),
            ("linux", "x86_64", 8.0, 64.0),
            ("linux", "aarch64", 8.0, 32.0),
            ("windows", "x86_64", 8.0, 32.0),
        ] {
            assert_eq!(
                reference_mismatch(os, arch, cpus, mem).len(),
                1,
                "{os} {arch} {cpus} {mem}"
            );
        }
    }

    const MANIFEST: &str = "[profile.release]\nlto = \"thin\"\ncodegen-units = 1\n\n[profile.dev.package.x]\nopt-level = 2\n[profile.wasm]\ninherits = \"release\"\nopt-level = \"s\"\nlto = true\n";
    const NATIVE: &str = "     Running `/usr/bin/rustc --crate-name contractlens_perf --edition=2024 main.rs --crate-type bin -C opt-level=3 -C lto=thin -C codegen-units=1 --out-dir /t`\n";
    const WASM: &str = "     Running `/usr/bin/rustc --crate-name contractlens_wasm_runtime lib.rs --crate-type cdylib --crate-type rlib -C opt-level=s -C panic=abort -C codegen-units=1`\n";

    #[test]
    fn the_effective_profile_is_what_rustc_was_given() {
        let ok = build_profile(&format!("{NATIVE}{WASM}"), MANIFEST);
        assert_eq!(ok["release"]["overridden"], json!(false), "{ok}");
        assert_eq!(ok["wasm"]["overridden"], json!(false), "{ok}");
        assert_eq!(
            ok["wasm"]["effective"],
            json!({"optLevel": "s", "lto": "default", "codegenUnits": "1"})
        );
        // Built as a cdylib only, cargo would apply the declared LTO, and it would be expected.
        let cdylib = WASM.replace("--crate-type rlib ", "");
        for (line, overridden) in [
            (cdylib.clone(), true),
            (cdylib.replace("-C panic", "-C lto -C panic"), false),
        ] {
            let r = build_profile(&line, MANIFEST);
            assert_eq!(r["wasm"]["overridden"], json!(overridden), "{line}");
        }
        for (from, to) in [
            (" -C lto=thin", ""),
            (" -C lto=thin", " -C lto=off"),
            ("codegen-units=1", "codegen-units=16"),
            ("opt-level=3", "opt-level=2"),
            // Extra compiler flags come last and win.
            ("--out-dir", "-Copt-level=1 --out-dir"),
        ] {
            let r = build_profile(&format!("{}{WASM}", NATIVE.replace(from, to)), MANIFEST);
            assert_eq!(r["release"]["overridden"], json!(true), "{to}");
            assert_eq!(r["wasm"]["overridden"], json!(false), "{to}");
        }
        // Without a recorded command line the profile is unknown, not fine.
        let unknown = build_profile("       Fresh contractlens-cli v0.1.0\n", MANIFEST);
        assert_eq!(unknown["release"]["overridden"], json!(true));
        assert_eq!(unknown["release"]["effective"], Value::Null);
    }
}
