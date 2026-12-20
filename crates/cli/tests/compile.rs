//! CL-FR-29 / CL-T-23: `compile` self-tests the artifact against the interpreter before writing
//! anything, records the differential, refuses a disagreeing runtime (UNSUPPORTED, exit 4),
//! and writes byte-identical output wherever the project lives; `test` is INCONCLUSIVE without
//! the WASM backend unless --interpreter-only.
use std::path::{Path, PathBuf};
use std::process::Command;

fn cl_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (i32, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_contractlens"));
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

fn copy_dir(src: &Path, dst: &Path) {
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

fn example(name: &str, tag: &str) -> PathBuf {
    let src = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples")).join(name);
    let dir = std::env::temp_dir().join(format!("cl-compile-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&src, &dir);
    dir
}

fn runtime_available() -> bool {
    contractlens_compile::runtime::load().is_ok()
}

/// A module with the artifact ABI and an IR blob that patches cleanly but answers every call
/// with a fixed wrong envelope: a runtime that disagrees with the interpreter.
fn disagreeing_runtime() -> Vec<u8> {
    let magic = "CONTRACTLENS::IR-BLOB::v1\\00\\00\\00\\00\\00\\00\\00";
    let blob = format!(
        "{magic}\\00\\00\\00\\00{}",
        " ".repeat(contractlens_compile::runtime::CAPACITY)
    );
    let ok = r#"{\"ok\":{\"wrong\":true}}"#;
    let info = r#"{\"abiVersion\":1}"#;
    let wat = format!(
        r#"(module
  (memory (export "memory") 8)
  (data (i32.const 0) "{ok}")
  (data (i32.const 1024) "{info}")
  (data (i32.const 2048) "{blob}")
  (func (export "cl_alloc") (param i32) (result i32) (i32.const 300000))
  (func (export "cl_free") (param i32 i32))
  (func $f (param i32 i32) (result i64) (i64.const 20))
  (export "cl_forward" (func $f))
  (export "cl_backward" (func $f))
  (export "cl_lens_get" (func $f))
  (export "cl_lens_put" (func $f))
  (func (export "cl_info") (result i64)
    (i64.or (i64.shl (i64.const 1024) (i64.const 32)) (i64.const 16))))"#
    );
    wat::parse_str(&wat).unwrap()
}

#[test]
fn compile_records_differential_and_refuses_mismatch() {
    if !runtime_available() {
        eprintln!("skipping: WASM runtime not built");
        return;
    }
    let dir = example("null-missing", "diff");
    let (code, text) = cl_env(
        &dir,
        &[
            "--json",
            "compile",
            "mappings/keep.yaml",
            "--target",
            "all",
            "--out",
            "out",
            "--allow-unverified",
        ],
        &[],
    );
    assert_eq!(code, 0, "{text}");
    let rec: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("out/contractlens-artifact.json")).unwrap())
            .unwrap();
    let d = &rec["differential"];
    assert_eq!(d["backend"], "wasm+interpreter", "{rec}");
    assert!(d["cases"].as_u64().unwrap() > 100, "{rec}");
    assert_eq!(d["mismatches"], 0);
    assert!(d["seed"].is_u64());
    assert_eq!(rec["unverified"], true);
    assert_eq!(rec["stale"], false);
    assert!(rec.get("staleReason").is_some());
    assert_eq!(rec["abiVersion"], contractlens_compile::abi::ABI_VERSION);
    for f in [
        "out/wasm/mapping.wasm",
        "out/python/pyproject.toml",
        "out/python/tests/corpus.jsonl",
        "out/ts/test/corpus.test.mjs",
    ] {
        assert!(dir.join(f).is_file(), "{f}");
    }

    // A runtime that disagrees with the interpreter: nothing is written, UNSUPPORTED, exit 4.
    let fake = dir.join("fake-runtime.wasm");
    std::fs::write(&fake, disagreeing_runtime()).unwrap();
    let (code, text) = cl_env(
        &dir,
        &[
            "--json",
            "compile",
            "mappings/keep.yaml",
            "--target",
            "all",
            "--out",
            "out2",
            "--allow-unverified",
        ],
        &[("CONTRACTLENS_RUNTIME_WASM", fake.to_str().unwrap())],
    );
    assert_eq!(code, 4, "{text}");
    assert!(text.contains("UNSUPPORTED"), "{text}");
    assert!(!dir.join("out2").exists(), "nothing may be written");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn compile_output_is_byte_identical() {
    if !runtime_available() {
        eprintln!("skipping: WASM runtime not built");
        return;
    }
    let mut trees = vec![];
    for tag in ["a", "bb-longer-path"] {
        let dir = example("null-missing", &format!("det-{tag}"));
        let (code, text) = cl_env(
            &dir,
            &[
                "compile",
                "mappings/keep.yaml",
                "--target",
                "all",
                "--out",
                "out",
                "--allow-unverified",
            ],
            &[],
        );
        assert_eq!(code, 0, "{text}");
        let mut files = std::collections::BTreeMap::new();
        fn walk(root: &Path, d: &Path, out: &mut std::collections::BTreeMap<String, Vec<u8>>) {
            for e in std::fs::read_dir(d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(root, &p, out);
                } else {
                    let rel = p.strip_prefix(root).unwrap().display().to_string();
                    out.insert(rel.replace('\\', "/"), std::fs::read(&p).unwrap());
                }
            }
        }
        walk(&dir.join("out"), &dir.join("out"), &mut files);
        trees.push(files);
        std::fs::remove_dir_all(&dir).ok();
    }
    assert!(trees[0].len() > 8, "{:?}", trees[0].keys());
    assert_eq!(
        trees[0].keys().collect::<Vec<_>>(),
        trees[1].keys().collect::<Vec<_>>()
    );
    for (k, v) in &trees[0] {
        assert!(
            trees[1][k] == *v,
            "{k} differs between the two project locations"
        );
    }
}

#[test]
fn test_without_wasm_backend_is_inconclusive() {
    let dir = example("null-missing", "nowasm");
    let off = [("CONTRACTLENS_RUNTIME_WASM", "off")];
    let (code, text) = cl_env(
        &dir,
        &["test", "mappings/keep.yaml", "--fixtures", "fixtures.yaml"],
        &off,
    );
    assert_eq!(code, 4, "{text}");
    assert!(text.contains("INCONCLUSIVE"), "{text}");
    let (code, text) = cl_env(
        &dir,
        &[
            "test",
            "mappings/keep.yaml",
            "--fixtures",
            "fixtures.yaml",
            "--interpreter-only",
        ],
        &off,
    );
    assert_eq!(code, 0, "{text}");
    if runtime_available() {
        let (code, text) = cl_env(
            &dir,
            &["test", "mappings/keep.yaml", "--fixtures", "fixtures.yaml"],
            &[],
        );
        assert_eq!(code, 0, "{text}");
        assert!(text.contains("differential (wasm+interpreter)"), "{text}");
    }
    std::fs::remove_dir_all(&dir).ok();
}
