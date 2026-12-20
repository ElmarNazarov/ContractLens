//! Schema-import plugins (CL-FR-35): import-free WebAssembly modules, pinned by SHA-256 in the
//! project file and executed in the same wasmi sandbox as artifacts (fuel + memory caps).
//!
//! A plugin only proposes canonical types. The host re-validates them strictly (unknown keys
//! are rejected, every `ref` must resolve, decimal/range/enum/length/pattern invariants hold),
//! computes the digest itself and records the plugin
//! identity in the schema IR so proofs over plugin-imported schemas stay traceable. Plugins
//! cannot add proof rules: they never touch the verifier, so an unsupported construct can only
//! surface as `opaque` and the obligations that read it end UNKNOWN.
use crate::host::Limits;
use contractlens_core::diag::Diagnostic;
use contractlens_core::schema::{SchemaIr, Ty};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;
use wasmi::{Config, Engine, Linker, Module, Store, StoreLimits, StoreLimitsBuilder};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub api_version: String,
    pub kind: String,
    pub name: String,
    pub version: String,
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub formats: Vec<String>,
    pub wasm: String,
    #[serde(default)]
    pub license: Option<String>,
}

pub struct Plugin {
    pub manifest: PluginManifest,
    /// `sha256:<hex>` of the module (the pinned artifact).
    pub digest: String,
    /// `sha256:<hex>` of `plugin.json`. The pin covers only the module, so the manifest that
    /// supplies the recorded name and version is identified separately in the provenance.
    pub manifest_digest: String,
    wasm: Vec<u8>,
}

/// Normalise a pin to bare lowercase hex: both `<hex>` and `sha256:<hex>` are accepted.
fn pin_hex(pin: &str) -> String {
    let p = pin.trim();
    p.strip_prefix("sha256:").unwrap_or(p).to_ascii_lowercase()
}

impl Plugin {
    /// Load `<dir>/plugin.json` and its module; refuse unless the module digest equals `pin`.
    pub fn load(dir: &Path, pin: &str) -> Result<Plugin, String> {
        let manifest_bytes =
            std::fs::read(dir.join("plugin.json")).map_err(|e| format!("plugin.json: {e}"))?;
        let m: PluginManifest =
            serde_json::from_slice(&manifest_bytes).map_err(|e| format!("plugin.json: {e}"))?;
        if m.api_version != "contractlens.io/v1" || m.kind != "Plugin" {
            return Err("plugin.json is not a contractlens.io/v1 Plugin".into());
        }
        if !m.capabilities.iter().any(|c| c == "schema-import") {
            return Err(format!(
                "plugin '{}' has no schema-import capability",
                m.name
            ));
        }
        if m.wasm.contains("..") || m.wasm.contains('/') || m.wasm.contains('\\') {
            return Err("plugin wasm must be a file next to plugin.json".into());
        }
        let wasm = std::fs::read(dir.join(&m.wasm)).map_err(|e| format!("{}: {e}", m.wasm))?;
        let digest = contractlens_core::digest::sha256(&wasm);
        if !pin.is_empty() && pin_hex(&digest) != pin_hex(pin) {
            return Err(format!(
                "plugin '{}' module digest {digest} does not match the pinned digest {pin}",
                m.name
            ));
        }
        if pin.is_empty() {
            return Err(format!(
                "plugin '{}' is not pinned; add digest {digest} to the project file",
                m.name
            ));
        }
        Ok(Plugin {
            manifest: m,
            digest,
            manifest_digest: contractlens_core::digest::sha256(&manifest_bytes),
            wasm,
        })
    }

    pub fn import(
        &self,
        name: &str,
        text: &str,
        limits: &Limits,
    ) -> Result<SchemaIr, Vec<Diagnostic>> {
        let fail = |m: String| self.fail(m);
        let out = self.call(name, text, limits).map_err(fail)?;
        self.schema_from(name, text, &out)
    }

    fn fail(&self, m: String) -> Vec<Diagnostic> {
        vec![Diagnostic::error(
            "PLUGIN_FAILED",
            "",
            format!("plugin '{}': {m}", self.manifest.name),
        )]
    }

    /// Validate the plugin's result envelope and build the schema IR (host side only).
    fn schema_from(
        &self,
        name: &str,
        text: &str,
        out: &serde_json::Value,
    ) -> Result<SchemaIr, Vec<Diagnostic>> {
        let fail = |m: String| self.fail(m);
        if let Some(err) = out.get("error") {
            return Err(fail(
                err["message"]
                    .as_str()
                    .unwrap_or("import failed")
                    .to_string(),
            ));
        }
        let ok = out
            .get("ok")
            .ok_or_else(|| fail("no result envelope".into()))?;
        let entities: BTreeMap<String, Ty> = serde_json::from_value(ok["entities"].clone())
            .map_err(|e| fail(format!("returned a non-canonical type: {e}")))?;
        let root = ok.get("root").and_then(|r| r.as_str()).map(str::to_string);
        let mut s = SchemaIr::new(
            name,
            &format!("plugin:{}", self.manifest.name),
            &format!("{}@{}", self.manifest.version, self.digest),
            contractlens_core::digest::sha256(text.as_bytes()),
        );
        let mut diags = vec![];
        for (ename, ty) in &entities {
            walk(ty, &format!("/{ename}"), &entities, &mut diags);
        }
        if diags
            .iter()
            .any(|d| d.code == "PLUGIN_BAD_REF" || d.code == "PLUGIN_BAD_TYPE")
        {
            return Err(diags);
        }
        if let Some(r) = &root
            && !entities.contains_key(r)
        {
            return Err(fail(format!("root entity '{r}' was not returned")));
        }
        s.entities = entities;
        s.root = root;
        s.diagnostics = diags;
        s.diagnostics.push(Diagnostic::warning(
            "PLUGIN_IMPORT",
            "",
            format!(
                "imported by plugin {} {} (module {}, manifest {}); review the canonical types before approving proofs",
                self.manifest.name, self.manifest.version, self.digest, self.manifest_digest
            ),
        ));
        Ok(s)
    }

    fn call(&self, name: &str, text: &str, limits: &Limits) -> Result<serde_json::Value, String> {
        let mut cfg = Config::default();
        cfg.consume_fuel(true);
        let engine = Engine::new(&cfg);
        let module = Module::new(&engine, &self.wasm).map_err(|e| e.to_string())?;
        if module.imports().len() != 0 {
            return Err("module imports host functions; plugins must be import-free".into());
        }
        let lim = StoreLimitsBuilder::new()
            .memory_size(limits.memory_bytes)
            .instances(1)
            .memories(1)
            .tables(1)
            .build();
        let mut store = Store::new(&engine, lim);
        store.limiter(|l| l);
        store.set_fuel(limits.fuel).map_err(|e| e.to_string())?;
        let inst = <Linker<StoreLimits>>::new(&engine)
            .instantiate_and_start(&mut store, &module)
            .map_err(|e| e.to_string())?;
        let memory = inst
            .get_memory(&store, "memory")
            .ok_or("plugin exports no memory")?;
        let alloc = inst
            .get_typed_func::<u32, u32>(&store, "cl_alloc")
            .map_err(|e| e.to_string())?;
        let run = inst
            .get_typed_func::<(u32, u32), u64>(&store, "cl_import")
            .map_err(|e| e.to_string())?;
        let input = serde_json::to_vec(&serde_json::json!({"name": name, "text": text}))
            .map_err(|e| e.to_string())?;
        let p = alloc
            .call(&mut store, input.len() as u32)
            .map_err(|e| format!("trap: {e}"))?;
        memory
            .write(&mut store, p as usize, &input)
            .map_err(|e| e.to_string())?;
        let packed = run
            .call(&mut store, (p, input.len() as u32))
            .map_err(|e| format!("trap: {e}"))?;
        let (op, n) = ((packed >> 32) as usize, (packed & 0xffff_ffff) as usize);
        if n > limits.memory_bytes {
            return Err("result larger than the memory limit".into());
        }
        let mut buf = vec![0u8; n];
        memory
            .read(&store, op, &mut buf)
            .map_err(|e| e.to_string())?;
        serde_json::from_slice(&buf).map_err(|e| format!("result is not JSON: {e}"))
    }
}

/// Longest `pattern` a plugin may propose (the same order as hand-written schemas).
const MAX_PATTERN_LEN: usize = 1024;

fn bad(d: &mut Vec<Diagnostic>, path: &str, msg: impl Into<String>) {
    d.push(Diagnostic::error("PLUGIN_BAD_TYPE", path, msg));
}

/// Strict re-validation of a plugin-proposed type. Serde already rejected unknown keys; this
/// checks the invariants the verifier and runtime rely on, so a malformed type is refused
/// (`PLUGIN_BAD_TYPE`) instead of producing proofs the runtime cannot honour.
fn walk(ty: &Ty, path: &str, ents: &BTreeMap<String, Ty>, d: &mut Vec<Diagnostic>) {
    match ty {
        Ty::Ref { name } if !ents.contains_key(name) => d.push(Diagnostic::error(
            "PLUGIN_BAD_REF",
            path,
            format!("reference to unknown entity '{name}'"),
        )),
        Ty::Ref { .. } | Ty::Bool | Ty::Date => {}
        Ty::Timestamp { .. } => check_structure(ty, path, d),
        Ty::Nullable { of } => {
            if matches!(**of, Ty::Nullable { .. } | Ty::Null) {
                bad(d, path, "nullable must wrap a non-null value type");
            }
            walk(of, path, ents, d);
        }
        Ty::TaggedUnion { cases, .. } => {
            check_structure(ty, path, d);
            for c in cases {
                let at = format!("{path}/<{}>", c.tag);
                // A reference must name a record: the case is an object plus its tag.
                let target = match &c.ty {
                    Ty::Ref { name } => ents.get(name),
                    t => Some(t),
                };
                if target.is_some_and(|t| !matches!(t, Ty::Record { .. } | Ty::Opaque { .. })) {
                    bad(d, &at, "union case must be a record");
                }
                walk(&c.ty, &at, ents, d);
            }
        }
        Ty::Null => bad(d, path, "the internal null type is not a schema type"),
        Ty::Opaque { reason } => d.push(Diagnostic::warning(
            "UNSUPPORTED_CONSTRUCT",
            path,
            reason.clone(),
        )),
        Ty::Int { min, max } => {
            if let (Some(lo), Some(hi)) = (min, max)
                && lo > hi
            {
                bad(d, path, format!("int range is empty (min {lo} > max {hi})"));
            }
        }
        Ty::Decimal {
            precision,
            scale,
            min,
            max,
            max_fraction_digits,
        } => {
            let cap = contractlens_core::decimal::MAX_SCALE;
            if *precision == 0 || *precision > cap {
                bad(
                    d,
                    path,
                    format!("decimal precision {precision} is outside 1..={cap}"),
                );
            } else if scale > precision {
                bad(
                    d,
                    path,
                    format!("decimal scale {scale} exceeds precision {precision}"),
                );
            } else if max_fraction_digits.is_some_and(|f| f > *scale) {
                bad(d, path, "maxFractionDigits exceeds the decimal scale");
            } else if [min, max]
                .into_iter()
                .flatten()
                .any(|b| contractlens_core::decimal::parse_decimal(b).is_err())
            {
                bad(d, path, "decimal bound is not an exact decimal literal");
            } else if ty.decimal_unit_bounds().is_some_and(|(lo, hi)| lo > hi) {
                bad(d, path, "decimal range is empty");
            }
        }
        Ty::Enum { values } => {
            let set: std::collections::BTreeSet<&String> = values.iter().collect();
            if values.is_empty() {
                bad(d, path, "enum has no values");
            } else if set.len() != values.len() {
                bad(d, path, "enum values are not unique");
            }
        }
        Ty::String {
            min_len,
            max_len,
            pattern,
            format,
            charset,
        } => {
            if let Some(cs) = charset
                && let Err(e) = contractlens_core::schema::charset_matches(cs, "")
            {
                bad(d, path, e);
            }
            if max_len.is_some_and(|m| m < *min_len) {
                bad(d, path, "string maxLen is below minLen");
            }
            if !matches!(format.as_deref(), None | Some("date-time" | "date")) {
                bad(
                    d,
                    path,
                    format!(
                        "unsupported string format '{}'",
                        format.as_deref().unwrap_or("")
                    ),
                );
            }
            check_pattern(pattern.as_deref(), path, d);
        }
        Ty::Identifier {
            max_len, pattern, ..
        } => {
            if *max_len == Some(0) {
                bad(d, path, "identifier maxLen 0 admits no value");
            }
            check_pattern(pattern.as_deref(), path, d);
        }
        Ty::Record { fields, .. } => {
            let mut seen = std::collections::BTreeSet::new();
            for f in fields {
                if f.name.is_empty() || !seen.insert(f.name.as_str()) {
                    bad(
                        d,
                        path,
                        format!("field name '{}' is empty or duplicated", f.name),
                    );
                }
                if matches!(f.ty, Ty::Nullable { .. }) {
                    bad(d, path, contractlens_core::schema::NULLABLE_FIELD);
                }
                walk(&f.ty, &format!("{path}/{}", f.name), ents, d);
            }
        }
        Ty::Vector {
            item,
            min_len,
            max_len,
            ..
        } => {
            if max_len.is_some_and(|m| m < *min_len) {
                bad(d, path, "list maxLen is below minLen");
            }
            walk(item, &format!("{path}/[]"), ents, d)
        }
    }
}

/// The structural rules of the core type system (timestamp precision, union tags).
fn check_structure(ty: &Ty, path: &str, d: &mut Vec<Diagnostic>) {
    let shallow = match ty {
        // Case types are walked by the caller with entity references resolved.
        Ty::TaggedUnion {
            discriminator,
            cases,
        } => Ty::TaggedUnion {
            discriminator: discriminator.clone(),
            cases: cases
                .iter()
                .map(|c| contractlens_core::schema::UnionCase {
                    tag: c.tag.clone(),
                    ty: match &c.ty {
                        Ty::Record { fields, closed } => Ty::Record {
                            fields: fields
                                .iter()
                                .map(|f| contractlens_core::schema::Field {
                                    ty: Ty::Bool,
                                    ..f.clone()
                                })
                                .collect(),
                            closed: *closed,
                        },
                        other => other.clone(),
                    },
                })
                .collect(),
        },
        t => t.clone(),
    };
    for (p, m) in shallow.structure_errors() {
        bad(d, &format!("{path}{p}"), m);
    }
}

fn check_pattern(p: Option<&str>, path: &str, d: &mut Vec<Diagnostic>) {
    if let Some(p) = p {
        if p.len() > MAX_PATTERN_LEN {
            bad(
                d,
                path,
                format!("pattern longer than {MAX_PATTERN_LEN} bytes"),
            );
        } else if let Err(e) = contractlens_core::schema::pattern_matches(p, "") {
            bad(d, path, e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plugin_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("cl-plugin-unit-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("plugin.json"),
            r#"{"apiVersion":"contractlens.io/v1","kind":"Plugin","name":"t","version":"1.0.0","capabilities":["schema-import"],"wasm":"t.wasm"}"#,
        )
        .unwrap();
        std::fs::write(dir.join("t.wasm"), b"\0asm-not-really").unwrap();
        dir
    }

    #[test]
    fn pins_accept_bare_or_prefixed_hex() {
        let dir = plugin_dir("pin");
        let digest = contractlens_core::digest::sha256(b"\0asm-not-really");
        let hex = digest.strip_prefix("sha256:").unwrap();
        for pin in [digest.clone(), hex.to_string(), hex.to_ascii_uppercase()] {
            let p = Plugin::load(&dir, &pin).unwrap_or_else(|e| panic!("{pin}: {e}"));
            assert_eq!(p.digest, digest);
            assert!(p.manifest_digest.starts_with("sha256:"));
        }
        let e = Plugin::load(&dir, &"0".repeat(64)).err().unwrap();
        assert!(e.contains("does not match"), "{e}");
        assert!(Plugin::load(&dir, "").err().unwrap().contains("not pinned"));
        // Recorded identity carries the digest once, without a doubled prefix.
        let p = Plugin::load(&dir, hex).unwrap();
        let s = p
            .schema_from(
                "x",
                "{}",
                &json!({"ok": {"entities": {"A": {"kind": "bool"}}, "root": "A"}}),
            )
            .unwrap();
        assert_eq!(s.format_version, format!("1.0.0@{digest}"));
        assert!(!s.format_version.contains("sha256:sha256:"));
        assert!(
            s.diagnostics
                .iter()
                .any(|d| d.code == "PLUGIN_IMPORT" && d.message.contains(&p.manifest_digest))
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    fn check(ty: serde_json::Value) -> Result<SchemaIr, Vec<Diagnostic>> {
        let dir = plugin_dir("ty");
        let p = Plugin::load(
            &dir,
            &contractlens_core::digest::sha256(b"\0asm-not-really"),
        )
        .unwrap();
        let r = p.schema_from(
            "x",
            "{}",
            &json!({"ok": {"entities": {"A": {"kind": "record", "closed": true,
                "fields": [{"name": "f", "type": ty, "required": true}]}}, "root": "A"}}),
        );
        std::fs::remove_dir_all(&dir).ok();
        r
    }

    #[test]
    fn plugin_types_are_revalidated() {
        let bad_types = [
            json!({"kind": "decimal", "precision": 60, "scale": 70}),
            json!({"kind": "decimal", "precision": 38, "scale": 2}),
            json!({"kind": "decimal", "precision": 5, "scale": 6}),
            json!({"kind": "decimal", "precision": 0, "scale": 0}),
            json!({"kind": "decimal", "precision": 5, "scale": 2, "min": "x"}),
            json!({"kind": "decimal", "precision": 5, "scale": 2, "min": "9", "max": "1"}),
            json!({"kind": "decimal", "precision": 5, "scale": 2, "maxFractionDigits": 3}),
            json!({"kind": "int", "min": 5, "max": 1}),
            json!({"kind": "enum", "values": []}),
            json!({"kind": "enum", "values": ["a", "a"]}),
            json!({"kind": "string", "minLen": 3, "maxLen": 1}),
            json!({"kind": "string", "pattern": "("}),
            json!({"kind": "string", "pattern": "a".repeat(2000)}),
            json!({"kind": "string", "format": "email"}),
            json!({"kind": "identifier", "maxLen": 0}),
            json!({"kind": "vector", "item": {"kind": "bool"}, "minLen": 2, "maxLen": 1}),
            json!({"kind": "vector", "item": {"kind": "enum", "values": []}}),
            json!({"kind": "null"}),
            json!({"kind": "record", "fields": [
                {"name": "a", "type": {"kind": "bool"}}, {"name": "a", "type": {"kind": "bool"}}]}),
        ];
        for t in bad_types {
            let e = check(t.clone())
                .err()
                .unwrap_or_else(|| panic!("accepted {t}"));
            assert!(e.iter().any(|d| d.code == "PLUGIN_BAD_TYPE"), "{t}: {e:?}");
        }
        let good_types = [
            json!({"kind": "decimal", "precision": 18, "scale": 18}),
            json!({"kind": "decimal", "precision": 12, "scale": 2, "min": "0", "max": "10.5"}),
            json!({"kind": "int", "min": -1, "max": 1}),
            json!({"kind": "enum", "values": ["a", "b"]}),
            json!({"kind": "string", "maxLen": 3, "pattern": "[a-z]+", "format": "date"}),
            json!({"kind": "identifier", "namespace": "uuid", "maxLen": 36}),
            json!({"kind": "vector", "item": {"kind": "int"}, "maxLen": 4}),
            json!({"kind": "opaque", "reason": "map"}),
        ];
        for t in good_types {
            check(t.clone()).unwrap_or_else(|e| panic!("{t}: {e:?}"));
        }
    }
}
