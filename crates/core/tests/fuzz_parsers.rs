//! Bounded fuzz/property tests for the mapping front end (CL-NFR-18; spec §6 "proptest fuzz parser",
//! CL-NFR-02 limits). Inputs are the reference mappings, mutated by a deterministic generator, so every
//! failure is reproducible from the printed seed and iteration.
//!
//! Properties:
//! - `srcmap::parse` and `dsl::parse_mapping` never panic; they return a value or diagnostics with a code;
//! - an accepted document stays within the node and depth limits;
//! - an accepted mapping survives a canonical JSON round trip unchanged;
//! - pathological nesting and oversized documents are rejected by limits, not by a crash. Deep nesting
//!   runs in a child process, because a stack overflow aborts the whole process and cannot be caught.
//!
//! `CONTRACTLENS_FUZZ_ITERATIONS` sets the mutations per seed (default 300; CI job `fuzz` runs 20000).
use contractlens_core::diag::Severity;
use contractlens_core::dsl::{from_json_value, parse_mapping};
use contractlens_core::limits::Limits;
use contractlens_core::srcmap;
use serde_json::Value;
use std::panic::{AssertUnwindSafe, catch_unwind};

const SEEDS: &[(&str, &str)] = &[
    (
        "status-collision",
        include_str!("../../../examples/status-collision/mappings/order-to-invoice.yaml"),
    ),
    (
        "explicit-loss",
        include_str!(
            "../../../examples/status-collision/mappings/order-to-invoice.explicit-loss.yaml"
        ),
    ),
    (
        "decimal-units",
        include_str!("../../../examples/decimal-units/mappings/charge.yaml"),
    ),
    (
        "decimal-domain",
        include_str!("../../../examples/decimal-units/mappings/charge.domain.yaml"),
    ),
    (
        "null-keep",
        include_str!("../../../examples/null-missing/mappings/keep.yaml"),
    ),
    (
        "null-collapse",
        include_str!("../../../examples/null-missing/mappings/collapse.yaml"),
    ),
    (
        "serials",
        include_str!("../../../examples/serial-cardinality/mappings/all-serials.yaml"),
    ),
    (
        "odata",
        include_str!("../../../examples/odata-mock/mappings/invoice.yaml"),
    ),
    (
        "multi-hop",
        include_str!("../../../examples/multi-hop/mappings/shop-to-hub.yaml"),
    ),
    (
        "json",
        r#"{"apiVersion":"contractlens.io/v1","name":"j","source":"a#A","target":"b#B","mode":"preserve_selected","preserve":["x"],"mapping":{"x":{"op":"field","path":"y"}}}"#,
    ),
];

/// YAML/JSON fragments that exercise anchors, tags, flow collections, odd scalars and limits.
const TOKENS: &[&str] = &[
    "{",
    "}",
    "[",
    "]",
    ":",
    ",",
    "- ",
    "  ",
    "\n",
    "\t",
    "\"",
    "'",
    "#",
    "&a ",
    "*a",
    "<<: *a",
    "!!binary ",
    "!!str ",
    "!custom ",
    "? ",
    "|",
    ">-",
    "---\n",
    "...\n",
    "~",
    "null",
    "true",
    "1e999999",
    "-0",
    "0x1F",
    ".nan",
    "9223372036854775808",
    "\u{0}",
    "\u{feff}",
    "\u{1F600}",
    "\\u0000",
    "op: ",
    "path: ",
    "{op: field, path: x}",
    "cases: {",
    "mapping:\n  ",
    "%YAML 1.2\n",
];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
}

fn iterations() -> usize {
    std::env::var("CONTRACTLENS_FUZZ_ITERATIONS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300)
}

/// One to four random edits of `input`: byte flips, deletions, duplications, token insertions,
/// truncation and line swaps. Output is kept below 64 KiB.
fn mutate(rng: &mut Rng, input: &[u8], tokens: &[&str]) -> Vec<u8> {
    let mut b = input.to_vec();
    for _ in 0..=rng.below(4) {
        let len = b.len().max(1);
        match rng.below(7) {
            0 if !b.is_empty() => {
                let i = rng.below(b.len());
                b[i] ^= 1 << rng.below(8);
            }
            1 if !b.is_empty() => {
                let i = rng.below(b.len());
                let n = rng.below(16).min(b.len() - i);
                b.drain(i..i + n);
            }
            2 if !b.is_empty() => {
                let i = rng.below(b.len());
                let n = (rng.below(64) + 1).min(b.len() - i);
                let chunk = b[i..i + n].to_vec();
                let at = rng.below(b.len());
                b.splice(at..at, chunk);
            }
            3 => {
                let t = tokens[rng.below(tokens.len())].as_bytes();
                let at = rng.below(len).min(b.len());
                b.splice(at..at, t.iter().copied());
            }
            4 => {
                let at = rng.below(len).min(b.len());
                b.truncate(at);
            }
            5 => {
                let text = String::from_utf8_lossy(&b).into_owned();
                let mut lines: Vec<&str> = text.lines().collect();
                if lines.len() > 1 {
                    let (i, j) = (rng.below(lines.len()), rng.below(lines.len()));
                    lines.swap(i, j);
                }
                b = lines.join("\n").into_bytes();
            }
            _ => {
                let at = rng.below(len).min(b.len());
                let depth = rng.below(200);
                let open = if rng.below(2) == 0 { "[" } else { "{a: " };
                b.splice(at..at, open.repeat(depth).into_bytes());
            }
        }
    }
    b.truncate(64 * 1024);
    b
}

fn depth_and_nodes(v: &Value) -> (usize, usize) {
    match v {
        Value::Array(a) => a.iter().fold((1, 1), |(d, n), x| {
            let (xd, xn) = depth_and_nodes(x);
            (d.max(xd + 1), n + xn)
        }),
        Value::Object(o) => o.values().fold((1, 1), |(d, n), x| {
            let (xd, xn) = depth_and_nodes(x);
            (d.max(xd + 1), n + xn)
        }),
        _ => (1, 1),
    }
}

fn check_one(text: &str, limits: &Limits) -> Result<(), String> {
    match srcmap::parse(text, limits) {
        Ok(p) => {
            let (depth, nodes) = depth_and_nodes(&p.value);
            if nodes > limits.max_nodes {
                return Err(format!(
                    "accepted {nodes} nodes over the {} limit",
                    limits.max_nodes
                ));
            }
            if depth > limits.max_depth + 1 {
                return Err(format!(
                    "accepted depth {depth} over the {} limit",
                    limits.max_depth
                ));
            }
        }
        Err(d) => {
            if d.code.is_empty() || d.severity != Severity::Error {
                return Err(format!(
                    "parse error without a code or error severity: {d:?}"
                ));
            }
        }
    }
    match parse_mapping(text, limits) {
        Ok((spec, _)) => {
            let json =
                serde_json::to_value(&spec).map_err(|e| format!("spec does not serialize: {e}"))?;
            match from_json_value(&json, limits) {
                Ok(again) if again == spec => {}
                Ok(_) => return Err("canonical JSON round trip changed the mapping".into()),
                Err(ds) => {
                    return Err(format!(
                        "canonical JSON of an accepted mapping is rejected: {ds:?}"
                    ));
                }
            }
        }
        Err(ds) => {
            if ds.is_empty() || ds.iter().any(|d| d.code.is_empty()) {
                return Err(format!(
                    "mapping rejected without coded diagnostics: {ds:?}"
                ));
            }
        }
    }
    Ok(())
}

fn run(text: &str, limits: &Limits) -> Result<(), String> {
    match catch_unwind(AssertUnwindSafe(|| check_one(text, limits))) {
        Ok(r) => r,
        Err(p) => Err(format!(
            "panic: {}",
            p.downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default()
        )),
    }
}

#[test]
fn seeds_are_valid_mappings() {
    let limits = Limits::for_mappings();
    for (name, text) in SEEDS {
        assert!(
            parse_mapping(text, &limits).is_ok(),
            "seed {name} must parse, otherwise the fuzz corpus tests nothing"
        );
        run(text, &limits).unwrap_or_else(|e| panic!("seed {name}: {e}"));
    }
}

#[test]
fn mutated_mappings_never_panic_and_respect_limits() {
    let limits = Limits::for_mappings();
    let n = iterations();
    let mut accepted = 0usize;
    for (k, (name, seed)) in SEEDS.iter().enumerate() {
        let mut rng = Rng(0xC0FF_EE00 + k as u64);
        for i in 0..n {
            let bytes = mutate(&mut rng, seed.as_bytes(), TOKENS);
            let text = String::from_utf8_lossy(&bytes);
            if let Err(e) = run(&text, &limits) {
                panic!("seed {name} iteration {i}: {e}\n--- input ---\n{text}");
            }
            accepted += usize::from(parse_mapping(&text, &limits).is_ok());
        }
    }
    // The corpus must keep exercising the accepting path, not only the error path.
    assert!(accepted > 0, "no mutated mapping was accepted");
}

/// Found by `mutated_mappings_never_panic_and_respect_limits` at 20000 iterations: a key with an
/// unclosed `[` made the error-path translation slice a string backwards and panic.
#[test]
fn keys_with_unclosed_brackets_give_diagnostics() {
    let limits = Limits::for_mappings();
    for text in [
        r#"{"apiVersion":"contractlens.io/v1","name":"j","source[":"a#A","target":"b#B","mode":"preserve_selected","preserve":["x"],"mapping":{"x":{"op":"field","path":"y"}}}"#,
        "apiVersion: contractlens.io/v1\nname[: n\nsource: a#A\ntarget: b#B\nmode: preserve_selected\npreserve: [x]\nmapping:\n  x: {op: field, path: y}\n",
        "apiVersion: contractlens.io/v1\nname: n\nsource: a#A\ntarget: b#B\nmode: preserve_selected\npreserve: [x]\nmapping:\n  x: {op: field, path: y, \"a]b[\": 1}\n",
    ] {
        run(text, &limits).unwrap_or_else(|e| panic!("{e}\n--- input ---\n{text}"));
        assert!(parse_mapping(text, &limits).is_err(), "{text}");
    }
}

#[test]
fn tight_limits_reject_instead_of_crashing() {
    let tight = Limits {
        max_bytes: 4096,
        max_nodes: 40,
        max_depth: 6,
        ..Limits::for_mappings()
    };
    let n = iterations();
    for (k, (name, seed)) in SEEDS.iter().enumerate() {
        let mut rng = Rng(0xBEEF + k as u64);
        for i in 0..n / 3 + 1 {
            let bytes = mutate(&mut rng, seed.as_bytes(), TOKENS);
            let text = String::from_utf8_lossy(&bytes);
            if let Err(e) = run(&text, &tight) {
                panic!("seed {name} iteration {i} (tight limits): {e}\n--- input ---\n{text}");
            }
        }
    }
}

#[test]
fn pathological_documents_hit_limits() {
    let limits = Limits::for_mappings();
    let cases = [
        ("many nodes", format!("[{}]", "1,".repeat(200_000))),
        ("oversized", "a".repeat(limits.max_bytes + 1)),
        ("alias fan-out", {
            let mut s = String::from("a: &a [x, x, x, x, x, x, x, x, x, x]\n");
            for i in 0..12 {
                let prev = if i == 0 {
                    "a".to_string()
                } else {
                    format!("l{}", i - 1)
                };
                s.push_str(&format!(
                    "l{i}: &l{i} [*{prev}, *{prev}, *{prev}, *{prev}, *{prev}, *{prev}, *{prev}, *{prev}, *{prev}, *{prev}]\n"
                ));
            }
            s
        }),
    ];
    for (name, text) in cases {
        let started = std::time::Instant::now();
        run(&text, &limits).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(
            srcmap::parse(&text, &limits).is_err(),
            "{name}: must be rejected by a limit"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "{name}: took {:?}",
            started.elapsed()
        );
    }
}

/// Deeply nested documents, each small enough to pass the byte limit. They must be rejected with
/// `LIMIT_DEPTH`, the same as any other nesting beyond `max_depth`, and must not crash the process.
fn nesting_case(name: &str) -> String {
    match name {
        "deep flow sequence" => format!("{}{}", "[".repeat(100_000), "]".repeat(100_000)),
        "deep flow mapping" => format!("{}1{}", "{a: ".repeat(50_000), "}".repeat(50_000)),
        "deep block sequence" => format!("{}x\n", "- ".repeat(20_000)),
        "deep block mapping" => {
            (0..2_000)
                .map(|i| format!("{}k:\n", " ".repeat(i)))
                .collect::<String>()
                + &" ".repeat(2_000)
                + "v\n"
        }
        "deep flow mapping value" => format!(
            "apiVersion: contractlens.io/v1\nname: n\nsource: a#A\ntarget: b#B\nmode: preserve_selected\npreserve: [x]\nmapping:\n  x: {}{{op: field, path: y}}{}\n",
            "{op: not, value: ".repeat(20_000),
            "}".repeat(20_000)
        ),
        other => panic!("unknown nesting case {other}"),
    }
}

const NESTING_CASES: &[&str] = &[
    "deep flow sequence",
    "deep flow mapping",
    "deep block sequence",
    "deep block mapping",
    "deep flow mapping value",
];
const CHILD_ENV: &str = "CONTRACTLENS_FUZZ_CHILD_CASE";

/// yaml-rust2's scanner caps flow nesting itself and reports it as a syntax error before the parser
/// emits the events that `max_depth` counts, so deep flow collections may end as `SYNTAX`. Block
/// nesting has no such cap and must reach the depth limit.
fn accepted_rejection(name: &str, result: &str) -> bool {
    let both = |code: &str| result == format!("srcmap={code} mapping={code}");
    both("LIMIT_DEPTH") || (name.starts_with("deep flow") && both("SYNTAX"))
}

/// Entry point for the child processes of `deep_nesting_is_rejected_without_crashing`. It does
/// nothing in a normal run; with `CONTRACTLENS_FUZZ_CHILD_CASE` set it parses that one case.
#[test]
fn nesting_child_entry_point() {
    let Ok(name) = std::env::var(CHILD_ENV) else {
        return;
    };
    let limits = Limits::for_mappings();
    let text = nesting_case(&name);
    let code = match srcmap::parse(&text, &limits) {
        Ok(_) => "accepted".to_string(),
        Err(d) => d.code,
    };
    let mapping = match parse_mapping(&text, &limits) {
        Ok(_) => "accepted".to_string(),
        Err(ds) => ds.first().map(|d| d.code.clone()).unwrap_or_default(),
    };
    println!("CHILD-RESULT srcmap={code} mapping={mapping}");
}

#[test]
fn deep_nesting_is_rejected_without_crashing() {
    let exe = std::env::current_exe().expect("test binary path");
    let mut failures = Vec::new();
    for name in NESTING_CASES {
        let out = std::process::Command::new(&exe)
            .args([
                "--exact",
                "nesting_child_entry_point",
                "--nocapture",
                "--test-threads",
                "1",
            ])
            .env(CHILD_ENV, name)
            .output()
            .expect("run child test process");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        // libtest prints "test <name> ... " before the child's own output, on the same line.
        let result = stdout.lines().find_map(|l| {
            l.split_once("CHILD-RESULT ")
                .map(|(_, r)| r.trim().to_string())
        });
        match result {
            Some(r) if out.status.success() && accepted_rejection(name, &r) => {}
            Some(r) => failures.push(format!(
                "{name}: expected a LIMIT_DEPTH rejection from both parsers, got {r}"
            )),
            None => failures.push(format!(
                "{name}: the parser crashed the process ({}) instead of returning LIMIT_DEPTH: {}",
                out.status,
                stderr.lines().rev().take(3).collect::<Vec<_>>().join(" | ")
            )),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
