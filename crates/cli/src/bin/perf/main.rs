//! Performance harness for the numeric targets of spec §5 (CL-NFR-07, -10, -11, -15, -21).
//! `scripts/perf.sh` builds everything, runs the parts one after another and calls `report`.
mod fixtures;
mod machine;
mod measure;
mod report;
mod stats;

use serde_json::Value;
use std::path::{Path, PathBuf};

const USAGE: &str = "usage: contractlens-perf machine --build-log FILE --out FILE [--smoke]
       contractlens-perf load --out FILE
       contractlens-perf engine --work DIR [--smoke]
       contractlens-perf report --work DIR --out DIR [--smoke] [--restore-report FILE] [--backup-interval SECONDS]";

struct Args(Vec<String>);

impl Args {
    fn opt(&self, name: &str) -> Option<&str> {
        let i = self.0.iter().position(|a| a == name)?;
        self.0.get(i + 1).map(String::as_str)
    }
    fn path(&self, name: &str) -> Result<PathBuf, String> {
        self.opt(name)
            .map(PathBuf::from)
            .ok_or_else(|| format!("{name} is required\n{USAGE}"))
    }
    fn smoke(&self) -> bool {
        self.0.iter().any(|a| a == "--smoke")
    }
}

fn read(p: &Path) -> Result<String, String> {
    std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))
}

fn load(p: &Path) -> Result<Value, String> {
    serde_json::from_str(&read(p)?).map_err(|e| format!("{}: {e}", p.display()))
}

fn save(p: &Path, v: &Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(v).map_err(|e| e.to_string())? + "\n";
    std::fs::write(p, text).map_err(|e| format!("{}: {e}", p.display()))
}

fn report(args: &Args) -> Result<i32, String> {
    let work = args.path("--work")?;
    let out = args.path("--out")?;
    // A part that did not run is absent; a part that is there but unreadable is an error.
    let part = |name: &str| {
        let p = work.join(name);
        if p.is_file() {
            load(&p)
        } else {
            Ok(Value::Null)
        }
    };
    let seconds = |s: &str| {
        s.parse::<f64>()
            .ok()
            .filter(|x| x.is_finite() && *x >= 0.0)
            .ok_or_else(|| format!("--backup-interval: '{s}' is not a number of seconds"))
    };
    let r = report::evaluate(&report::Parts {
        smoke: args.smoke(),
        machine: part("machine.json")?,
        before: part("load-before.json")?,
        after: part("load-after.json")?,
        engine: part("engine.json")?,
        python: part("python.json")?,
        typescript: part("typescript.json")?,
        api: part("api.json")?,
        restore: args
            .opt("--restore-report")
            .map_or(Ok(Value::Null), |f| load(Path::new(f)))?,
        backup_interval_s: args.opt("--backup-interval").map(seconds).transpose()?,
    })?;
    let md = report::markdown(&r);
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    save(&out.join("results.json"), &r)?;
    std::fs::write(out.join("results.md"), &md).map_err(|e| e.to_string())?;
    println!("{md}");
    Ok(report::exit_code(&r))
}

fn run(args: &Args) -> Result<i32, String> {
    match args.0.first().map(String::as_str) {
        Some("machine") => {
            let m = machine::describe(Path::new("."), &read(&args.path("--build-log")?)?);
            // Fail before the measurements, not after them.
            let overrides = report::profile_overrides(&m);
            if !args.smoke() && !overrides.is_empty() {
                return Err(format!("refusing to measure: {}", overrides.join("; ")));
            }
            save(&args.path("--out")?, &m)?;
        }
        Some("load") => save(&args.path("--out")?, &machine::load())?,
        Some("engine") => {
            let work = args.path("--work")?;
            let samples = measure::run(&work, args.smoke())?;
            save(&work.join("engine.json"), &samples)?;
        }
        // Internal: one cold and one cached compile in a process of their own.
        Some("compile-child") => {
            let [_, project, mapping] = &args.0[..] else {
                return Err(USAGE.into());
            };
            let v = measure::compile_child(Path::new(project), Path::new(mapping))?;
            println!("{v}");
        }
        Some("report") => return report(args),
        _ => return Err(USAGE.into()),
    }
    Ok(0)
}

fn main() {
    let args = Args(std::env::args().skip(1).collect());
    std::process::exit(run(&args).unwrap_or_else(|e| {
        eprintln!("contractlens-perf: {e}");
        5
    }))
}
