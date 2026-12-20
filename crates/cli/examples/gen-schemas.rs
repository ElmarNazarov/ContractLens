//! Regenerate the published JSON Schemas in `schemas/` from the Rust types (SD-04).
//!
//!     cargo run -p contractlens-cli --example gen-schemas              # rewrite schemas/
//!     cargo run -p contractlens-cli --example gen-schemas -- --check   # exit 1 if out of date
use contractlens_engine::schemas;
use std::path::Path;

fn main() -> std::process::ExitCode {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let all = schemas::all();
    if std::env::args().skip(1).any(|a| a == "--check") {
        let stale = schemas::stale(&dir);
        for p in &stale {
            eprintln!("schemas/{p} is out of date: run `just contracts`");
        }
        if stale.is_empty() {
            println!("{} JSON Schemas are up to date", all.len());
            return std::process::ExitCode::SUCCESS;
        }
        return std::process::ExitCode::FAILURE;
    }
    for (p, v) in &all {
        let f = dir.join(p);
        std::fs::create_dir_all(f.parent().expect("directory")).expect("create schemas/");
        std::fs::write(&f, schemas::render(v)).expect("write schema");
    }
    println!("{} JSON Schemas written", all.len());
    std::process::ExitCode::SUCCESS
}
