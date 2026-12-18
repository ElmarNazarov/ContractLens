//! Bounded fuzz/property tests for the schema importers (CL-NFR-18; spec §6 "proptest fuzz parser";
//! CL-NFR-02 limits): JSON Schema, OpenAPI, SQL DDL, OData CSDL, GraphQL SDL and CSV. Inputs are the
//! reference schemas, mutated by a deterministic generator; failures print the seed and iteration.
//!
//! Properties:
//! - `import` never panics: it returns a schema IR or a non-empty list of coded error diagnostics;
//! - an accepted schema IR survives a JSON round trip unchanged (what the CAS stores is what was parsed);
//! - entity expansion and pathological nesting are rejected quickly; deep YAML nesting runs in a child
//!   process, because a stack overflow aborts the whole process and cannot be caught.
//!
//! `CONTRACTLENS_FUZZ_ITERATIONS` sets the mutations per seed (default 300; CI job `fuzz` runs 20000).
use contractlens_core::diag::Severity;
use contractlens_core::schema::SchemaIr;
use contractlens_import::{Format, ImportOptions, import};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

const SEEDS: &[(&str, Format, &str)] = &[
    (
        "accounting.schema.json",
        Format::JsonSchema,
        include_str!("../../../examples/status-collision/schemas/accounting.schema.json"),
    ),
    (
        "crm.schema.json",
        Format::JsonSchema,
        include_str!("../../../examples/null-missing/schemas/crm.schema.json"),
    ),
    (
        "billing.schema.json",
        Format::JsonSchema,
        include_str!("../../../examples/decimal-units/schemas/billing.schema.json"),
    ),
    (
        "erp-openapi.yaml",
        Format::OpenApi,
        include_str!("../../../examples/status-collision/schemas/erp-openapi.yaml"),
    ),
    (
        "warehouse.sql",
        Format::SqlDdl,
        include_str!("../../../examples/decimal-units/schemas/warehouse.sql"),
    ),
    (
        "inline.sql",
        Format::SqlDdl,
        "CREATE TYPE s AS ENUM ('a', 'b');\nCREATE TABLE t (\n  id varchar(20) PRIMARY KEY,\n  amount numeric(15,3) NOT NULL CHECK (amount >= 0),\n  st s NOT NULL,\n  qty integer CHECK (qty BETWEEN 1 AND 10), -- note\n  `weird name` text /* comment */\n);\n",
    ),
    (
        "metadata.xml",
        Format::Odata,
        include_str!("../../../examples/odata-mock/schemas/metadata.xml"),
    ),
    (
        "shop.graphql",
        Format::Graphql,
        include_str!("../../../examples/serial-cardinality/schemas/shop.graphql"),
    ),
    (
        "shop.csv",
        Format::Csv,
        include_str!("../../../examples/multi-hop/schemas/shop.csv"),
    ),
];

const TOKENS: &[&str] = &[
    // JSON / YAML
    "{",
    "}",
    "[",
    "]",
    ":",
    ",",
    "\"",
    "\n",
    "  ",
    "null",
    "1e999999",
    "-0",
    "\u{0}",
    "\u{feff}",
    "\"$ref\": \"#/$defs/X\",",
    "\"$ref\": \"#\",",
    "\"allOf\": [",
    "\"type\": [\"string\", \"null\"],",
    "\"enum\": [],",
    "\"maxLength\": -1,",
    "\"multipleOf\": 0,",
    "\"minimum\": 1e400,",
    "&a ",
    "*a",
    // SQL DDL
    "CREATE TABLE ",
    "(",
    ")",
    "NOT NULL",
    "PRIMARY KEY",
    "DECIMAL(38,",
    "numeric(0,-1)",
    "--",
    "/*",
    "*/",
    "'",
    "`",
    ";",
    "CHECK (",
    "ENUM (",
    "IN (",
    "BETWEEN ",
    "AND ",
    "varchar(99999999999)",
    // XML / CSDL
    "<",
    "</",
    "/>",
    "<!DOCTYPE x [",
    "<!ENTITY e \"x\">",
    "&e;",
    "&amp;",
    "<![CDATA[",
    "]]>",
    "<Property Name=\"p\" Type=\"Edm.Decimal\" Precision=\"99\" Scale=\"-1\"/>",
    "<EntityType Name=\"E\">",
    "Type=\"Collection(",
    "Nullable=\"false\"",
    // GraphQL / CSV
    "type ",
    "enum ",
    "input ",
    "!",
    "@deprecated",
    "\"\"\"",
    "#",
    ",,",
    "\"a\"\"b\"",
    ":int",
    ":decimal(5,2)",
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

/// One to four random edits: byte flips, deletions, duplications, token insertions, truncation,
/// line swaps and nesting bursts. Output is kept below 64 KiB.
fn mutate(rng: &mut Rng, input: &[u8]) -> Vec<u8> {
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
                let t = TOKENS[rng.below(TOKENS.len())].as_bytes();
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
                let open = ["[", "{\"a\":", "(", "<a>", "{\"$ref\":\"#\",\"x\":"][rng.below(5)];
                b.splice(at..at, open.repeat(rng.below(200)).into_bytes());
            }
        }
    }
    b.truncate(64 * 1024);
    b
}

fn check_one(name: &str, text: &str, format: Format, opts: &ImportOptions) -> Result<bool, String> {
    match import(name, text, format, opts) {
        Ok(s) => {
            let json = serde_json::to_value(&s)
                .map_err(|e| format!("schema IR does not serialize: {e}"))?;
            let again: SchemaIr = serde_json::from_value(json)
                .map_err(|e| format!("schema IR JSON does not deserialize: {e}"))?;
            if again != s {
                return Err("schema IR changed in a JSON round trip".into());
            }
            Ok(true)
        }
        Err(ds) => {
            if ds.is_empty() {
                return Err("import failed without diagnostics".into());
            }
            if let Some(d) = ds.iter().find(|d| d.code.is_empty()) {
                return Err(format!("diagnostic without a code: {d:?}"));
            }
            if !ds.iter().any(|d| d.severity == Severity::Error) {
                return Err(format!("import failed without an error diagnostic: {ds:?}"));
            }
            Ok(false)
        }
    }
}

fn run(name: &str, text: &str, format: Format, opts: &ImportOptions) -> Result<bool, String> {
    match catch_unwind(AssertUnwindSafe(|| check_one(name, text, format, opts))) {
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
fn seeds_import() {
    let opts = ImportOptions::new();
    for (name, format, text) in SEEDS {
        assert_eq!(
            run(name, text, *format, &opts),
            Ok(true),
            "seed {name} must import, otherwise the fuzz corpus tests nothing"
        );
    }
}

#[test]
fn mutated_schemas_never_panic() {
    let opts = ImportOptions::new();
    let n = iterations();
    for (k, (name, format, seed)) in SEEDS.iter().enumerate() {
        let mut rng = Rng(0x5EED_0000 + k as u64);
        let mut accepted = 0usize;
        for i in 0..n {
            let bytes = mutate(&mut rng, seed.as_bytes());
            let text = String::from_utf8_lossy(&bytes);
            match run(name, &text, *format, &opts) {
                Ok(ok) => accepted += usize::from(ok),
                Err(e) => panic!(
                    "seed {name} ({}) iteration {i}: {e}\n--- input ---\n{text}",
                    format.name()
                ),
            }
        }
        // Small edits of a valid schema are often still valid: the accepting path stays exercised.
        assert!(
            accepted > 0 || n < 20,
            "seed {name}: no mutated input was accepted"
        );
    }
}

#[test]
fn every_format_survives_every_seed() {
    // Wrong-format inputs (SQL fed to the OData reader, XML to the JSON Schema reader, ...).
    let opts = ImportOptions::new();
    let formats = [
        Format::JsonSchema,
        Format::OpenApi,
        Format::SqlDdl,
        Format::Odata,
        Format::Graphql,
        Format::Csv,
        Format::SchemaIr,
    ];
    for (name, _, text) in SEEDS {
        for f in formats {
            run(name, text, f, &opts).unwrap_or_else(|e| panic!("{name} as {}: {e}", f.name()));
        }
    }
}

#[test]
fn pathological_inputs_are_rejected_quickly() {
    let opts = ImportOptions::new();
    let laughs = {
        let mut s =
            String::from("<?xml version=\"1.0\"?>\n<!DOCTYPE lolz [\n<!ENTITY l0 \"lol\">\n");
        for i in 1..10 {
            s.push_str(&format!(
                "<!ENTITY l{i} \"{}\">\n",
                format!("&l{};", i - 1).repeat(10)
            ));
        }
        s.push_str("]>\n<edmx:Edmx xmlns:edmx=\"http://docs.oasis-open.org/odata/ns/edmx\" Version=\"4.0\"><x>&l9;</x></edmx:Edmx>\n");
        s
    };
    // (name, format, input, must be rejected); a reference cycle may also import as an opaque type.
    let cases: Vec<(&str, Format, String, bool)> = vec![
        ("billion laughs", Format::Odata, laughs, true),
        ("deep JSON", Format::JsonSchema, "[".repeat(100_000), true),
        ("deep XML", Format::Odata, "<a>".repeat(100_000), true),
        (
            "reference cycle",
            Format::JsonSchema,
            r##"{"$defs":{"A":{"$ref":"#/$defs/B"},"B":{"$ref":"#/$defs/A"}},"$ref":"#/$defs/A"}"##
                .to_string(),
            false,
        ),
        (
            "deep SQL parens",
            Format::SqlDdl,
            format!("CREATE TABLE t (a numeric{});", "(".repeat(100_000)),
            false,
        ),
        (
            "unclosed GraphQL lists",
            Format::Graphql,
            format!("type T {{ {} }}", "a: [".repeat(50_000)),
            true,
        ),
        (
            "oversized",
            Format::Csv,
            "a".repeat(opts.limits.max_bytes + 1),
            true,
        ),
    ];
    for (name, format, text, must_reject) in cases {
        let started = Instant::now();
        let accepted = run(name, &text, format, &opts).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(!(must_reject && accepted), "{name}: must be rejected");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{name}: took {:?}",
            started.elapsed()
        );
    }
}

/// Deeply nested YAML schema documents (JSON Schema and OpenAPI are read through the same YAML front
/// end as mappings). Each is far below the byte limit and must be rejected, not crash the process.
fn nesting_case(name: &str) -> (Format, String) {
    match name {
        "json schema block sequence" => (Format::JsonSchema, format!("{}x\n", "- ".repeat(20_000))),
        "json schema block mapping" => (
            Format::JsonSchema,
            (0..2_000)
                .map(|i| format!("{}properties:\n", " ".repeat(i)))
                .collect::<String>()
                + &" ".repeat(2_000)
                + "type: string\n",
        ),
        "openapi nested items" => (
            Format::OpenApi,
            format!(
                "openapi: 3.1.0\ninfo: {{title: t, version: '1'}}\npaths: {{}}\ncomponents:\n  schemas:\n    A:\n{}\n",
                (0..5_000)
                    .map(|i| format!("{}items:", " ".repeat(6 + 2 * i)))
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
        ),
        other => panic!("unknown nesting case {other}"),
    }
}

const NESTING_CASES: &[&str] = &[
    "json schema block sequence",
    "json schema block mapping",
    "openapi nested items",
];
const CHILD_ENV: &str = "CONTRACTLENS_FUZZ_CHILD_CASE";

/// Entry point for the child processes of `deep_yaml_nesting_is_rejected_without_crashing`. It does
/// nothing in a normal run; with `CONTRACTLENS_FUZZ_CHILD_CASE` set it imports that one case.
#[test]
fn nesting_child_entry_point() {
    let Ok(name) = std::env::var(CHILD_ENV) else {
        return;
    };
    let (format, text) = nesting_case(&name);
    let outcome = match run(&name, &text, format, &ImportOptions::new()) {
        Ok(true) => "accepted".to_string(),
        Ok(false) => "rejected".to_string(),
        Err(e) => format!("broken: {e}"),
    };
    println!("CHILD-RESULT {outcome}");
}

#[test]
fn deep_yaml_nesting_is_rejected_without_crashing() {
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
            Some(r) if out.status.success() && r == "rejected" => {}
            Some(r) => failures.push(format!("{name}: expected a coded rejection, got {r}")),
            None => failures.push(format!(
                "{name}: the importer crashed the process ({}) instead of rejecting the schema: {}",
                out.status,
                stderr.lines().rev().take(3).collect::<Vec<_>>().join(" | ")
            )),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
