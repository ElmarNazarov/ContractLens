//! Typed host wrappers around a WASM artifact (CL-FR-29): a Python package (wasmtime) and an ES
//! module with TypeScript declarations (Node.js WebAssembly). Both call the same patched runtime
//! module; no transformation logic is generated in the host language (§6, §8.3).
//!
//! Limits and failures are the same in every host (docs/guides/artifact-abi.md): the module
//! declares at most [`crate::runtime::MAX_MEMORY_PAGES`] pages (64 MiB); inputs above that are
//! refused (`E_LIMIT`); Python meters fuel and interrupts calls after `TIMEOUT_S` through epoch
//! interruption (`E_LIMIT`), Node runs each call in a worker terminated after `LIMITS.timeoutMs`
//! (`E_LIMIT`); a refused allocation is `E_LIMIT`, any other trap `E_TRAP`, and a module with
//! imports, another ABI version or another IR digest `E_ABI`.
//!
//! 64-bit integers and decimals are exact everywhere: Python sends `int`/`Decimal` as exact JSON
//! numbers; the JS module encodes integer-typed `bigint`s or digit strings as JSON numbers,
//! returns integers beyond 2^53 as strings and decimals as exact strings.
//!
//! Each package ships its tests: a corpus of inputs with the reference interpreter's envelopes,
//! recorded at compile time (legal samples, rule-derived edges, invalid payloads, validated
//! witness inputs), replayed by `python -m unittest` / `node --test`.
use crate::corpus::{self, BackendCase};
use crate::{Endpoint, ProofStatus};
use contractlens_core::ir::TransformIr;
use contractlens_core::schema::Ty;
use serde_json::{Value as J, json};

/// Package metadata shared by both wrappers.
pub struct Meta<'a> {
    pub module: &'a str,
    pub proof: &'a ProofStatus,
    pub endpoint: Option<&'a Endpoint>,
    /// Parity corpus replayed by the generated package tests.
    pub corpus: &'a [BackendCase],
}

fn py_ident(s: &str) -> String {
    let mut o: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if o.is_empty() || o.starts_with(|c: char| c.is_ascii_digit()) {
        o.insert(0, '_');
    }
    o
}

fn py_str(s: &str) -> String {
    serde_json::to_string(s).expect("string")
}

/// Python literal of a JSON value (None/True/False, strings, numbers, lists, dicts).
fn py_lit(v: &J) -> String {
    match v {
        J::Null => "None".into(),
        J::Bool(true) => "True".into(),
        J::Bool(false) => "False".into(),
        J::Number(n) => n.to_string(),
        J::String(s) => py_str(s),
        J::Array(a) => format!("[{}]", a.iter().map(py_lit).collect::<Vec<_>>().join(", ")),
        J::Object(m) => format!(
            "{{{}}}",
            m.iter()
                .map(|(k, x)| format!("{}: {}", py_str(k), py_lit(x)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Python type expression; nested records are emitted into `defs` first.
fn py_ty(ty: &Ty, name: &str, defs: &mut Vec<String>) -> String {
    match ty {
        Ty::Bool => "bool".into(),
        Ty::Int { .. } => "int".into(),
        Ty::Decimal { .. } => "Decimal".into(),
        Ty::Enum { values } => format!(
            "Literal[{}]",
            values
                .iter()
                .map(|v| py_str(v))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Ty::String { .. } | Ty::Identifier { .. } | Ty::Timestamp { .. } | Ty::Date => "str".into(),
        Ty::Vector { item, .. } => format!("list[{}]", py_ty(item, &format!("{name}_item"), defs)),
        Ty::Record { fields, .. } => {
            let mut items = vec![];
            for f in fields {
                if matches!(f.ty, Ty::Opaque { .. }) {
                    continue;
                }
                let mut t = py_ty(&f.ty, &format!("{name}_{}", py_ident(&f.name)), defs);
                if f.nullable {
                    t = format!("Optional[{t}]");
                }
                if !f.required {
                    t = format!("NotRequired[{t}]");
                }
                items.push(format!("    {}: {t},", py_str(&f.name)));
            }
            defs.push(format!(
                "{name} = TypedDict({}, {{\n{}\n}})\n",
                py_str(name),
                items.join("\n")
            ));
            name.into()
        }
        Ty::Nullable { of } => format!("Optional[{}]", py_ty(of, name, defs)),
        Ty::TaggedUnion {
            discriminator,
            cases,
        } => {
            let alts: Vec<String> = cases
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    // The index keeps names apart when two tags differ only in punctuation.
                    let name = format!("{name}_{i}_{}", py_ident(&c.tag));
                    match Ty::union_case_record(discriminator, c) {
                        Some(t) => py_ty(&t, &name, defs),
                        None => "Any".into(),
                    }
                })
                .collect();
            format!("Union[{}]", alts.join(", "))
        }
        _ => "Any".into(),
    }
}

fn endpoint_json(e: Option<&Endpoint>) -> J {
    match e {
        Some(e) => {
            json!({"method": e.method, "path": e.path, "headers": e.headers, "idempotencyKey": e.idempotency_key, "declared": true})
        }
        None => {
            json!({"method": "POST", "path": "/", "headers": {}, "idempotencyKey": true, "declared": false})
        }
    }
}

fn status_note(p: &ProofStatus) -> String {
    match &p.verified_result {
        Some(r) => format!(
            "verified (result {r}) when generated; re-check with `contractlens gate` after any change"
        ),
        None => "UNVERIFIED build: no verified result for this IR (compiled with --allow-unverified or a policy that does not require one)".into(),
    }
}

/// Corpus lines for the Python package (cases it can issue exactly through its public API).
fn py_corpus(cases: &[BackendCase]) -> String {
    let mut s = String::new();
    for c in cases {
        if !c.wrapper || !corpus::python_representable(&c.input) {
            continue;
        }
        let line = json!({"fn": c.func, "label": c.label, "input": c.input, "expect": c.expect});
        s.push_str(&contractlens_core::value::canonical_json(&line));
        s.push('\n');
    }
    s
}

fn js_corpus(ir: &TransformIr, cases: &[BackendCase]) -> String {
    let mut s = String::new();
    for c in cases {
        if !c.wrapper {
            continue;
        }
        let Some((input, expect)) = corpus::js_case(ir, c) else {
            continue;
        };
        let line = json!({"fn": c.func, "label": c.label, "input": input, "expect": expect});
        s.push_str(&contractlens_core::value::canonical_json(&line));
        s.push('\n');
    }
    s
}

const PY_INIT: &str = r#""""Generated by ContractLens @@VER@@. Do not edit.

Mapping IR digest: @@DIGEST@@
Semantics: @@SEM@@
Proof status: @@STATUS_NOTE@@

Every call runs the patched ContractLens runtime module (runtime.wasm) in a fresh wasmtime
instance without imports: fuel, memory (MEMORY_PAGES) and wall-clock (TIMEOUT_S) limits raise
ContractLensError("E_LIMIT"), other traps "E_TRAP", a module that is not the expected artifact
"E_ABI". Pass decimals as decimal.Decimal (or exact strings) and integers as int: both are sent
as exact JSON numbers.
"""
from __future__ import annotations

import hashlib
import json
import threading
import time
from dataclasses import dataclass
from decimal import Decimal
from importlib import resources
from typing import Any, Literal, NotRequired, Optional, Protocol, TypedDict, Union, cast

import wasmtime

ABI_VERSION = @@ABI@@
IR_DIGEST = @@DIGEST_S@@
SEMANTICS = @@SEM_S@@
PACKAGE_VERSION = @@PKGVER_S@@
# Proof status of IR_DIGEST when this package was generated: "verified" (VERIFIED_RESULT names
# the stored verification result) or "unverified". It does not follow later drift of the
# mapping, schemas or toolchain: `contractlens gate` and the compile record are authoritative.
PROOF_STATUS = @@STATUS_S@@
VERIFIED_RESULT: Optional[str] = @@RESULT_S@@
# Limits (the same in every host, see docs/guides/artifact-abi.md).
FUEL = 2_000_000_000
MEMORY_PAGES = @@PAGES@@
TIMEOUT_S = 10.0
_TICK_S = 0.01


class ContractLensError(Exception):
    """A typed error of the mapping (domain guard, inexact conversion, ...) or of the sandbox."""

    def __init__(self, code: str, at: str, message: str) -> None:
        super().__init__(f"{code} at {at or '/'}: {message}")
        self.code, self.at, self.message = code, at, message


@@DEFS@@

def _encode(o: Any) -> str:
    """Canonical exact JSON: sorted keys, ints and Decimals as exact numbers, no NaN/Infinity."""
    if o is None:
        return "null"
    if o is True:
        return "true"
    if o is False:
        return "false"
    if isinstance(o, int):
        return str(o)
    if isinstance(o, Decimal):
        if not o.is_finite():
            raise ContractLensError("E_INPUT", "", f"{o} is not a finite decimal")
        return format(o, "f")
    if isinstance(o, float):
        if o != o or o in (float("inf"), float("-inf")):
            raise ContractLensError("E_INPUT", "", f"{o} is not a finite number")
        return json.dumps(o)
    if isinstance(o, str):
        return json.dumps(o, ensure_ascii=False)
    if isinstance(o, dict):
        items = sorted(((str(k), v) for k, v in o.items()), key=lambda kv: kv[0])
        return "{" + ",".join(json.dumps(k, ensure_ascii=False) + ":" + _encode(v) for k, v in items) + "}"
    if isinstance(o, (list, tuple)):
        return "[" + ",".join(_encode(v) for v in o) + "]"
    raise ContractLensError("E_INPUT", "", f"{type(o).__name__} is not JSON serializable")


def canonical_json(value: Any) -> bytes:
    """Canonical UTF-8 JSON bytes of a value (the request body and the complement store key)."""
    return _encode(value).encode("utf-8")


class _Runtime:
    def __init__(self) -> None:
        cfg = wasmtime.Config()
        cfg.consume_fuel = True
        cfg.epoch_interruption = True
        self.engine = wasmtime.Engine(cfg)
        wasm = resources.files(__package__).joinpath("runtime.wasm").read_bytes()
        self.module = wasmtime.Module(self.engine, wasm)
        if len(self.module.imports) != 0:
            raise ContractLensError("E_ABI", "", "artifact must not import host functions")
        threading.Thread(target=self._tick, name="contractlens-epoch", daemon=True).start()
        info = self.invoke("cl_info", None)
        if not isinstance(info, dict) or info.get("abiVersion") != ABI_VERSION or info.get("irDigest") != IR_DIGEST:
            got = (info.get("abiVersion"), info.get("irDigest")) if isinstance(info, dict) else info
            raise ContractLensError("E_ABI", "", f"runtime.wasm reports {got}, expected ABI {ABI_VERSION} and IR {IR_DIGEST}")

    def _tick(self) -> None:
        while True:
            time.sleep(_TICK_S)
            self.engine.increment_epoch()

    def _store(self) -> wasmtime.Store:
        store = wasmtime.Store(self.engine)
        store.set_fuel(FUEL)
        store.set_limits(memory_size=MEMORY_PAGES * 65536)
        store.set_epoch_deadline(int(TIMEOUT_S / _TICK_S) + 1)
        return store

    @staticmethod
    def _func(ex: Any, name: str) -> wasmtime.Func:
        f = ex[name]
        if not isinstance(f, wasmtime.Func):
            raise ContractLensError("E_ABI", "", f"export {name} is not a function")
        return f

    @staticmethod
    def _memory(ex: Any) -> wasmtime.Memory:
        m = ex["memory"]
        if not isinstance(m, wasmtime.Memory):
            raise ContractLensError("E_ABI", "", "export memory is not a memory")
        return m

    def _classify(self, store: wasmtime.Store, inst: Optional[wasmtime.Instance], e: wasmtime.Trap) -> ContractLensError:
        code = e.trap_code
        if code == wasmtime.TrapCode.OUT_OF_FUEL:
            return ContractLensError("E_LIMIT", "", f"fuel budget {FUEL} exhausted")
        if code == wasmtime.TrapCode.INTERRUPT:
            return ContractLensError("E_LIMIT", "", f"call exceeded {TIMEOUT_S} s")
        if inst is not None:
            try:
                store.set_fuel(1_000_000)
                store.set_epoch_deadline(100)
                if self._func(inst.exports(store), "cl_oom")(store):
                    return ContractLensError("E_LIMIT", "", f"guest needed more than {MEMORY_PAGES * 65536} bytes of memory")
            except Exception:  # noqa: BLE001 - diagnostics only; the trap below is reported
                pass
        return ContractLensError("E_TRAP", "", str(e))

    def invoke(self, fn: str, data: Optional[bytes]) -> Any:
        if data is not None and len(data) > MEMORY_PAGES * 65536:
            raise ContractLensError("E_LIMIT", "", "input larger than the memory limit")
        store = self._store()
        inst: Optional[wasmtime.Instance] = None
        try:
            inst = wasmtime.Instance(store, self.module, [])
            ex = inst.exports(store)
            mem = self._memory(ex)
            if data is None:
                packed = self._func(ex, fn)(store)
            else:
                ptr = self._func(ex, "cl_alloc")(store, len(data))
                mem.write(store, data, ptr)
                packed = self._func(ex, fn)(store, ptr, len(data))
            packed &= 0xFFFFFFFFFFFFFFFF
            p, n = packed >> 32, packed & 0xFFFFFFFF
            if p + n > mem.data_len(store):
                raise ContractLensError("E_ABI", "", "result lies outside the module memory")
            text = bytes(mem.read(store, p, p + n))
        except wasmtime.Trap as e:
            raise self._classify(store, inst, e) from None
        except wasmtime.WasmtimeError as e:
            raise ContractLensError("E_TRAP", "", str(e)) from None
        return json.loads(text, parse_float=Decimal)

    def call(self, fn: str, payload: Any) -> Any:
        out = self.invoke(fn, canonical_json(payload))
        if "error" in out:
            e = out["error"]
            raise ContractLensError(e.get("code", ""), e.get("at", ""), e.get("message", ""))
        return out["ok"]


_RT: Optional[_Runtime] = None
_RT_LOCK = threading.Lock()


def _rt() -> _Runtime:
    global _RT
    with _RT_LOCK:
        if _RT is None:
            _RT = _Runtime()
        return _RT


def info() -> dict[str, Any]:
    """`cl_info` of the bundled module: abiVersion, irDigest, semantics, mode, hasInverse."""
    return dict(_rt().invoke("cl_info", None))


def forward(value: @@SRC@@) -> @@TGT@@:
    """@@FWD_DOC@@"""
    return cast("@@TGT@@", _rt().call("cl_forward", value))
@@BACKWARD@@

# ---------------------------------------------------------------- pure request builder

# Target endpoint the request builder targets (`contractlens compile --endpoint FILE`); when
# "declared" is false this is the generic builder: POST to "/" with the canonical body.
ENDPOINT: dict[str, Any] = @@ENDPOINT@@
_PATH_SAFE = frozenset("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")


@dataclass(frozen=True)
class Request:
    method: str
    path: str
    headers: tuple[tuple[str, str], ...]
    body: bytes


def _pct(s: str) -> str:
    return "".join(c if c in _PATH_SAFE else "".join(f"%{b:02X}" for b in c.encode("utf-8")) for c in s)


def build_request(target: @@TGT@@, path: Optional[str] = None, method: Optional[str] = None) -> Request:
    """Pure request builder (no I/O): the HTTP request that delivers one mapped target payload.

    The body is canonical exact JSON; `{field}` in the path is replaced by the percent-encoded
    top-level target field; the idempotency key is the SHA-256 of the body, so a retried delivery
    is recognisable. Credentials are never generated: the caller adds them when sending."""
    body = canonical_json(target)
    p = path if path is not None else str(ENDPOINT["path"])
    for k, v in (target.items() if isinstance(target, dict) else []):
        if f"{{{k}}}" in p and isinstance(v, (str, int)) and not isinstance(v, bool):
            p = p.replace(f"{{{k}}}", _pct(str(v)))
    headers = [("Content-Type", "application/json")]
    headers += sorted((str(k), str(v)) for k, v in dict(ENDPOINT["headers"]).items())
    if ENDPOINT["idempotencyKey"]:
        headers.append(("Idempotency-Key", hashlib.sha256(body).hexdigest()))
    return Request(method or str(ENDPOINT["method"]), p, tuple(headers), body)
"#;

const PY_LENS: &str = r#"

# ---------------------------------------------------------------- lens and complement store

# Source path of the entity key the complement is bound to (None: the mapping declares none).
COMPLEMENT_KEY: Optional[list[str]] = @@KEY@@
COMPLEMENT_TTL_S: Optional[int] = @@TTL@@


def lens_get(value: @@SRC@@, version: int, created_at: int) -> tuple[@@TGT@@, str]:
    """Lens get: the view and an opaque complement snapshot bound to the entity key, mapping
    revision, version and creation time. Persisting it is the caller's policy."""
    out = _rt().call("cl_lens_get", {"source": value, "version": version, "createdAt": created_at})
    return out["view"], out["snapshot"]


def lens_put(
    view: @@TGT@@,
    snapshot: Optional[str],
    expected_version: Optional[int] = None,
    now: Optional[int] = None,
) -> @@SRC@@:
    """Lens put: rebuild the source from an updated view and the snapshot from lens_get.
    `now` (Unix seconds, the unit of created_at and ttlSeconds) defaults to the current time
    so that the complement TTL is always enforced; pass it explicitly to override.
    Raises ContractLensError (E_COMPLEMENT_MISSING / _STALE / _TAMPERED / _EXPIRED)."""
    if now is None:
        now = int(time.time())
    payload = {"view": view, "snapshot": snapshot, "expectedVersion": expected_version, "now": now}
    return _rt().call("cl_lens_put", payload)


@dataclass(frozen=True)
class StoredComplement:
    """What a complement store holds for one entity key."""

    snapshot: str
    version: int


@dataclass(frozen=True)
class ComplementUpdatePlan:
    """A change the caller may apply to its complement store; nothing is written by this
    package. `expected_version` is the compare-and-set precondition (None: the key must be
    absent); `delete` removes the entry (e.g. after its TTL expired: the inverse is then
    unavailable for this entity)."""

    key: str
    expected_version: Optional[int]
    new_version: Optional[int]
    snapshot: Optional[str]
    delete: bool = False
    reason: str = ""


class ComplementStore(Protocol):
    """Caller-provided, scoped complement store (spec 8.4). Implementations decide encryption,
    retention and access control; compare_and_set must be atomic."""

    def get(self, key: str) -> Optional[StoredComplement]: ...

    def compare_and_set(self, key: str, expected_version: Optional[int], plan: ComplementUpdatePlan) -> bool: ...


class InMemoryComplementStore:
    """Process-local store for tests and examples (no persistence, no encryption)."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._data: dict[str, StoredComplement] = {}

    def get(self, key: str) -> Optional[StoredComplement]:
        with self._lock:
            return self._data.get(key)

    def compare_and_set(self, key: str, expected_version: Optional[int], plan: ComplementUpdatePlan) -> bool:
        with self._lock:
            cur = self._data.get(key)
            if (cur.version if cur is not None else None) != expected_version:
                return False
            if plan.delete:
                self._data.pop(key, None)
            else:
                assert plan.snapshot is not None and plan.new_version is not None
                self._data[key] = StoredComplement(plan.snapshot, plan.new_version)
            return True


class ComplementConflict(ContractLensError):
    """The store's compare-and-set precondition failed: another writer changed the entry."""

    def __init__(self, plan: ComplementUpdatePlan) -> None:
        super().__init__("E_COMPLEMENT_CONFLICT", "/complement", f"complement for {plan.key} changed concurrently (expected version {plan.expected_version})")
        self.plan = plan


class ComplementExpired(ContractLensError):
    """The stored snapshot exceeded its TTL: the inverse is unavailable for this entity. `plan`
    deletes the expired entry when applied."""

    def __init__(self, err: ContractLensError, plan: ComplementUpdatePlan) -> None:
        super().__init__(err.code, err.at, err.message)
        self.plan = plan


def complement_key(key_value: Any) -> str:
    """Store key of an entity: canonical JSON of its key value."""
    return _encode(key_value)


def _key_of(source: Any) -> str:
    if COMPLEMENT_KEY is None:
        raise ContractLensError("E_COMPLEMENT_UNBOUND", "/complement", "the mapping declares no complement key; store-backed helpers need one")
    v: Any = source
    for k in COMPLEMENT_KEY:
        v = v.get(k) if isinstance(v, dict) else None
    return complement_key(v)


def lens_get_plan(store: ComplementStore, value: @@SRC@@, now: Optional[int] = None) -> tuple[@@TGT@@, ComplementUpdatePlan]:
    """Get through a store: the view and the plan that records the new snapshot (version + 1)."""
    key = _key_of(value)
    cur = store.get(key)
    version = cur.version + 1 if cur is not None else 1
    view, snap = lens_get(value, version, int(time.time()) if now is None else now)
    return view, ComplementUpdatePlan(key, cur.version if cur is not None else None, version, snap, False, "get")


def lens_put_plan(store: ComplementStore, view: @@TGT@@, key_value: Any, now: Optional[int] = None) -> tuple[@@SRC@@, ComplementUpdatePlan]:
    """Put through a store: rebuild the source from `view` and the stored snapshot of entity
    `key_value`, always checking the stored version (fail closed), and return the plan that
    stores the new snapshot computed by the same runtime (lens get of the result)."""
    key = complement_key(key_value)
    cur = store.get(key)
    t = int(time.time()) if now is None else now
    try:
        src = lens_put(view, cur.snapshot if cur is not None else None, cur.version if cur is not None else None, t)
    except ContractLensError as e:
        if e.code == "E_COMPLEMENT_EXPIRED" and cur is not None:
            raise ComplementExpired(e, ComplementUpdatePlan(key, cur.version, None, None, True, "TTL expired: the inverse is unavailable for this entity")) from None
        raise
    assert cur is not None  # lens_put fails with E_COMPLEMENT_MISSING otherwise
    _, snap = lens_get(src, cur.version + 1, t)
    return src, ComplementUpdatePlan(key, cur.version, cur.version + 1, snap, False, "put")


def apply_plan(store: ComplementStore, plan: ComplementUpdatePlan) -> None:
    """Apply a plan with compare-and-set; raises ComplementConflict when another writer won."""
    if not store.compare_and_set(plan.key, plan.expected_version, plan):
        raise ComplementConflict(plan)
"#;

const PY_BACKWARD: &str = r#"

def backward(value: @@TGT@@) -> @@SRC@@:
    """@@BWD_DOC@@"""
    return cast("@@SRC@@", _rt().call("cl_backward", {"target": value}))
"#;

const PY_TEST: &str = r#""""Generated by ContractLens: replays the parity corpus through this package.

corpus.jsonl holds inputs (legal samples, rule-derived edges, invalid payloads, validated witness
inputs) with the reference interpreter's envelope for each, recorded at compile time. Every case
must give the same value (exactly: Decimal digits, int vs bool) or the same typed error
(code, at, message). Run: python -m unittest discover -s tests
"""
import json
import unittest
from decimal import Decimal
from pathlib import Path

import @@MODULE@@ as m

CASES = [
    json.loads(line, parse_float=Decimal)
    for line in (Path(__file__).parent / "corpus.jsonl").read_text(encoding="utf-8").splitlines()
    if line.strip()
]


def same(a, b):
    if type(a) is not type(b):
        return False
    if isinstance(a, dict):
        return a.keys() == b.keys() and all(same(a[k], b[k]) for k in a)
    if isinstance(a, list):
        return len(a) == len(b) and all(same(x, y) for x, y in zip(a, b))
    if isinstance(a, Decimal):
        return str(a) == str(b)
    return a == b


def run(case):
    fn, x = case["fn"], case["input"]
    if fn == "forward":
        return m.forward(x)
    if fn == "backward":
        return m.backward(x["target"])
    if fn == "lens_get":
        view, snapshot = m.lens_get(x["source"], x["version"], x["createdAt"])
        return {"view": view, "snapshot": snapshot}
    if fn == "lens_put":
        return m.lens_put(x["view"], x.get("snapshot"), x.get("expectedVersion"), x["now"])
    raise AssertionError(f"unknown function {fn}")


class Parity(unittest.TestCase):
    def test_corpus_matches_interpreter(self):
        bad = []
        for case in CASES:
            try:
                got = {"ok": run(case)}
            except m.ContractLensError as e:
                got = {"error": {"code": e.code, "at": e.at, "message": e.message}}
            if not same(got, case["expect"]):
                bad.append(f"{case['fn']} {case['label']}: got {got!r}, want {case['expect']!r}")
        print(f"python parity: {len(CASES)} cases, {len(bad)} mismatches")
        self.assertEqual(bad, [], "\n".join(bad[:20]))

    def test_module_identity(self):
        i = m.info()
        self.assertEqual(i["abiVersion"], m.ABI_VERSION)
        self.assertEqual(i["irDigest"], m.IR_DIGEST)


if __name__ == "__main__":
    unittest.main()
"#;

fn fill(t: &str, pairs: &[(&str, String)]) -> String {
    let mut s = t.to_string();
    for (k, v) in pairs {
        s = s.replace(k, v);
    }
    s
}

pub fn python_package(ir: &TransformIr, meta: &Meta) -> Vec<(String, Vec<u8>)> {
    let module = meta.module;
    let mut defs = vec![];
    let src = py_ty(&ir.source, "Source", &mut defs);
    let tgt = py_ty(&ir.target, "Target", &mut defs);
    let has_inv = ir.inverse.is_some();
    let lens = has_inv && ir.complement.is_some();
    let verified = meta.proof.verified_result.is_some();
    let fwd_doc = if verified {
        "Run the verified mapping (domain guard, transform, target validation)."
    } else {
        "Run the mapping (domain guard, transform, target validation). UNVERIFIED build: no verified result for this IR."
    };
    let bwd_doc = if verified {
        "Verified inverse (bijective mode)."
    } else {
        "Inverse (bijective mode). UNVERIFIED build: no verified result for this IR."
    };
    let common = vec![
        ("@@SRC@@", src.clone()),
        ("@@TGT@@", tgt.clone()),
        ("@@BWD_DOC@@", bwd_doc.to_string()),
    ];
    let backward = if lens {
        let c = ir.complement.as_ref().expect("complement");
        let mut v = common.clone();
        v.push((
            "@@KEY@@",
            c.key
                .as_ref()
                .map(|k| py_lit(&json!(k)))
                .unwrap_or_else(|| "None".into()),
        ));
        v.push((
            "@@TTL@@",
            c.ttl_seconds
                .map(|t| t.to_string())
                .unwrap_or_else(|| "None".into()),
        ));
        fill(PY_LENS, &v)
    } else if has_inv {
        fill(PY_BACKWARD, &common)
    } else {
        String::new()
    };
    let mut v = common;
    v.extend([
        ("@@VER@@", contractlens_core::COMPILER_VERSION.to_string()),
        ("@@DIGEST_S@@", py_str(&ir.digest())),
        ("@@DIGEST@@", ir.digest()),
        ("@@SEM_S@@", py_str(&ir.semantics)),
        ("@@SEM@@", ir.semantics.clone()),
        ("@@ABI@@", crate::abi::ABI_VERSION.to_string()),
        ("@@PKGVER_S@@", py_str(&crate::package_version(ir))),
        ("@@STATUS_S@@", py_str(meta.proof.label())),
        ("@@STATUS_NOTE@@", status_note(meta.proof)),
        (
            "@@RESULT_S@@",
            meta.proof
                .verified_result
                .as_deref()
                .map(py_str)
                .unwrap_or_else(|| "None".into()),
        ),
        ("@@PAGES@@", crate::runtime::MAX_MEMORY_PAGES.to_string()),
        ("@@DEFS@@", defs.join("\n")),
        ("@@FWD_DOC@@", fwd_doc.to_string()),
        ("@@ENDPOINT@@", py_lit(&endpoint_json(meta.endpoint))),
    ]);
    // The backward/lens block is spliced in after the other placeholders are filled.
    let init = fill(PY_INIT, &v).replace("@@BACKWARD@@", &backward);
    let pyproject = format!(
        "[build-system]\nrequires = [\"setuptools>=61\"]\nbuild-backend = \"setuptools.build_meta\"\n\n[project]\nname = \"{}\"\nversion = \"{}\"\ndescription = \"ContractLens generated mapping {} ({})\"\nrequires-python = \">=3.11\"\ndependencies = [\"wasmtime>=20\"]\n\n[tool.setuptools]\npackages = [\"{module}\"]\n\n[tool.setuptools.package-data]\n\"{module}\" = [\"runtime.wasm\", \"py.typed\"]\n",
        module.replace('_', "-"),
        crate::package_version(ir),
        ir.digest(),
        meta.proof.label(),
    );
    vec![
        (format!("python/{module}/__init__.py"), init.into_bytes()),
        (format!("python/{module}/py.typed"), vec![]),
        ("python/pyproject.toml".into(), pyproject.into_bytes()),
        (
            "python/tests/test_corpus.py".into(),
            fill(PY_TEST, &[("@@MODULE@@", module.to_string())]).into_bytes(),
        ),
        (
            "python/tests/corpus.jsonl".into(),
            py_corpus(meta.corpus).into_bytes(),
        ),
    ]
}

fn ts_ty(ty: &Ty, indent: usize) -> String {
    match ty {
        Ty::Bool => "boolean".into(),
        Ty::Int { .. } => "Int64".into(),
        Ty::Decimal { .. } => "string".into(),
        Ty::Enum { values } => values
            .iter()
            .map(|v| py_str(v))
            .collect::<Vec<_>>()
            .join(" | "),
        Ty::String { .. } | Ty::Identifier { .. } | Ty::Timestamp { .. } | Ty::Date => {
            "string".into()
        }
        Ty::Vector { item, .. } => format!("Array<{}>", ts_ty(item, indent)),
        Ty::Nullable { of } => format!("{} | null", ts_ty(of, indent)),
        Ty::TaggedUnion {
            discriminator,
            cases,
        } => cases
            .iter()
            .map(|c| match Ty::union_case_record(discriminator, c) {
                Some(t) => ts_ty(&t, indent),
                None => "unknown".into(),
            })
            .collect::<Vec<_>>()
            .join(" | "),
        Ty::Record { fields, .. } => {
            let pad = "  ".repeat(indent + 1);
            let mut s = String::from("{\n");
            for f in fields {
                if matches!(f.ty, Ty::Opaque { .. }) {
                    continue;
                }
                let mut t = ts_ty(&f.ty, indent + 1);
                if f.nullable {
                    t = format!("{t} | null");
                }
                s.push_str(&format!(
                    "{pad}{}{}: {t};\n",
                    py_str(&f.name),
                    if f.required { "" } else { "?" }
                ));
            }
            s.push_str(&"  ".repeat(indent));
            s.push('}');
            s
        }
        _ => "unknown".into(),
    }
}

/// Compact type shape for the exact JSON encoder of the JS module: `"i"` integer, `"d"`
/// decimal, `{"f": {...}}` record, `["v", item]` list, `{"u": discriminator, "c": {tag:
/// record}}` tagged union, `0` anything else.
fn js_shape(ty: &Ty) -> J {
    match ty {
        Ty::Int { .. } => json!("i"),
        Ty::Decimal { .. } => json!("d"),
        Ty::Record { fields, .. } => {
            let f: serde_json::Map<String, J> = fields
                .iter()
                .map(|f| (f.name.clone(), js_shape(&f.ty)))
                .collect();
            json!({ "f": f })
        }
        Ty::Vector { item, .. } => json!(["v", js_shape(item)]),
        Ty::Nullable { of } => js_shape(of),
        Ty::TaggedUnion {
            discriminator,
            cases,
        } => {
            let c: serde_json::Map<String, serde_json::Value> = cases
                .iter()
                .map(|c| (c.tag.clone(), js_shape(&c.ty)))
                .collect();
            json!({ "u": discriminator, "c": c })
        }
        _ => json!(0),
    }
}

const TS_DTS: &str = r#"// Generated by ContractLens @@VER@@. Do not edit.
// Proof status: @@STATUS_NOTE@@
// Decimals are exact strings. Integers (64-bit) are accepted as a safe JS number, a bigint or
// a decimal-digit string; results carry them as a number when |x| <= 2^53 - 1 and as a
// decimal-digit string beyond that, so results round-trip exactly. A JS number that is not a
// safe integer is refused (E_DOMAIN) because it has already lost precision.
export type Int64 = number | bigint | string;
export declare const ABI_VERSION: number;
export declare const IR_DIGEST: string;
export declare const SEMANTICS: string;
export declare const PACKAGE_VERSION: string;
/** "verified" or "unverified" when generated; does not follow later drift (see `contractlens gate`). */
export declare const PROOF_STATUS: "verified" | "unverified";
export declare const VERIFIED_RESULT: string | null;
/** Every call runs in a worker thread terminated after `timeoutMs` (E_LIMIT); the module's
 * linear memory is capped at `memoryBytes` by the engine (a refused allocation is E_LIMIT),
 * inputs larger than that are refused (E_LIMIT), other traps are E_TRAP. */
export declare const LIMITS: { timeoutMs: number; readonly memoryBytes: number };
export declare class ContractLensError extends Error {
  readonly code: string;
  readonly at: string;
  /** The error message without the "<code> at <path>: " prefix. */
  readonly detail: string;
}
export type Source = @@SRC@@;
export type Target = @@TGT@@;
/** @@FWD_DOC@@ */
export declare function forward(value: Source): Target;
/** `cl_info` of the bundled module. */
export declare function info(): { abiVersion: number; irDigest: string; semantics: string; mode: string; hasInverse: boolean };
export interface Request {
  method: string;
  path: string;
  headers: Array<[string, string]>;
  body: Uint8Array;
}
/** Declared target endpoint of the pure request builder (`declared: false`: generic POST "/"). */
export declare const ENDPOINT: { method: string; path: string; headers: Record<string, string>; idempotencyKey: boolean; declared: boolean };
/** Canonical exact JSON text (sorted keys, exact integers and decimals). */
export declare function canonicalJson(value: unknown, shape?: "source" | "target"): string;
/** Pure request builder (no I/O): canonical body, `{field}` path parameters, idempotency key = SHA-256 of the body. */
export declare function buildRequest(target: Target, path?: string, method?: string): Request;
@@BWD@@"#;

const TS_DTS_LENS: &str = r#"/** Lens get: the view and an opaque complement snapshot bound to entity key, mapping revision and version. */
export declare function lensGet(value: Source, version: number, createdAt: number): { view: Target; snapshot: string };
/** Lens put: fails with E_COMPLEMENT_MISSING / _STALE / _TAMPERED / _EXPIRED. `now` (Unix seconds) defaults to the current time, so the complement TTL is always enforced. */
export declare function lensPut(view: Target, snapshot: string | null, expectedVersion?: number | null, now?: number): Source;
export declare const COMPLEMENT_KEY: string[] | null;
export declare const COMPLEMENT_TTL_S: number | null;
export interface StoredComplement {
  snapshot: string;
  version: number;
}
/** A change the caller may apply to its store; this package never writes one itself. */
export interface ComplementUpdatePlan {
  key: string;
  expectedVersion: number | null;
  newVersion: number | null;
  snapshot: string | null;
  delete: boolean;
  reason: string;
}
/** Caller-provided, scoped complement store (spec 8.4); compareAndSet must be atomic. */
export interface ComplementStore {
  get(key: string): StoredComplement | null;
  compareAndSet(key: string, expectedVersion: number | null, plan: ComplementUpdatePlan): boolean;
}
export declare class InMemoryComplementStore implements ComplementStore {
  get(key: string): StoredComplement | null;
  compareAndSet(key: string, expectedVersion: number | null, plan: ComplementUpdatePlan): boolean;
}
/** Thrown by lensPutPlan when the stored snapshot expired; `plan` deletes it. */
export declare class ComplementExpired extends ContractLensError {
  readonly plan: ComplementUpdatePlan;
}
export declare function complementKey(keyValue: unknown): string;
export declare function lensGetPlan(store: ComplementStore, value: Source, now?: number): { view: Target; plan: ComplementUpdatePlan };
export declare function lensPutPlan(store: ComplementStore, view: Target, keyValue: unknown, now?: number): { source: Source; plan: ComplementUpdatePlan };
/** Compare-and-set; throws ContractLensError E_COMPLEMENT_CONFLICT when another writer won. */
export declare function applyPlan(store: ComplementStore, plan: ComplementUpdatePlan): void;
"#;

const TS_JS: &str = r#"// Generated by ContractLens @@VER@@. Do not edit.
// Proof status: @@STATUS_NOTE@@
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { Worker, MessageChannel, receiveMessageOnPort } from "node:worker_threads";

export const ABI_VERSION = @@ABI@@;
export const IR_DIGEST = @@DIGEST_S@@;
export const SEMANTICS = @@SEM_S@@;
export const PACKAGE_VERSION = @@PKGVER_S@@;
export const PROOF_STATUS = @@STATUS_S@@;
export const VERIFIED_RESULT = @@RESULT_S@@;

export class ContractLensError extends Error {
  constructor(code, at, message) {
    super(`${code} at ${at || "/"}: ${message}`);
    this.code = code;
    this.at = at;
    this.detail = message;
  }
}

// Limits: the module declares at most @@PAGES@@ pages (@@MIB@@ MiB) of linear memory, enforced by
// the engine; each call runs in a worker thread that is terminated after LIMITS.timeoutMs.
export const LIMITS = { timeoutMs: 10000, memoryBytes: @@PAGES@@ * 65536 };

const WASM = readFileSync(new URL("./runtime.wasm", import.meta.url));
const MODULE = new WebAssembly.Module(WASM);
if (WebAssembly.Module.imports(MODULE).length !== 0) throw new ContractLensError("E_ABI", "", "artifact must not import host functions");

// Type shapes: "i" integer, "d" decimal, {f: fields} record, ["v", item] list, {u: tag, c: cases} tagged union, 0 other.
const SHAPES = @@SHAPES@@;

// Field shapes of an object value: those of the active case for a tagged union.
function fieldsOf(v, shape) {
  if (shape && shape.u !== undefined) {
    const tag = Object.hasOwn(v, shape.u) ? v[shape.u] : undefined;
    shape = typeof tag === "string" && Object.hasOwn(shape.c, tag) ? shape.c[tag] : 0;
  }
  return shape && shape.f ? shape.f : {};
}

const INT = /^-?(0|[1-9][0-9]*)$/;
const DEC = /^-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?$/;

function cmpKeys(a, b) {
  // Code point order (the order of the canonical JSON in every ContractLens host).
  const x = Array.from(a, (c) => c.codePointAt(0)), y = Array.from(b, (c) => c.codePointAt(0));
  for (let i = 0; i < Math.min(x.length, y.length); i++) if (x[i] !== y[i]) return x[i] - y[i];
  return x.length - y.length;
}

// Exact JSON encoder: integer-typed bigint or decimal-digit strings become JSON numbers; with
// `raw`, decimal-typed exact strings become JSON numbers too (canonical request bodies).
function encode(v, shape, at, raw) {
  if (v === null || v === undefined) return "null";
  if (typeof v.toJSON === "function") v = v.toJSON();
  if (typeof v === "bigint") return v.toString();
  if (shape === "i") {
    if (typeof v === "string" && INT.test(v)) return v;
    if (typeof v === "number" && Number.isInteger(v) && !Number.isSafeInteger(v))
      throw new ContractLensError("E_DOMAIN", at, "integer beyond 2^53 is not exact as a JS number; pass a bigint or a decimal string");
  }
  if (raw && shape === "d" && typeof v === "string" && DEC.test(v)) return v;
  if (typeof v === "number" && !Number.isFinite(v)) throw new ContractLensError("E_INPUT", at, `${v} is not a finite number`);
  if (Array.isArray(v)) {
    const item = Array.isArray(shape) ? shape[1] : 0;
    return "[" + v.map((x, i) => encode(x, item, `${at}[${i}]`, raw)).join(",") + "]";
  }
  if (typeof v === "object") {
    const f = fieldsOf(v, shape);
    const parts = [];
    for (const k of Object.keys(v).sort(cmpKeys)) {
      const x = v[k];
      if (x === undefined) continue;
      parts.push(JSON.stringify(k) + ":" + encode(x, Object.hasOwn(f, k) ? f[k] : 0, at ? `${at}.${k}` : k, raw));
    }
    return "{" + parts.join(",") + "}";
  }
  return JSON.stringify(v);
}

// Quote numbers that JSON.parse cannot represent exactly (decimals, large integers).
function exactParse(text) {
  let out = "";
  for (let i = 0; i < text.length; ) {
    const c = text[i];
    if (c === '"') {
      let j = i + 1;
      while (text[j] !== '"') j += text[j] === "\\" ? 2 : 1;
      out += text.slice(i, j + 1);
      i = j + 1;
    } else if (c === "-" || (c >= "0" && c <= "9")) {
      let j = i + 1;
      while (j < text.length && /[0-9.eE+-]/.test(text[j])) j++;
      const num = text.slice(i, j);
      const unsafe = /[.eE]/.test(num) || !Number.isSafeInteger(Number(num));
      out += unsafe ? `"${num}"` : num;
      i = j;
    } else {
      out += c;
      i++;
    }
  }
  return JSON.parse(out);
}

// Decimals are always exact strings, also when the value happens to be integral.
function decimals(v, shape) {
  if (v === null || typeof v !== "object") return shape === "d" && typeof v === "number" ? String(v) : v;
  if (Array.isArray(v)) return v.map((x) => decimals(x, Array.isArray(shape) ? shape[1] : 0));
  const f = fieldsOf(v, shape);
  for (const k of Object.keys(v)) if (Object.hasOwn(f, k)) v[k] = decimals(v[k], f[k]);
  return v;
}

const WORKER_SRC = `
const { parentPort, workerData } = require("node:worker_threads");
const MODULE = new WebAssembly.Module(workerData);
parentPort.on("message", ({ fn, data, port, flag }) => {
  let res, ex = null;
  try {
    ex = new WebAssembly.Instance(MODULE, {}).exports;
    let packed;
    if (data === null) {
      packed = ex[fn]();
    } else {
      const ptr = ex.cl_alloc(data.length);
      new Uint8Array(ex.memory.buffer, ptr, data.length).set(data);
      packed = ex[fn](ptr, data.length);
    }
    packed = BigInt.asUintN(64, packed);
    const p = Number(packed >> 32n), n = Number(packed & 0xffffffffn);
    if (p + n > ex.memory.buffer.byteLength) throw new Error("result lies outside the module memory");
    res = { text: new TextDecoder().decode(new Uint8Array(ex.memory.buffer, p, n)) };
  } catch (e) {
    let oom = false;
    try { oom = ex !== null && typeof ex.cl_oom === "function" && ex.cl_oom() !== 0; } catch (_) {}
    res = oom ? { oom: true } : { trap: String((e && e.message) || e) };
  }
  port.postMessage(res);
  port.close();
  Atomics.store(flag, 0, 1);
  Atomics.notify(flag, 0);
});
`;

let worker = null;
let identity = null;

function raw(fn, data) {
  if (data !== null && data.length > LIMITS.memoryBytes) throw new ContractLensError("E_LIMIT", "", "input larger than the memory limit");
  if (worker === null) {
    // execArgv: [] so that caller flags such as --input-type=module do not change how the
    // (CommonJS) worker source is evaluated.
    worker = new Worker(WORKER_SRC, { eval: true, workerData: WASM, execArgv: [] });
    worker.unref();
  }
  const flag = new Int32Array(new SharedArrayBuffer(4));
  const { port1, port2 } = new MessageChannel();
  worker.postMessage({ fn, data, port: port2, flag }, [port2]);
  const waited = Atomics.wait(flag, 0, 0, LIMITS.timeoutMs);
  const msg = waited === "timed-out" ? undefined : receiveMessageOnPort(port1);
  port1.close();
  if (msg === undefined) {
    worker.terminate();
    worker = null;
    throw new ContractLensError("E_LIMIT", "", `call exceeded ${LIMITS.timeoutMs} ms`);
  }
  if (msg.message.oom) throw new ContractLensError("E_LIMIT", "", `guest needed more than ${LIMITS.memoryBytes} bytes of memory`);
  if (msg.message.trap !== undefined) throw new ContractLensError("E_TRAP", "", msg.message.trap);
  return exactParse(msg.message.text);
}

export function info() {
  return raw("cl_info", null);
}

function checkIdentity() {
  if (identity === null) {
    const i = info();
    if (i.abiVersion !== ABI_VERSION || i.irDigest !== IR_DIGEST)
      throw new ContractLensError("E_ABI", "", `runtime.wasm reports ABI ${i.abiVersion} / IR ${i.irDigest}, expected ${ABI_VERSION} / ${IR_DIGEST}`);
    identity = i;
  }
}

function call(fn, payload, shape) {
  checkIdentity();
  const out = raw(fn, new TextEncoder().encode(encode(payload, SHAPES[shape.in], "", false)));
  if (out.error) throw new ContractLensError(out.error.code, out.error.at, out.error.message);
  return decimals(out.ok, SHAPES[shape.out]);
}

/** @@FWD_DOC@@ */
export function forward(value) {
  return call("cl_forward", value, { in: "source", out: "target" });
}

// ---------------------------------------------------------------- pure request builder

export const ENDPOINT = @@ENDPOINT@@;
const PATH_SAFE = /[A-Za-z0-9\-._~]/;

export function canonicalJson(value, shape = "target") {
  return encode(value, SHAPES[shape], "", true);
}

function pct(s) {
  let o = "";
  for (const c of s) o += PATH_SAFE.test(c) ? c : Array.from(new TextEncoder().encode(c), (b) => "%" + b.toString(16).toUpperCase().padStart(2, "0")).join("");
  return o;
}

export function buildRequest(target, path, method) {
  const text = canonicalJson(target, "target");
  const body = new TextEncoder().encode(text);
  let p = path ?? ENDPOINT.path;
  for (const [k, v] of Object.entries(target ?? {})) {
    if (p.includes(`{${k}}`) && (typeof v === "string" || typeof v === "number" || typeof v === "bigint")) p = p.split(`{${k}}`).join(pct(String(v)));
  }
  const headers = [["Content-Type", "application/json"]];
  for (const k of Object.keys(ENDPOINT.headers).sort()) headers.push([k, String(ENDPOINT.headers[k])]);
  if (ENDPOINT.idempotencyKey) headers.push(["Idempotency-Key", createHash("sha256").update(body).digest("hex")]);
  return { method: method ?? ENDPOINT.method, path: p, headers, body };
}
@@BACKWARD@@"#;

const TS_JS_LENS: &str = r#"
// ---------------------------------------------------------------- lens and complement store

export const COMPLEMENT_KEY = @@KEY@@;
export const COMPLEMENT_TTL_S = @@TTL@@;

export function lensGet(value, version, createdAt) {
  return call("cl_lens_get", { source: value, version, createdAt }, { in: "lensGet", out: "lensView" });
}

export function lensPut(view, snapshot, expectedVersion, now) {
  return call("cl_lens_put", { view, snapshot: snapshot ?? null, expectedVersion: expectedVersion ?? null, now: now ?? Math.floor(Date.now() / 1000) }, { in: "lensPut", out: "source" });
}

export class InMemoryComplementStore {
  #m = new Map();
  get(key) {
    const v = this.#m.get(key);
    return v === undefined ? null : { snapshot: v.snapshot, version: v.version };
  }
  compareAndSet(key, expectedVersion, plan) {
    const cur = this.#m.get(key);
    if ((cur === undefined ? null : cur.version) !== (expectedVersion ?? null)) return false;
    if (plan.delete) this.#m.delete(key);
    else this.#m.set(key, { snapshot: plan.snapshot, version: plan.newVersion });
    return true;
  }
}

export class ComplementExpired extends ContractLensError {
  constructor(err, plan) {
    super(err.code, err.at, err.detail);
    this.plan = plan;
  }
}

export function complementKey(keyValue) {
  return encode(keyValue, SHAPES.key, "", true);
}

function keyOf(source) {
  if (COMPLEMENT_KEY === null) throw new ContractLensError("E_COMPLEMENT_UNBOUND", "/complement", "the mapping declares no complement key; store-backed helpers need one");
  let v = source;
  for (const k of COMPLEMENT_KEY) v = v !== null && typeof v === "object" ? v[k] : null;
  return complementKey(v ?? null);
}

const nowS = () => Math.floor(Date.now() / 1000);

export function lensGetPlan(store, value, now) {
  const key = keyOf(value);
  const cur = store.get(key);
  const version = cur ? cur.version + 1 : 1;
  const { view, snapshot } = lensGet(value, version, now ?? nowS());
  return { view, plan: { key, expectedVersion: cur ? cur.version : null, newVersion: version, snapshot, delete: false, reason: "get" } };
}

export function lensPutPlan(store, view, keyValue, now) {
  const key = complementKey(keyValue);
  const cur = store.get(key);
  const t = now ?? nowS();
  let source;
  try {
    source = lensPut(view, cur ? cur.snapshot : null, cur ? cur.version : null, t);
  } catch (e) {
    if (e instanceof ContractLensError && e.code === "E_COMPLEMENT_EXPIRED" && cur)
      throw new ComplementExpired(e, { key, expectedVersion: cur.version, newVersion: null, snapshot: null, delete: true, reason: "TTL expired: the inverse is unavailable for this entity" });
    throw e;
  }
  const { snapshot } = lensGet(source, cur.version + 1, t);
  return { source, plan: { key, expectedVersion: cur.version, newVersion: cur.version + 1, snapshot, delete: false, reason: "put" } };
}

export function applyPlan(store, plan) {
  if (!store.compareAndSet(plan.key, plan.expectedVersion, plan))
    throw new ContractLensError("E_COMPLEMENT_CONFLICT", "/complement", `complement for ${plan.key} changed concurrently (expected version ${plan.expectedVersion})`);
}
"#;

const TS_TEST: &str = r#"// Generated by ContractLens: replays the parity corpus through this package (node --test).
// corpus.jsonl holds inputs with the reference interpreter's envelope for each, recorded at
// compile time and converted to this wrapper's value conventions (decimals and integers beyond
// 2^53 as exact strings). Values compare by membership, not by key order.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import * as m from "../index.mjs";

const CASES = readFileSync(new URL("./corpus.jsonl", import.meta.url), "utf8")
  .split("\n")
  .filter((l) => l.trim())
  .map((l) => JSON.parse(l));

function run(c) {
  const x = c.input;
  switch (c.fn) {
    case "forward": return m.forward(x);
    case "backward": return m.backward(x.target);
    case "lens_get": return m.lensGet(x.source, x.version, x.createdAt);
    case "lens_put": return m.lensPut(x.view, x.snapshot ?? null, x.expectedVersion ?? null, x.now);
    default: throw new Error(`unknown function ${c.fn}`);
  }
}

test("corpus matches the reference interpreter", () => {
  const bad = [];
  for (const c of CASES) {
    let got;
    try {
      got = { ok: run(c) };
    } catch (e) {
      if (!(e instanceof m.ContractLensError)) throw e;
      got = { error: { code: e.code, at: e.at, message: e.detail } };
    }
    try {
      assert.deepStrictEqual(got, c.expect);
    } catch {
      bad.push(`${c.fn} ${c.label}: got ${JSON.stringify(got)}, want ${JSON.stringify(c.expect)}`);
    }
  }
  console.log(`ts parity: ${CASES.length} cases, ${bad.length} mismatches`);
  assert.deepStrictEqual(bad, []);
});

test("module identity", () => {
  const i = m.info();
  assert.equal(i.abiVersion, m.ABI_VERSION);
  assert.equal(i.irDigest, m.IR_DIGEST);
});
"#;

pub fn ts_package(ir: &TransformIr, meta: &Meta) -> Vec<(String, Vec<u8>)> {
    let has_inv = ir.inverse.is_some();
    let lens = has_inv && ir.complement.is_some();
    let verified = meta.proof.verified_result.is_some();
    let fwd_doc = if verified {
        "Run the verified mapping (domain guard, transform, target validation)."
    } else {
        "Run the mapping (domain guard, transform, target validation). UNVERIFIED build: no verified result for this IR."
    };
    let common = vec![
        ("@@VER@@", contractlens_core::COMPILER_VERSION.to_string()),
        ("@@STATUS_NOTE@@", status_note(meta.proof)),
        ("@@FWD_DOC@@", fwd_doc.to_string()),
    ];
    let mut d = common.clone();
    d.extend([
        ("@@SRC@@", ts_ty(&ir.source, 0)),
        ("@@TGT@@", ts_ty(&ir.target, 0)),
        (
            "@@BWD@@",
            if lens {
                TS_DTS_LENS.to_string()
            } else if has_inv {
                format!(
                    "/** {} */\nexport declare function backward(value: Target): Source;\n",
                    if verified {
                        "Verified inverse (bijective mode)."
                    } else {
                        "Inverse (bijective mode). UNVERIFIED build: no verified result for this IR."
                    }
                )
            } else {
                String::new()
            },
        ),
    ]);
    let dts = fill(TS_DTS, &d);
    let target = js_shape(&ir.target);
    let source = js_shape(&ir.source);
    let key_shape = ir
        .complement
        .as_ref()
        .and_then(|c| c.key.as_ref())
        .and_then(|k| {
            let mut t = &ir.source;
            for seg in k {
                match t {
                    Ty::Record { fields, .. } => t = &fields.iter().find(|f| &f.name == seg)?.ty,
                    _ => return None,
                }
            }
            Some(js_shape(t))
        })
        .unwrap_or(json!(0));
    let shapes = json!({
        "source": source,
        "target": target,
        "backward": {"f": {"target": target}},
        "lensGet": {"f": {"source": source}},
        "lensView": {"f": {"view": target}},
        "lensPut": {"f": {"view": target}},
        "key": key_shape,
    });
    let backward = if lens {
        let c = ir.complement.as_ref().expect("complement");
        fill(
            TS_JS_LENS,
            &[
                (
                    "@@KEY@@",
                    c.key
                        .as_ref()
                        .map(|k| json!(k).to_string())
                        .unwrap_or_else(|| "null".into()),
                ),
                (
                    "@@TTL@@",
                    c.ttl_seconds
                        .map(|t| t.to_string())
                        .unwrap_or_else(|| "null".into()),
                ),
            ],
        )
    } else if has_inv {
        format!(
            "\n/** {} */\nexport function backward(value) {{\n  return call(\"cl_backward\", {{ target: value }}, {{ in: \"backward\", out: \"source\" }});\n}}\n",
            if verified {
                "Verified inverse (bijective mode)."
            } else {
                "Inverse (bijective mode). UNVERIFIED build: no verified result for this IR."
            }
        )
    } else {
        String::new()
    };
    let mut j = common;
    j.extend([
        ("@@ABI@@", crate::abi::ABI_VERSION.to_string()),
        ("@@DIGEST_S@@", py_str(&ir.digest())),
        ("@@SEM_S@@", py_str(&ir.semantics)),
        ("@@PKGVER_S@@", py_str(&crate::package_version(ir))),
        ("@@STATUS_S@@", py_str(meta.proof.label())),
        (
            "@@RESULT_S@@",
            meta.proof
                .verified_result
                .as_deref()
                .map(py_str)
                .unwrap_or_else(|| "null".into()),
        ),
        ("@@PAGES@@", crate::runtime::MAX_MEMORY_PAGES.to_string()),
        (
            "@@MIB@@",
            (crate::runtime::MAX_MEMORY_PAGES / 16).to_string(),
        ),
        ("@@SHAPES@@", shapes.to_string()),
        ("@@ENDPOINT@@", endpoint_json(meta.endpoint).to_string()),
    ]);
    let js = fill(TS_JS, &j).replace("@@BACKWARD@@", &backward);
    let pkg = json!({
        "name": meta.module.replace('_', "-"),
        "version": crate::package_version(ir),
        "type": "module",
        "main": "index.mjs",
        "types": "index.d.ts",
        "files": ["index.mjs", "index.d.ts", "runtime.wasm"],
        "scripts": {"test": "node --test test/"},
        "description": format!("ContractLens generated mapping {} ({})", ir.digest(), meta.proof.label()),
        "engines": {"node": ">=20"},
    });
    vec![
        ("ts/index.mjs".into(), js.into_bytes()),
        ("ts/index.d.ts".into(), dts.into_bytes()),
        (
            "ts/package.json".into(),
            serde_json::to_vec_pretty(&pkg).expect("json"),
        ),
        (
            "ts/test/corpus.test.mjs".into(),
            TS_TEST.as_bytes().to_vec(),
        ),
        (
            "ts/test/corpus.jsonl".into(),
            js_corpus(ir, meta.corpus).into_bytes(),
        ),
    ]
}
