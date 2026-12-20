//! CL-FR-25: bundle manifest v1 sections, replay of toolchain and artifact mismatches, signer
//! trust reporting, and no sample data in bundles.
use contractlens_compile::zipfile;
use std::path::{Path, PathBuf};
use std::process::Command;

fn cl(dir: &Path, args: &[&str]) -> (i32, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_contractlens"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run contractlens");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    (o.status.code().unwrap_or(-1), text)
}

/// The JSON document at the start of the output (stderr warnings may follow it).
fn first_json(text: &str) -> serde_json::Value {
    serde_json::Deserializer::from_str(text)
        .into_iter::<serde_json::Value>()
        .next()
        .and_then(Result::ok)
        .unwrap_or_else(|| panic!("no JSON in: {text}"))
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
    let dir = std::env::temp_dir().join(format!("cl-bundle-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&src, &dir);
    dir
}

/// Verify `mapping` and export a signed bundle; None when no solver or runtime is available.
fn verified_bundle(dir: &Path, mapping: &str, extra: &[&str]) -> Option<(String, PathBuf)> {
    if contractlens_compile::runtime::load().is_err() {
        eprintln!("skipping: WASM runtime not built");
        return None;
    }
    let (code, text) = cl(dir, &["--json", "verify", mapping]);
    if code == 4 && text.contains("solver") {
        eprintln!("skipping: no SMT solver (set CONTRACTLENS_SOLVER=z3)");
        return None;
    }
    assert_eq!(code, 0, "{text}");
    let v: serde_json::Value = first_json(&text);
    let id = v["resultId"].as_str().unwrap().to_string();
    let (code, text) = cl(dir, &["bundle", "keygen", "keys/team"]);
    assert_eq!(code, 0, "{text}");
    let mut args = vec![
        "bundle",
        "export",
        &id,
        "--key",
        "keys/team.key",
        "--out",
        "b.zip",
    ];
    args.extend_from_slice(extra);
    let (code, text) = cl(dir, &args);
    assert_eq!(code, 0, "{text}");
    Some((id, dir.join("b.zip")))
}

fn manifest(zip: &[u8]) -> serde_json::Value {
    let e = zipfile::read(zip).unwrap();
    serde_json::from_slice(&e.iter().find(|(p, _)| p == "manifest.json").unwrap().1).unwrap()
}

/// Rewrite the manifest of an (unsigned) bundle with `f` and re-zip it canonically.
fn edit_unsigned(
    zip: &[u8],
    f: impl Fn(&mut serde_json::Value, &mut Vec<(String, Vec<u8>)>),
) -> Vec<u8> {
    let mut e = zipfile::read(zip).unwrap();
    e.retain(|(p, _)| p != "manifest.sig");
    let mut m = manifest(zip);
    m.as_object_mut().unwrap().remove("signer");
    f(&mut m, &mut e);
    // Keep the file list consistent with edited files.
    let mut files = vec![];
    for (p, b) in &e {
        if p != "manifest.json" {
            files.push(serde_json::json!({"path": p, "sha256": contractlens_core::digest::sha256(b), "size": b.len()}));
        }
    }
    m["files"] = serde_json::Value::Array(files);
    let bytes = contractlens_core::value::canonical_json(&m).into_bytes();
    for x in e.iter_mut() {
        if x.0 == "manifest.json" {
            x.1 = bytes.clone();
        }
    }
    zipfile::write(&e).unwrap()
}

#[test]
fn manifest_v1_has_all_sections() {
    let dir = example("null-missing", "manifest");
    std::fs::write(
        dir.join("contractlens.yaml"),
        std::fs::read_to_string(dir.join("contractlens.yaml"))
            .unwrap()
            .replace(
                "crm: {file: schemas/crm.schema.json}",
                "crm: {file: schemas/crm.schema.json, license: CC-BY-4.0}",
            ),
    )
    .unwrap();
    let Some((_, zip)) =
        verified_bundle(&dir, "mappings/keep.yaml", &["--fixtures", "fixtures.yaml"])
    else {
        return;
    };
    let z = std::fs::read(&zip).unwrap();
    let m = manifest(&z);
    let v = &m["versions"];
    for k in [
        "product",
        "compiler",
        "semantics",
        "ir",
        "abi",
        "runtime",
        "solver",
    ] {
        assert!(v.get(k).is_some_and(|x| !x.is_null()), "versions.{k}: {m}");
    }
    let schemas = m["schemas"].as_array().unwrap();
    assert_eq!(schemas.len(), 2);
    let src = schemas.iter().find(|s| s["role"] == "source").unwrap();
    assert_eq!(src["license"], "CC-BY-4.0");
    assert!(src["digest"].as_str().unwrap().starts_with("sha256:"));
    assert!(
        m["policyRefs"][0]["digest"]
            .as_str()
            .unwrap()
            .starts_with("sha256:")
    );
    assert!(m["approvals"].is_array());
    let t = &m["tests"];
    assert!(t["witnessFixtures"].is_u64());
    assert_eq!(t["userFixtures"]["count"], 2, "{t}");
    assert!(
        t["userFixtures"]["digest"]
            .as_str()
            .unwrap()
            .starts_with("sha256:")
    );
    assert_eq!(t["differential"]["backend"], "wasm+interpreter");
    assert!(t["differential"]["cases"].as_u64().unwrap() > 0);
    assert_eq!(t["differential"]["mismatches"], 0);
    let wasm = m["backendChecks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["target"] == "wasm")
        .unwrap();
    assert_eq!(wasm["status"], "passed");
    assert_eq!(m["unverified"], false);
    assert_eq!(m["stale"], false);
    let entries = zipfile::read(&z).unwrap();
    assert!(
        entries
            .iter()
            .any(|(p, _)| p == "tests/witness-fixtures.json")
    );
    // The manifest satisfies the published schema.
    let schema: serde_json::Value =
        serde_json::from_str(contractlens_compile::bundle::MANIFEST_SCHEMA_V1).unwrap();
    contractlens_compile::bundle::validate_schema(&schema, &m, "").unwrap();
    // Deterministic: a second export of the same result is byte-identical.
    let (code, text) = cl(
        &dir,
        &[
            "bundle",
            "export",
            m["provenance"]["resultId"].as_str().unwrap(),
            "--key",
            "keys/team.key",
            "--out",
            "b2.zip",
            "--fixtures",
            "fixtures.yaml",
        ],
    );
    assert_eq!(code, 0, "{text}");
    assert!(
        std::fs::read(dir.join("b2.zip")).unwrap() == z,
        "bundle export is not deterministic"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn replay_flags_version_and_artifact_mismatch() {
    let dir = example("null-missing", "replay");
    let Some((_, zip)) = verified_bundle(&dir, "mappings/keep.yaml", &[]) else {
        return;
    };
    let z = std::fs::read(&zip).unwrap();
    // Signed by a key the project does not trust: valid signature, signer NOT trusted.
    let (code, text) = cl(
        &dir,
        &["--json", "bundle", "replay", "b.zip", "--allow-unsigned"],
    );
    assert_eq!(code, 0, "{text}");
    let r: serde_json::Value = first_json(&text);
    assert_eq!(r["signedBy"], serde_json::Value::Null, "{r}");
    assert!(r["untrustedSigner"].is_string(), "{r}");
    assert_eq!(r["artifact"], "re-derived", "{r}");
    assert_eq!(r["differential"]["mismatches"], 0, "{r}");
    let (_, text) = cl(&dir, &["bundle", "replay", "b.zip", "--allow-unsigned"]);
    assert!(
        text.contains("signature valid, signer NOT trusted"),
        "{text}"
    );
    let (code, text) = cl(
        &dir,
        &["bundle", "replay", "b.zip", "--trusted", "keys/team.pub"],
    );
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("signed by trusted key"), "{text}");

    // Another compiler version recorded: exit 4 even though every status agrees.
    let other = edit_unsigned(&z, |m, _| m["compiler"] = "0.0.0-elsewhere".into());
    std::fs::write(dir.join("other.zip"), other).unwrap();
    let (code, text) = cl(
        &dir,
        &[
            "--json",
            "bundle",
            "replay",
            "other.zip",
            "--allow-unsigned",
        ],
    );
    assert_eq!(code, 4, "{text}");
    let r: serde_json::Value = first_json(&text);
    assert_eq!(r["toolchainMismatch"][0]["field"], "compiler", "{r}");
    assert_eq!(r["toolchainMismatch"][0]["recorded"], "0.0.0-elsewhere");
    assert_eq!(r["mismatches"], serde_json::json!([]));

    // A bundled artifact that differs from the re-derived one is a violation.
    let swapped = edit_unsigned(&z, |_, e| {
        for x in e.iter_mut() {
            if x.0 == "artifacts/wasm/mapping.wasm" {
                let n = x.1.len();
                x.1[n - 1] ^= 1;
            }
        }
    });
    std::fs::write(dir.join("swapped.zip"), swapped).unwrap();
    let (code, text) = cl(
        &dir,
        &[
            "--json",
            "bundle",
            "replay",
            "swapped.zip",
            "--allow-unsigned",
        ],
    );
    assert_eq!(code, 3, "{text}");
    assert!(text.contains("differs"), "{text}");

    // Another runtime recorded: the artifact cannot be re-derived locally (reported).
    let rt = edit_unsigned(&z, |m, _| {
        m["provenance"]["runtimeDigest"] = "sha256:00".into()
    });
    std::fs::write(dir.join("rt.zip"), rt).unwrap();
    let (_, text) = cl(
        &dir,
        &["--json", "bundle", "replay", "rt.zip", "--allow-unsigned"],
    );
    assert!(text.contains("not re-derivable"), "{text}");
    std::fs::remove_dir_all(&dir).ok();
}

/// Canary values planted in user fixtures, schema description/examples/$comment and lens
/// complement values never reach a bundle (schema `default` values do; see the docs).
#[test]
fn bundle_contains_no_sample_canary() {
    let dir = example("lens-complement", "canary");
    let schema = dir.join("schemas/erp.schema.json");
    let mut s: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&schema).unwrap()).unwrap();
    let props = s["properties"].as_object_mut().unwrap();
    let wh = props.get_mut("warehouse").unwrap();
    wh["description"] = "CANARY-DESCRIPTION-7f3a".into();
    wh["examples"] = serde_json::json!(["CANARY-EXAMPLE-7f3a"]);
    wh["$comment"] = "CANARY-COMMENT-7f3a".into();
    std::fs::write(&schema, serde_json::to_string_pretty(&s).unwrap()).unwrap();
    std::fs::write(
        dir.join("canary-fixtures.yaml"),
        "fixtures:\n  - name: complement canary\n    kind: lens_put_get\n    input: {id: \"CANARY-FIXTURE-7f3a\", status: open, warehouse: \"CANARY-COMPLEMENT-7f3a\", internal_note: null}\n",
    )
    .unwrap();
    let Some((_, zip)) = verified_bundle(
        &dir,
        "mappings/order-view.yaml",
        &["--fixtures", "canary-fixtures.yaml"],
    ) else {
        return;
    };
    let z = std::fs::read(&zip).unwrap();
    for (p, b) in zipfile::read(&z).unwrap() {
        let text = String::from_utf8_lossy(&b);
        assert!(!text.contains("CANARY-"), "{p} contains a planted canary");
    }
    std::fs::remove_dir_all(&dir).ok();
}
