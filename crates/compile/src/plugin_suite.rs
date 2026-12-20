//! Contract suite for plugins (CL-FR-35, CL-T-31, spec §17.2 "contract suite for
//! normal/denied/timeout/cancel/retry/mismatch/cleanup"). Any plugin author runs it with
//! `contractlens plugin test <dir>`; it needs the plugin directory only.
//!
//! The suite runs the plugin's own cases (`conformance` in `plugin.json`) and checks how the
//! plugin and the host behave when things go wrong. Where a well-behaved plugin cannot show the
//! failure (an endless loop, garbage results), a hostile module is put behind the plugin's own
//! contract, so the check covers the path real calls take.
use crate::adapter::{
    self, ADAPTER_KIND, Adapter, AdapterError, AdapterLimits, Grant, RUNTIME_ADAPTER, SCHEMA_IMPORT,
};
use crate::host::{self, Limits};
use crate::plugin::Plugin;
use contractlens_core::value::canonical_json;
use serde::{Deserialize, Serialize};
use serde_json::{Value as J, json};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const MAX_CASES_BYTES: u64 = 4 * 1024 * 1024;
/// Wall-clock limit given to the endless loop.
const LOOP_MS: u64 = 100;
/// How late a stopped call may return before the check fails.
const STOP_SLACK: Duration = Duration::from_secs(5);

/// One test case of a plugin author.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Case {
    pub name: String,
    /// Adapter: the operation, its operand and the expected result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<J>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<J>,
    /// Schema import: the document and the entities it must produce.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_entities: Option<Vec<String>>,
    /// Adapter: the plugin's error code. Schema import: a part of the error message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaseFile {
    pub cases: Vec<Case>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuiteCheck {
    pub id: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuiteReport {
    pub plugin: String,
    pub version: String,
    pub capability: String,
    pub digest: String,
    pub manifest_digest: String,
    pub cases: usize,
    pub checks: Vec<SuiteCheck>,
    pub passed: bool,
}

/// A plugin of either kind, called the way the product calls it.
enum Subject {
    Adapter(Box<Adapter>),
    Importer(Box<Plugin>),
}

/// Limits of a normal call in the suite.
fn limits() -> AdapterLimits {
    AdapterLimits::default()
}

fn refused(envelope: &J) -> Option<AdapterError> {
    envelope.get("error").map(|m| AdapterError::Refused {
        code: "IMPORT".into(),
        message: adapter::printable(m["message"].as_str().unwrap_or("")),
    })
}

impl Subject {
    fn load(kind: &str, manifest: &[u8], wasm: &[u8], g: &Grant) -> Result<Subject, AdapterError> {
        if kind == ADAPTER_KIND {
            Adapter::from_parts(manifest, wasm, g).map(|a| Subject::Adapter(Box::new(a)))
        } else {
            let p = Plugin::from_parts(manifest, wasm.to_vec(), g)?;
            host::compile(wasm).map_err(|e| AdapterError::Invalid(e.to_string()))?;
            Ok(Subject::Importer(Box::new(p)))
        }
    }

    fn with_module(&self, wasm: &[u8]) -> Result<Subject, AdapterError> {
        Ok(match self {
            Subject::Adapter(a) => Subject::Adapter(Box::new(a.with_module(wasm)?)),
            Subject::Importer(p) => Subject::Importer(Box::new(p.with_module(wasm))),
        })
    }

    fn export(&self) -> &'static str {
        match self {
            Subject::Adapter(_) => "cl_adapter_call",
            Subject::Importer(_) => "cl_import",
        }
    }

    /// Run a case and return the plugin's validated answer.
    fn run(
        &self,
        c: &Case,
        l: &AdapterLimits,
        cancel: Option<&Arc<AtomicBool>>,
    ) -> Result<J, AdapterError> {
        let incomplete =
            |need: &str| AdapterError::Invalid(format!("case '{}' needs {need}", c.name));
        match self {
            Subject::Adapter(a) => {
                let (Some(op), Some(input)) = (&c.operation, &c.input) else {
                    return Err(incomplete("`operation` and `input`"));
                };
                a.call(op, input, l, cancel)
            }
            Subject::Importer(p) => {
                let text = c.text.as_deref().ok_or_else(|| incomplete("`text`"))?;
                let out = p.call("conformance", text, &l.call, cancel)?;
                if let Some(e) = refused(&out) {
                    return Err(e);
                }
                let opts = contractlens_import::ImportOptions::new();
                p.schema_with("conformance", text, &out, &opts)
                    .map(|ir| serde_json::to_value(&ir).expect("schema IR"))
                    .map_err(|d| {
                        let m: Vec<String> = d.into_iter().map(|x| x.message).collect();
                        AdapterError::Result(m.join("; "))
                    })
            }
        }
    }

    /// Send bytes that are not a valid request.
    fn raw(&self, bytes: &[u8]) -> Result<J, AdapterError> {
        match self {
            Subject::Adapter(a) => a.raw_call(bytes, &limits(), None),
            Subject::Importer(p) => {
                let out = p.raw_call(bytes, &limits().call, None)?;
                refused(&out).map_or(Ok(out), Err)
            }
        }
    }
}

type Outcome = Result<String, String>;

struct Suite {
    checks: Vec<SuiteCheck>,
}

impl Suite {
    fn check(&mut self, id: &str, f: impl FnOnce() -> Outcome) {
        let r = f();
        self.checks.push(SuiteCheck {
            id: id.into(),
            passed: r.is_ok(),
            detail: r.unwrap_or_else(|e| e),
        });
    }
}

fn show(r: &Result<J, AdapterError>) -> String {
    match r {
        Ok(v) => adapter::printable(&format!("ok {}", canonical_json(v))),
        Err(e) => format!("{}: {e}", e.code()),
    }
}

/// `r` must be an error that `want` accepts.
fn expect(
    what: &str,
    r: Result<J, AdapterError>,
    want: impl Fn(&AdapterError) -> bool,
) -> Result<(), String> {
    match &r {
        Err(e) if want(e) => Ok(()),
        _ => Err(format!("{what}: got {}", show(&r))),
    }
}

/// Run the suite on `<dir>/plugin.json`. `pin`: the digest an operator would pin (default: the
/// digest of the module found). `Err` means there is no plugin to test.
pub fn run(dir: &Path, pin: Option<&str>) -> Result<SuiteReport, String> {
    let manifest = adapter::read_manifest(dir)?;
    let doc: J = serde_json::from_slice(&manifest).map_err(|e| format!("plugin.json: {e}"))?;
    if !doc.is_object() {
        return Err("plugin.json: not an object".into());
    }
    let text = |k: &str| doc[k].as_str().unwrap_or("").to_string();
    let kind = text("kind");
    let capability = if kind == ADAPTER_KIND {
        RUNTIME_ADAPTER
    } else {
        SCHEMA_IMPORT
    };
    let wasm = adapter::read_module(dir, &text("wasm"))?;
    let digest = contractlens_core::digest::sha256(&wasm);
    let mut s = Suite { checks: vec![] };
    let grant = Grant::new(pin.unwrap_or(&digest), &[capability]);
    let mut subject = None;
    s.check("load", || {
        subject = Some(
            Subject::load(&kind, &manifest, &wasm, &grant)
                .map_err(|e| format!("{}: {e}", e.code()))?,
        );
        Ok("manifest, digest, capability and import-free module accepted".into())
    });
    let mut cases = vec![];
    s.check("cases", || {
        cases = load_cases(dir, &doc)?;
        coverage(&doc, &kind, &cases)
    });
    if let Some(p) = &subject {
        refusals(&mut s, &kind, &doc, &manifest, &wasm, capability);
        behaviour(&mut s, p, &cases);
    }
    Ok(SuiteReport {
        plugin: text("name"),
        version: text("version"),
        capability: capability.into(),
        digest,
        manifest_digest: contractlens_core::digest::sha256(&manifest),
        cases: cases.len(),
        passed: s.checks.iter().all(|c| c.passed),
        checks: s.checks,
    })
}

fn load_cases(dir: &Path, doc: &J) -> Result<Vec<Case>, String> {
    let name = doc["conformance"].as_str().ok_or(
        "plugin.json names no `conformance` file; write at least one normal and one refused case",
    )?;
    let bytes = adapter::read_beside(dir, name, MAX_CASES_BYTES)?;
    let f: CaseFile = serde_json::from_slice(&bytes).map_err(|e| format!("{name}: {e}"))?;
    Ok(f.cases)
}

/// Every operation has a normal case and the plugin has a refused one.
fn coverage(doc: &J, kind: &str, cases: &[Case]) -> Outcome {
    if let Some(c) = cases.iter().find(|c| {
        let normal = c.expect.is_some() || c.expect_entities.is_some();
        normal == c.expect_error.is_some()
    }) {
        return Err(format!(
            "case '{}' needs either an expected result or `expectError`",
            c.name
        ));
    }
    let normal: Vec<&Case> = cases.iter().filter(|c| c.expect_error.is_none()).collect();
    if normal.len() == cases.len() {
        return Err("no case with `expectError`".into());
    }
    if normal.is_empty() {
        return Err("no case with an expected result".into());
    }
    if kind == ADAPTER_KIND {
        for op in doc["operations"]
            .as_object()
            .into_iter()
            .flat_map(|o| o.keys())
        {
            if !normal.iter().any(|c| c.operation.as_ref() == Some(op)) {
                return Err(format!("operation '{op}' has no case with `expect`"));
            }
        }
    }
    Ok(format!(
        "{} normal, {} refused",
        normal.len(),
        cases.len() - normal.len()
    ))
}

/// Loading must fail for every grant or manifest that does not match.
fn refusals(s: &mut Suite, kind: &str, doc: &J, manifest: &[u8], wasm: &[u8], capability: &str) {
    let digest = contractlens_core::digest::sha256(wasm);
    let load = |m: &[u8], w: &[u8], g: &Grant| {
        Subject::load(kind, m, w, g).map(|_| J::String("loaded".into()))
    };
    let edited = |k: &str, v: J| {
        let mut d = doc.clone();
        d[k] = v;
        serde_json::to_vec(&d).expect("json")
    };
    let good = Grant::new(&digest, &[capability]);
    s.check("capability_denied", || {
        let denied = |e: &AdapterError| matches!(e, AdapterError::CapabilityDenied(_));
        let none = Grant::new(&digest, &[]);
        expect("nothing granted", load(manifest, wasm, &none), denied)?;
        let more = edited("capabilities", json!([capability, "network"]));
        let all = Grant::new(&digest, &[capability, "network"]);
        expect("unknown capability", load(&more, wasm, &all), denied)?;
        Ok("refused without a grant and with an unknown capability".into())
    });
    s.check("digest_mismatch", || {
        let unpinned = Grant::new("", &[capability]);
        expect("unpinned", load(manifest, wasm, &unpinned), |e| {
            matches!(e, AdapterError::Unpinned(_))
        })?;
        let mut other = wasm.to_vec();
        // An empty custom section: still a valid module, with other bytes.
        other.extend_from_slice(&[0, 1, 0]);
        expect("changed module", load(manifest, &other, &good), |e| {
            matches!(e, AdapterError::DigestMismatch(_))
        })?;
        Ok("refused when unpinned and when the module changed".into())
    });
    s.check("version_mismatch", || {
        let mismatch = |e: &AdapterError| matches!(e, AdapterError::VersionMismatch(_));
        let g = Grant {
            version: Some("0.0.0-other".into()),
            ..good.clone()
        };
        expect("other pinned version", load(manifest, wasm, &g), mismatch)?;
        if kind != ADAPTER_KIND {
            return Ok("refused under another pinned version".into());
        }
        let m = edited("abiVersion", json!(adapter::ADAPTER_ABI_VERSION + 1));
        expect("other ABI version", load(&m, wasm, &good), mismatch)?;
        let m = edited("version", json!("0.0.0-other"));
        expect("edited manifest", load(&m, wasm, &good), mismatch)?;
        Ok("refused under another pinned version, ABI version and manifest version".into())
    });
}

fn case_result(p: &Subject, c: &Case) -> Result<(), String> {
    let r = p.run(c, &limits(), None);
    let ok = match (&r, &c.expect_error) {
        (Ok(v), None) => match (p, &c.expect, &c.expect_entities) {
            (Subject::Adapter(_), Some(e), _) => canonical_json(v) == canonical_json(e),
            (Subject::Importer(_), _, Some(names)) => {
                let have: Vec<&String> = v["entities"]
                    .as_object()
                    .map(|o| o.keys().collect())
                    .unwrap_or_default();
                names.len() == have.len() && names.iter().all(|n| have.contains(&n))
            }
            _ => false,
        },
        (Err(AdapterError::Refused { code, message }), Some(e)) => match p {
            Subject::Adapter(_) => code == e,
            Subject::Importer(_) => message.contains(e.as_str()),
        },
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(format!("case '{}': got {}", c.name, show(&r)))
    }
}

fn behaviour(s: &mut Suite, p: &Subject, cases: &[Case]) {
    let (normal, negative): (Vec<&Case>, Vec<&Case>) =
        cases.iter().partition(|c| c.expect_error.is_none());
    s.check("normal", || {
        normal.iter().try_for_each(|c| case_result(p, c))?;
        Ok(format!("{} case(s) as expected", normal.len()))
    });
    s.check("refused_input", || {
        negative.iter().try_for_each(|c| case_result(p, c))?;
        if let (Subject::Adapter(_), Some(c)) = (p, normal.first()) {
            let outside = Case {
                input: Some(J::Null),
                ..(*c).clone()
            };
            let r = p.run(&outside, &limits(), None);
            expect("operand outside the contract", r, |e| {
                matches!(e, AdapterError::Input(_))
            })?;
        }
        Ok(format!("{} case(s) with typed errors", negative.len()))
    });
    s.check("malformed_request", || {
        for bytes in [&b"{"[..], &b"\xff\xfe"[..], &b"[]"[..], &b""[..]] {
            expect("malformed request", p.raw(bytes), |e| {
                matches!(e, AdapterError::Refused { .. })
            })?;
        }
        Ok("answered with a typed error, no crash".into())
    });
    let Some(&c) = normal.first() else {
        s.check("failure_handling", || {
            Err("not run: it needs a case with an expected result".into())
        });
        return;
    };
    let reference = p.run(c, &limits(), None);
    // Every failure below is followed by a normal call: nothing of it may remain.
    let again = |after: &str| -> Result<(), String> {
        let r = p.run(c, &limits(), None);
        if r == reference && r.is_ok() {
            Ok(())
        } else {
            Err(format!(
                "a call after {after} gives {}, before it {}",
                show(&r),
                show(&reference)
            ))
        }
    };
    let behind = |m: Vec<u8>| p.with_module(&m).map_err(|e| e.to_string());
    s.check("timeout", || {
        let limit = |e: &AdapterError| matches!(e, AdapterError::Limit(_));
        let mut l = limits();
        l.call.fuel = 1;
        expect("no fuel", p.run(c, &l, None), limit)?;
        l.call.fuel = u64::MAX;
        l.call.timeout_ms = LOOP_MS;
        let looping = behind(hostile::endless(p.export()))?;
        let t0 = Instant::now();
        expect("endless loop", looping.run(c, &l, None), limit)?;
        if t0.elapsed() > STOP_SLACK {
            return Err(format!("an endless loop ran for {:?}", t0.elapsed()));
        }
        again("a timeout")?;
        Ok("stopped by fuel and by the wall clock".into())
    });
    s.check("cancel", || {
        let cancelled = |e: &AdapterError| matches!(e, AdapterError::Cancelled);
        let set = Arc::new(AtomicBool::new(true));
        let r = p.run(c, &limits(), Some(&set));
        expect("cancelled before the call", r, cancelled)?;
        let flag = Arc::new(AtomicBool::new(false));
        let mut l = limits();
        l.call = Limits {
            fuel: u64::MAX,
            timeout_ms: STOP_SLACK.as_millis() as u64,
            ..l.call
        };
        let looping = behind(hostile::endless(p.export()))?;
        let raise = flag.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(LOOP_MS));
            raise.store(true, Ordering::Relaxed);
        });
        let r = looping.run(c, &l, Some(&flag));
        t.join().map_err(|_| "cancelling thread failed")?;
        expect("cancelled while running", r, cancelled)?;
        again("a cancellation")?;
        Ok("stopped before and during a call, no result returned".into())
    });
    s.check("retry_idempotent", || {
        for c in cases {
            let (a, b) = (p.run(c, &limits(), None), p.run(c, &limits(), None));
            if a != b {
                return Err(format!(
                    "case '{}' gives {}, repeated {}",
                    c.name,
                    show(&a),
                    show(&b)
                ));
            }
        }
        Ok("repeated calls give the same answer".into())
    });
    let bad_result = |e: &AdapterError| matches!(e, AdapterError::Result(_));
    s.check("malformed_result", || {
        for (what, bytes) in [
            ("not JSON", &b"garbage"[..]),
            ("no envelope", &b"{}"[..]),
            ("ill-typed value", &b"{\"ok\":{\"entities\":7}}"[..]),
        ] {
            let m = behind(hostile::answers(p.export(), bytes))?;
            expect(what, m.run(c, &limits(), None), bad_result)?;
        }
        let m = behind(hostile::points_to(p.export(), u32::MAX, 16))?;
        let r = m.run(c, &limits(), None);
        expect("result outside the guest memory", r, bad_result)?;
        again("a malformed result")?;
        Ok("refused, nothing of it is used".into())
    });
    s.check("oversized_result", || {
        let m = behind(hostile::points_to(p.export(), 0, hostile::LARGE))?;
        let r = m.run(c, &limits(), None);
        expect("oversized result", r, bad_result)?;
        again("an oversized result")?;
        Ok("refused".into())
    });
    s.check("cleanup", || match host::live_instances() {
        0 => Ok("no instance or memory is left after any call".into()),
        n => Err(format!("{n} instance(s) still alive")),
    });
}

/// Minimal hand-assembled modules that misbehave on purpose. Each exports `memory`, `cl_alloc`
/// and one `(i32, i32) -> i64` function.
mod hostile {
    /// Memory of 384 pages (24 MiB), so that an oversized result lies inside it.
    const PAGES: [u8; 2] = [0x80, 0x03];
    /// A result larger than any accepted one.
    pub const LARGE: u32 = 20 * 1024 * 1024;
    /// Where the input is written; results are placed far behind it.
    const INPUT_AT: i64 = 1024;
    const DATA_AT: u32 = 4 * 1024 * 1024;

    fn leb(mut v: usize) -> Vec<u8> {
        let mut out = vec![];
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(b);
                return out;
            }
            out.push(b | 0x80);
        }
    }

    fn sleb(mut v: i64) -> Vec<u8> {
        let mut out = vec![];
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if (v == 0 && b & 0x40 == 0) || (v == -1 && b & 0x40 != 0) {
                out.push(b);
                return out;
            }
            out.push(b | 0x80);
        }
    }

    fn section(out: &mut Vec<u8>, id: u8, body: &[u8]) {
        out.push(id);
        out.extend(leb(body.len()));
        out.extend_from_slice(body);
    }

    fn module(export: &str, code: &[u8], data: &[u8]) -> Vec<u8> {
        let mut m = b"\0asm\x01\0\0\0".to_vec();
        // (i32) -> i32 and (i32, i32) -> i64.
        let types = [2, 0x60, 1, 0x7f, 1, 0x7f, 0x60, 2, 0x7f, 0x7f, 1, 0x7e];
        section(&mut m, 1, &types);
        section(&mut m, 3, &[2, 0, 1]);
        section(&mut m, 5, &[1, 0, PAGES[0], PAGES[1]]);
        let mut exports = vec![3];
        for (name, kind, index) in [("memory", 2, 0), ("cl_alloc", 0, 0), (export, 0, 1)] {
            exports.extend(leb(name.len()));
            exports.extend_from_slice(name.as_bytes());
            exports.extend_from_slice(&[kind, index]);
        }
        section(&mut m, 7, &exports);
        let mut alloc = vec![0, 0x41];
        alloc.extend(sleb(INPUT_AT));
        alloc.push(0x0b);
        let mut function = vec![0];
        function.extend_from_slice(code);
        function.push(0x0b);
        let mut bodies = vec![2];
        for body in [alloc, function] {
            bodies.extend(leb(body.len()));
            bodies.extend(body);
        }
        section(&mut m, 10, &bodies);
        if !data.is_empty() {
            let mut d = vec![1, 0, 0x41];
            d.extend(sleb(i64::from(DATA_AT)));
            d.push(0x0b);
            d.extend(leb(data.len()));
            d.extend_from_slice(data);
            section(&mut m, 11, &d);
        }
        m
    }

    /// `loop br 0 end unreachable`
    pub fn endless(export: &str) -> Vec<u8> {
        module(export, &[0x03, 0x40, 0x0c, 0, 0x0b, 0x00], &[])
    }

    fn packed(ptr: u32, len: u32) -> Vec<u8> {
        let mut c = vec![0x42];
        c.extend(sleb(((u64::from(ptr) << 32) | u64::from(len)) as i64));
        c
    }

    /// Returns a pointer and length without writing anything.
    pub fn points_to(export: &str, ptr: u32, len: u32) -> Vec<u8> {
        module(export, &packed(ptr, len), &[])
    }

    /// Returns fixed bytes.
    pub fn answers(export: &str, bytes: &[u8]) -> Vec<u8> {
        module(export, &packed(DATA_AT, bytes.len() as u32), bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_modules_do_what_they_claim() {
        let l = Limits {
            timeout_ms: 50,
            fuel: u64::MAX,
            ..limits().call
        };
        let run = |m: Vec<u8>| {
            let m = host::compile(&m).unwrap_or_else(|e| panic!("{e}"));
            host::run_export(&m, &l, "f", Some(b"x"))
        };
        assert_eq!(run(hostile::answers("f", b"hello")).unwrap(), b"hello");
        assert!(run(hostile::endless("f")).unwrap_err().is_limit());
        assert!(run(hostile::points_to("f", u32::MAX, 16)).is_err());
        let large = run(hostile::points_to("f", 0, hostile::LARGE)).unwrap();
        assert_eq!(large.len(), hostile::LARGE as usize);
        assert_eq!(host::live_instances(), 0);
    }
}
