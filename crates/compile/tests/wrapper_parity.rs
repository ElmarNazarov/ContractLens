//! CL-FR-29: the generated Python and TS packages agree with the reference interpreter on a
//! corpus of legal, edge, invalid and lens-snapshot inputs, replayed by the packages' own tests
//! (one subprocess per language and mapping). Values compare exactly: Decimal digits in Python,
//! exact strings for decimals and integers beyond 2^53 in JS, members by name.
use contractlens_compile::{ArtifactOptions, Endpoint, ProofStatus, runtime};
use contractlens_core::dsl::parse_mapping;
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_verify::sample::{Gen, Rng};
use std::path::{Path, PathBuf};

fn ir_of(fields_src: Vec<Field>, fields_tgt: Vec<Field>, yaml: &str) -> TransformIr {
    let mk = |name: &str, fields: Vec<Field>| {
        let mut s = SchemaIr::new(name, "test", "1", format!("sha256:{name}"));
        s.entities.insert(
            "Order".into(),
            Ty::Record {
                fields,
                closed: true,
            },
        );
        s
    };
    let (a, b) = (mk("psrc", fields_src), mk("ptgt", fields_tgt));
    let (spec, _) = parse_mapping(yaml, &Limits::for_mappings()).unwrap();
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: &a,
        target: &b,
    });
    ir.unwrap_or_else(|| panic!("{d:?}"))
}

fn dec(scale: u32, max: Option<&str>) -> Ty {
    Ty::Decimal {
        precision: 18,
        scale,
        min: Some("0".into()),
        max: max.map(String::from),
        max_fraction_digits: Some(scale),
    }
}

fn int(min: i64, max: i64) -> Ty {
    Ty::Int {
        min: Some(min),
        max: Some(max),
    }
}

fn s(max: u32) -> Ty {
    Ty::String {
        min_len: 0,
        max_len: Some(max),
        pattern: None,
        format: None,
        charset: None,
    }
}

fn cases() -> Vec<(&'static str, TransformIr)> {
    let en = |v: &[&str]| Ty::Enum {
        values: v.iter().map(|s| s.to_string()).collect(),
    };
    vec![
        (
            "money",
            ir_of(
                vec![
                    Field::new("id", s(6), true, false),
                    Field::new("price", dec(2, Some("99999999.99")), true, false),
                    Field::new("qty", int(0, 9_000_000_000_000_000_000), true, false),
                    Field::new("state", en(&["new", "done"]), true, false),
                    Field::new("note", Ty::string(), false, true),
                ],
                vec![
                    Field::new("key", s(6), true, false),
                    Field::new("cents", Ty::int(), true, false),
                    Field::new("qty", int(0, 9_000_000_000_000_000_000), true, false),
                    Field::new("status", en(&["NEW", "DONE"]), true, false),
                    Field::new("note", Ty::string(), false, true),
                ],
                "apiVersion: contractlens.io/v1\nsource: psrc#Order\ntarget: ptgt#Order\nmode: bijective\nmapping:\n  key: {op: field, path: id}\n  cents: {op: exact_minor_units, value: {op: field, path: price}, scale: 2}\n  qty: {op: field, path: qty}\n  status: {op: map_enum, value: {op: field, path: state}, cases: {new: NEW, done: DONE}}\n  note: {op: field, path: note}\n",
            ),
        ),
        (
            "decimals",
            ir_of(
                vec![
                    Field::new("id", s(4), true, false),
                    Field::new("rate", dec(4, Some("1.0000")), true, false),
                ],
                vec![
                    Field::new("id", s(4), true, false),
                    Field::new("rate", dec(4, Some("1.0000")), true, false),
                ],
                "apiVersion: contractlens.io/v1\nsource: psrc#Order\ntarget: ptgt#Order\nmode: bijective\nmapping:\n  id: {op: field, path: id}\n  rate: {op: field, path: rate}\n",
            ),
        ),
        (
            "lens",
            ir_of(
                vec![
                    Field::new("id", s(8), true, false),
                    Field::new("warehouse", s(4), true, false),
                ],
                vec![Field::new("id", s(8), true, false)],
                "apiVersion: contractlens.io/v1\nsource: psrc#Order\ntarget: ptgt#Order\nmode: lens\ncomplement: {fields: [warehouse], key: id, ttlSeconds: 60}\nlossPolicy: {complement: enabled}\nmapping:\n  id: {op: field, path: id}\ninverse:\n  id: {op: field, path: id}\n  warehouse: {op: complement, path: warehouse}\n",
            ),
        ),
    ]
}

fn write(dir: &Path, files: &[(String, Vec<u8>)]) {
    for (p, b) in files {
        let f = dir.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, b).unwrap();
    }
}

fn run(dir: &Path, cmd: &str, args: &[&str]) -> (bool, String) {
    let o = std::process::Command::new(cmd)
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    (
        o.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
    )
}

/// "<tag>N cases, M mismatches" -> (N, M).
fn parity(text: &str, tag: &str) -> Option<(u64, u64)> {
    let line = text.lines().find_map(|l| l.split(tag).nth(1))?;
    let n: Vec<u64> = line
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|x| x.parse().ok())
        .collect();
    Some((*n.first()?, *n.get(1)?))
}

#[test]
fn python_and_ts_match_interpreter_on_corpus() {
    let py = std::env::var("CONTRACTLENS_TEST_PYTHON").unwrap_or_else(|_| "python3".into());
    let have_py = std::process::Command::new(&py)
        .args(["-c", "import wasmtime"])
        .output()
        .is_ok_and(|o| o.status.success());
    let have_node = std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    let rt = runtime::load().expect("build the wasm runtime first");
    let root = std::env::temp_dir().join(format!("cl-parity-{}", std::process::id()));
    let mut report = vec![];
    for (name, ir) in cases() {
        let lits: Vec<String> = vec![];
        let mut g = Gen {
            rng: Rng::new(17),
            literals: &lits,
        };
        let inputs: Vec<serde_json::Value> = (0..120)
            .filter_map(|_| g.sample(&ir.source).map(|v| v.to_json()))
            .take(40)
            .collect();
        let files = contractlens_compile::artifacts_with(
            &ir,
            &rt,
            name,
            &ArtifactOptions {
                proof: ProofStatus::unverified(),
                endpoint: None,
                corpus_inputs: inputs,
            },
        )
        .unwrap();
        let corpus_lines = |p: &str| {
            String::from_utf8_lossy(&files.iter().find(|(n, _)| n == p).unwrap().1)
                .lines()
                .count()
        };
        assert!(
            corpus_lines("python/tests/corpus.jsonl") > 100,
            "{name}: python corpus too small"
        );
        assert!(
            corpus_lines("ts/test/corpus.jsonl") > 100,
            "{name}: ts corpus too small"
        );
        let dir: PathBuf = root.join(name);
        write(&dir, &files);
        if have_py {
            let (ok, text) = run(
                &dir.join("python"),
                &py,
                &["-m", "unittest", "discover", "-s", "tests"],
            );
            let p = parity(&text, "python parity: ");
            assert!(
                ok && matches!(p, Some((n, 0)) if n > 100),
                "{name} python: {text}"
            );
            report.push(format!("{name}: python {p:?}"));
        }
        if have_node {
            let (ok, text) = run(&dir.join("ts"), "node", &["--test", "test/"]);
            let p = parity(&text, "ts parity: ");
            assert!(
                ok && matches!(p, Some((n, 0)) if n > 100),
                "{name} ts: {text}"
            );
            report.push(format!("{name}: ts {p:?}"));
        }
    }
    std::fs::remove_dir_all(&root).ok();
    eprintln!("{}", report.join("\n"));
    if !have_py || !have_node {
        eprintln!("note: python+wasmtime {have_py}, node {have_node}: missing hosts were skipped");
    }
}

/// The generated pure request builder: canonical exact body, idempotency key = SHA-256 of the
/// body, `{field}` path parameters percent-encoded, independent of key order; identical in
/// Python and JS for the same target.
#[test]
fn generated_request_builders_agree() {
    let (_, ir) = cases().remove(0);
    let endpoint = Endpoint {
        method: "PUT".into(),
        path: "/orders/{key}".into(),
        headers: [("X-Api-Version".to_string(), "2".to_string())].into(),
        idempotency_key: true,
    };
    endpoint.validate().unwrap();
    let mut bad = endpoint.clone();
    bad.headers
        .insert("Authorization".into(), "Bearer x".into());
    assert!(bad.validate().is_err(), "credentials are never generated");
    let files = contractlens_compile::artifacts_with(
        &ir,
        &runtime::load().unwrap(),
        "req",
        &ArtifactOptions {
            proof: ProofStatus::unverified(),
            endpoint: Some(endpoint),
            corpus_inputs: vec![],
        },
    )
    .unwrap();
    let dir = std::env::temp_dir().join(format!("cl-req-{}", std::process::id()));
    write(&dir, &files);
    let target =
        r#"{"status": "NEW", "key": "a/é", "qty": 9007199254740993, "cents": 1050, "note": null}"#;
    let want_body =
        r#"{"cents":1050,"key":"a/é","note":null,"qty":9007199254740993,"status":"NEW"}"#;
    let mut outs = vec![];
    let py = std::env::var("CONTRACTLENS_TEST_PYTHON").unwrap_or_else(|_| "python3".into());
    if std::process::Command::new(&py)
        .args(["-c", "import wasmtime"])
        .output()
        .is_ok_and(|o| o.status.success())
    {
        let code = format!(
            "import json, hashlib\nimport contractlens_req as m\nt = json.loads('{target}')\nr = m.build_request(t)\nr2 = m.build_request(dict(reversed(list(t.items()))))\nassert r == r2\nh = dict(r.headers)\nassert h['Idempotency-Key'] == hashlib.sha256(r.body).hexdigest()\nprint(r.method, r.path, h['X-Api-Version'], r.body.decode())"
        );
        let (ok, text) = run(&dir.join("python"), &py, &["-c", &code]);
        assert!(ok, "{text}");
        outs.push(text.trim().to_string());
    }
    if std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        let script = "import * as m from './ts/index.mjs';\nimport { createHash } from 'node:crypto';\nconst t = { status: 'NEW', key: 'a/é', qty: 9007199254740993n, cents: 1050, note: null };\nconst r = m.buildRequest(t);\nconst h = Object.fromEntries(r.headers);\nif (h['Idempotency-Key'] !== createHash('sha256').update(r.body).digest('hex')) throw new Error('key');\nconsole.log(r.method, r.path, h['X-Api-Version'], new TextDecoder().decode(r.body));";
        std::fs::write(dir.join("req.mjs"), script).unwrap();
        let (ok, text) = run(&dir, "node", &["req.mjs"]);
        assert!(ok, "{text}");
        outs.push(text.trim().to_string());
    }
    std::fs::remove_dir_all(&dir).ok();
    for o in &outs {
        assert_eq!(o, &format!("PUT /orders/a%2F%C3%A9 2 {want_body}"));
    }
}
