//! Typed host wrappers around a WASM artifact (CL-FR-24): a Python package (wasmtime, fuel
//! limited) and an ES module with TypeScript declarations (Node.js WebAssembly).
//!
//! Limits are the same in every host: the patched module declares at most
//! [`crate::runtime::MAX_MEMORY_PAGES`] pages of linear memory (64 MiB, enforced by the engine
//! itself), Python additionally meters fuel, and the JS module runs each call in a worker
//! thread that is terminated after `LIMITS.timeoutMs` (JS engines have no fuel metering).
//! 64-bit integers are exact everywhere: the JS module encodes integer-typed values given as
//! `bigint` or decimal strings as JSON numbers and returns integers beyond 2^53 as strings.
use contractlens_core::ir::TransformIr;
use contractlens_core::schema::Ty;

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

pub fn python_package(ir: &TransformIr, module: &str) -> Vec<(String, Vec<u8>)> {
    let mut defs = vec![];
    let src = py_ty(&ir.source, "Source", &mut defs);
    let tgt = py_ty(&ir.target, "Target", &mut defs);
    let has_inv = ir.inverse.is_some();
    let backward = if has_inv && ir.complement.is_some() {
        // Lens: put only accepts a complement snapshot bound to entity key, mapping revision,
        // version and integrity hash (spec 8.4); the runtime never writes a store itself.
        format!(
            r#"

def lens_get(value: {src}, version: int, created_at: int) -> tuple[{tgt}, str]:
    """Lens get: the view and an opaque complement snapshot bound to the entity key,
    mapping revision, version and creation time. Persisting it is the caller's policy."""
    out = _rt().call("cl_lens_get", {{"source": value, "version": version, "createdAt": created_at}})
    return out["view"], out["snapshot"]


def lens_put(
    view: {tgt},
    snapshot: Optional[str],
    expected_version: Optional[int] = None,
    now: Optional[int] = None,
) -> {src}:
    """Lens put: rebuild the source from an updated view and the snapshot from lens_get.
    `now` (Unix seconds, the unit of created_at and ttlSeconds) defaults to the current time
    so that the complement TTL is always enforced; pass it explicitly to override.
    Raises ContractLensError (E_COMPLEMENT_MISSING / _STALE / _TAMPERED / _EXPIRED)."""
    if now is None:
        now = int(time.time())
    payload = {{"view": view, "snapshot": snapshot, "expectedVersion": expected_version, "now": now}}
    return _rt().call("cl_lens_put", payload)
"#
        )
    } else if has_inv {
        format!(
            "\n\ndef backward(value: {tgt}) -> {src}:\n    \"\"\"Verified inverse (bijective mode).\"\"\"\n    return _rt().call(\"cl_backward\", {{\"target\": value}})\n"
        )
    } else {
        String::new()
    };
    let init = format!(
        r#""""Generated by ContractLens {ver}. Do not edit.

Mapping IR digest: {digest}
Semantics: {sem}
"""
from __future__ import annotations

import json
import time
from decimal import Decimal
from importlib import resources
from typing import Any, Literal, NotRequired, Optional, TypedDict, Union

import wasmtime

IR_DIGEST = {digest_s}
SEMANTICS = {sem_s}
# Limits: fuel bounds execution time, MEMORY_PAGES (64 MiB) bounds linear memory; the module
# itself also declares this maximum. Exceeding either raises wasmtime.Trap / WasmtimeError.
FUEL = 2_000_000_000
MEMORY_PAGES = {pages}


class ContractLensError(Exception):
    """A typed runtime error of the mapping (domain guard, inexact conversion, ...)."""

    def __init__(self, code: str, at: str, message: str) -> None:
        super().__init__(f"{{code}} at {{at or '/'}}: {{message}}")
        self.code, self.at, self.message = code, at, message


{defs}

def _default(o: Any) -> Any:
    if isinstance(o, Decimal):
        return str(o)
    raise TypeError(f"{{type(o).__name__}} is not JSON serializable")


class _Runtime:
    def __init__(self) -> None:
        cfg = wasmtime.Config()
        cfg.consume_fuel = True
        self.engine = wasmtime.Engine(cfg)
        wasm = resources.files(__package__).joinpath("runtime.wasm").read_bytes()
        self.module = wasmtime.Module(self.engine, wasm)
        if len(self.module.imports) != 0:
            raise RuntimeError("artifact must not import host functions")

    def call(self, fn: str, payload: Any) -> Any:
        store = wasmtime.Store(self.engine)
        store.set_fuel(FUEL)
        store.set_limits(memory_size=MEMORY_PAGES * 65536)
        inst = wasmtime.Instance(store, self.module, [])
        ex = inst.exports(store)
        mem = ex["memory"]
        data = json.dumps(payload, default=_default, separators=(",", ":")).encode()
        ptr = ex["cl_alloc"](store, len(data))
        mem.write(store, data, ptr)
        packed = ex[fn](store, ptr, len(data))
        p, n = packed >> 32, packed & 0xFFFFFFFF
        out = json.loads(bytes(mem.read(store, p, p + n)), parse_float=Decimal)
        if "error" in out:
            e = out["error"]
            raise ContractLensError(e.get("code", ""), e.get("at", ""), e.get("message", ""))
        return out["ok"]


_RT: Optional[_Runtime] = None


def _rt() -> _Runtime:
    global _RT
    if _RT is None:
        _RT = _Runtime()
    return _RT


def forward(value: {src}) -> {tgt}:
    """Run the verified mapping (domain guard, transform, target validation)."""
    return _rt().call("cl_forward", value)
{backward}"#,
        ver = contractlens_core::COMPILER_VERSION,
        digest = ir.digest(),
        sem = ir.semantics,
        digest_s = py_str(&ir.digest()),
        sem_s = py_str(&ir.semantics),
        defs = defs.join("\n"),
        pages = crate::runtime::MAX_MEMORY_PAGES,
    );
    let pyproject = format!(
        "[project]\nname = \"{}\"\nversion = \"0.1.0\"\ndescription = \"ContractLens generated mapping {}\"\nrequires-python = \">=3.11\"\ndependencies = [\"wasmtime>=20\"]\n\n[tool.setuptools.package-data]\n\"{module}\" = [\"runtime.wasm\", \"py.typed\"]\n",
        module.replace('_', "-"),
        ir.digest()
    );
    vec![
        (format!("python/{module}/__init__.py"), init.into_bytes()),
        (format!("python/{module}/py.typed"), vec![]),
        ("python/pyproject.toml".into(), pyproject.into_bytes()),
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
fn js_shape(ty: &Ty) -> serde_json::Value {
    use serde_json::json;
    match ty {
        Ty::Int { .. } => json!("i"),
        Ty::Decimal { .. } => json!("d"),
        Ty::Record { fields, .. } => {
            let f: serde_json::Map<String, serde_json::Value> = fields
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

pub fn ts_package(ir: &TransformIr, name: &str) -> Vec<(String, Vec<u8>)> {
    let has_inv = ir.inverse.is_some();
    let lens = has_inv && ir.complement.is_some();
    let dts = format!(
        r#"// Generated by ContractLens {ver}. Do not edit.
// Decimals are exact strings. Integers (64-bit) are accepted as a safe JS number, a bigint or
// a decimal-digit string; results carry them as a number when |x| <= 2^53 - 1 and as a
// decimal-digit string beyond that, so results round-trip exactly. A JS number that is not a
// safe integer is refused (E_DOMAIN) because it has already lost precision.
export type Int64 = number | bigint | string;
export declare const IR_DIGEST: string;
/** Every call runs in a worker thread terminated after `timeoutMs` (error code E_LIMIT); the
 * module's linear memory is capped at `memoryBytes` by the engine (error code E_TRAP). */
export declare const LIMITS: {{ timeoutMs: number; readonly memoryBytes: number }};
export declare class ContractLensError extends Error {{
  readonly code: string;
  readonly at: string;
}}
export type Source = {src};
export type Target = {tgt};
export declare function forward(value: Source): Target;
{bwd}"#,
        ver = contractlens_core::COMPILER_VERSION,
        src = ts_ty(&ir.source, 0),
        tgt = ts_ty(&ir.target, 0),
        bwd = if lens {
            "/** Lens get: the view and an opaque complement snapshot bound to entity key, mapping revision and version. */\nexport declare function lensGet(value: Source, version: number, createdAt: number): { view: Target; snapshot: string };\n/** Lens put: fails with E_COMPLEMENT_MISSING / _STALE / _TAMPERED / _EXPIRED. `now` (Unix seconds) defaults to the current time, so the complement TTL is always enforced. */\nexport declare function lensPut(view: Target, snapshot: string | null, expectedVersion?: number, now?: number): Source;\n"
        } else if has_inv {
            "export declare function backward(value: Target): Source;\n"
        } else {
            ""
        }
    );
    let target = js_shape(&ir.target);
    let source = js_shape(&ir.source);
    let shapes = serde_json::json!({
        "source": source,
        "target": target,
        "backward": {"f": {"target": target}},
        "lensGet": {"f": {"source": source}},
        "lensView": {"f": {"view": target}},
        "lensPut": {"f": {"view": target}},
    });
    let js = format!(
        r#"// Generated by ContractLens {ver}. Do not edit.
import {{ readFileSync }} from "node:fs";
import {{ Worker, MessageChannel, receiveMessageOnPort }} from "node:worker_threads";

export const IR_DIGEST = {digest};

export class ContractLensError extends Error {{
  constructor(code, at, message) {{
    super(`${{code}} at ${{at || "/"}}: ${{message}}`);
    this.code = code;
    this.at = at;
  }}
}}

// Limits: the module declares at most {pages} pages ({mib} MiB) of linear memory, enforced by
// the engine; each call runs in a worker thread that is terminated after LIMITS.timeoutMs.
export const LIMITS = {{ timeoutMs: 10000, memoryBytes: {pages} * 65536 }};

const WASM = readFileSync(new URL("./runtime.wasm", import.meta.url));
const MODULE = new WebAssembly.Module(WASM);
if (WebAssembly.Module.imports(MODULE).length !== 0) throw new Error("artifact must not import host functions");

// Type shapes: "i" integer, "d" decimal, {{f: fields}} record, ["v", item] list, {{u: tag, c: cases}} tagged union, 0 other.
const SHAPES = {shapes};

// Field shapes of an object value: those of the active case for a tagged union.
function fieldsOf(v, shape) {{
  if (shape && shape.u !== undefined) {{
    const tag = Object.hasOwn(v, shape.u) ? v[shape.u] : undefined;
    shape = typeof tag === "string" && Object.hasOwn(shape.c, tag) ? shape.c[tag] : 0;
  }}
  return shape && shape.f ? shape.f : {{}};
}}

const INT = /^-?(0|[1-9][0-9]*)$/;

// Exact JSON encoder: integer-typed bigint or decimal-digit strings become JSON numbers.
function encode(v, shape, at) {{
  if (v === null || v === undefined) return "null";
  if (typeof v.toJSON === "function") v = v.toJSON();
  if (typeof v === "bigint") return v.toString();
  if (shape === "i") {{
    if (typeof v === "string" && INT.test(v)) return v;
    if (typeof v === "number" && Number.isInteger(v) && !Number.isSafeInteger(v))
      throw new ContractLensError("E_DOMAIN", at, "integer beyond 2^53 is not exact as a JS number; pass a bigint or a decimal string");
  }}
  if (Array.isArray(v)) {{
    const item = Array.isArray(shape) ? shape[1] : 0;
    return "[" + v.map((x, i) => encode(x, item, `${{at}}[${{i}}]`)).join(",") + "]";
  }}
  if (typeof v === "object") {{
    const f = fieldsOf(v, shape);
    const parts = [];
    for (const [k, x] of Object.entries(v)) {{
      if (x === undefined) continue;
      parts.push(JSON.stringify(k) + ":" + encode(x, Object.hasOwn(f, k) ? f[k] : 0, at ? `${{at}}.${{k}}` : k));
    }}
    return "{{" + parts.join(",") + "}}";
  }}
  return JSON.stringify(v);
}}

// Quote numbers that JSON.parse cannot represent exactly (decimals, large integers).
function exactParse(text) {{
  let out = "";
  for (let i = 0; i < text.length; ) {{
    const c = text[i];
    if (c === '"') {{
      let j = i + 1;
      while (text[j] !== '"') j += text[j] === "\\" ? 2 : 1;
      out += text.slice(i, j + 1);
      i = j + 1;
    }} else if (c === "-" || (c >= "0" && c <= "9")) {{
      let j = i + 1;
      while (j < text.length && /[0-9.eE+-]/.test(text[j])) j++;
      const num = text.slice(i, j);
      const unsafe = /[.eE]/.test(num) || !Number.isSafeInteger(Number(num));
      out += unsafe ? `"${{num}}"` : num;
      i = j;
    }} else {{
      out += c;
      i++;
    }}
  }}
  return JSON.parse(out);
}}

// Decimals are always exact strings, also when the value happens to be integral.
function decimals(v, shape) {{
  if (v === null || typeof v !== "object") return shape === "d" && typeof v === "number" ? String(v) : v;
  if (Array.isArray(v)) return v.map((x) => decimals(x, Array.isArray(shape) ? shape[1] : 0));
  const f = fieldsOf(v, shape);
  for (const k of Object.keys(v)) if (Object.hasOwn(f, k)) v[k] = decimals(v[k], f[k]);
  return v;
}}

const WORKER_SRC = `
const {{ parentPort, workerData }} = require("node:worker_threads");
const MODULE = new WebAssembly.Module(workerData);
parentPort.on("message", ({{ fn, data, port, flag }}) => {{
  let res;
  try {{
    const ex = new WebAssembly.Instance(MODULE, {{}}).exports;
    const ptr = ex.cl_alloc(data.length);
    new Uint8Array(ex.memory.buffer, ptr, data.length).set(data);
    const packed = BigInt.asUintN(64, ex[fn](ptr, data.length));
    const p = Number(packed >> 32n), n = Number(packed & 0xffffffffn);
    if (p + n > ex.memory.buffer.byteLength) throw new Error("result lies outside the module memory");
    res = {{ text: new TextDecoder().decode(new Uint8Array(ex.memory.buffer, p, n)) }};
  }} catch (e) {{
    res = {{ trap: String((e && e.message) || e) }};
  }}
  port.postMessage(res);
  port.close();
  Atomics.store(flag, 0, 1);
  Atomics.notify(flag, 0);
}});
`;

let worker = null;

function call(fn, payload, shape) {{
  const data = new TextEncoder().encode(encode(payload, SHAPES[shape.in], ""));
  if (data.length > LIMITS.memoryBytes) throw new ContractLensError("E_LIMIT", "", "input larger than the memory limit");
  if (worker === null) {{
    // execArgv: [] so that caller flags such as --input-type=module do not change how the
    // (CommonJS) worker source is evaluated.
    worker = new Worker(WORKER_SRC, {{ eval: true, workerData: WASM, execArgv: [] }});
    worker.unref();
  }}
  const flag = new Int32Array(new SharedArrayBuffer(4));
  const {{ port1, port2 }} = new MessageChannel();
  worker.postMessage({{ fn, data, port: port2, flag }}, [port2]);
  const waited = Atomics.wait(flag, 0, 0, LIMITS.timeoutMs);
  const msg = waited === "timed-out" ? undefined : receiveMessageOnPort(port1);
  port1.close();
  if (msg === undefined) {{
    worker.terminate();
    worker = null;
    throw new ContractLensError("E_LIMIT", "", `call exceeded ${{LIMITS.timeoutMs}} ms`);
  }}
  if (msg.message.trap !== undefined) throw new ContractLensError("E_TRAP", "", msg.message.trap);
  const out = exactParse(msg.message.text);
  if (out.error) throw new ContractLensError(out.error.code, out.error.at, out.error.message);
  return decimals(out.ok, SHAPES[shape.out]);
}}

export function forward(value) {{
  return call("cl_forward", value, {{ in: "source", out: "target" }});
}}
{backward}"#,
        ver = contractlens_core::COMPILER_VERSION,
        digest = py_str(&ir.digest()),
        pages = crate::runtime::MAX_MEMORY_PAGES,
        mib = crate::runtime::MAX_MEMORY_PAGES / 16,
        shapes = shapes,
        backward = if lens {
            "\nexport function lensGet(value, version, createdAt) {\n  return call(\"cl_lens_get\", { source: value, version, createdAt }, { in: \"lensGet\", out: \"lensView\" });\n}\n\nexport function lensPut(view, snapshot, expectedVersion, now) {\n  return call(\"cl_lens_put\", { view, snapshot: snapshot ?? null, expectedVersion: expectedVersion ?? null, now: now ?? Math.floor(Date.now() / 1000) }, { in: \"lensPut\", out: \"source\" });\n}\n"
        } else if has_inv {
            "\nexport function backward(value) {\n  return call(\"cl_backward\", { target: value }, { in: \"backward\", out: \"source\" });\n}\n"
        } else {
            ""
        }
    );
    let pkg = serde_json::json!({
        "name": name.replace('_', "-"),
        "version": "0.1.0",
        "type": "module",
        "main": "index.mjs",
        "types": "index.d.ts",
        "files": ["index.mjs", "index.d.ts", "runtime.wasm"],
        "description": format!("ContractLens generated mapping {}", ir.digest()),
    });
    vec![
        ("ts/index.mjs".into(), js.into_bytes()),
        ("ts/index.d.ts".into(), dts.into_bytes()),
        (
            "ts/package.json".into(),
            serde_json::to_vec_pretty(&pkg).expect("json"),
        ),
    ]
}
