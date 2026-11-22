//! Schema-import plugins (CL-FR-35): import-free WebAssembly modules, pinned by SHA-256 in the
//! project file and executed in the same wasmi sandbox as artifacts (fuel + memory caps).
//!
//! A plugin only proposes canonical types. The host re-validates them strictly (unknown keys
//! are rejected, every `ref` must resolve), computes the digest itself and records the plugin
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
    pub digest: String,
    wasm: Vec<u8>,
}

impl Plugin {
    /// Load `<dir>/plugin.json` and its module; refuse unless the module digest equals `pin`.
    pub fn load(dir: &Path, pin: &str) -> Result<Plugin, String> {
        let m: PluginManifest = serde_json::from_slice(
            &std::fs::read(dir.join("plugin.json")).map_err(|e| format!("plugin.json: {e}"))?,
        )
        .map_err(|e| format!("plugin.json: {e}"))?;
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
        if !pin.is_empty() && digest != pin && format!("sha256:{digest}") != pin {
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
            wasm,
        })
    }

    pub fn import(
        &self,
        name: &str,
        text: &str,
        limits: &Limits,
    ) -> Result<SchemaIr, Vec<Diagnostic>> {
        let fail = |m: String| {
            vec![Diagnostic::error(
                "PLUGIN_FAILED",
                "",
                format!("plugin '{}': {m}", self.manifest.name),
            )]
        };
        let out = self.call(name, text, limits).map_err(fail)?;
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
            &format!("{}@sha256:{}", self.manifest.version, self.digest),
            contractlens_core::digest::sha256(text.as_bytes()),
        );
        let mut diags = vec![];
        for (ename, ty) in &entities {
            walk(ty, &format!("/{ename}"), &entities, &mut diags);
        }
        if diags.iter().any(|d| d.code == "PLUGIN_BAD_REF") {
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
                "imported by plugin {} {} (sha256 {}); review the canonical types before approving proofs",
                self.manifest.name, self.manifest.version, self.digest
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

fn walk(ty: &Ty, path: &str, ents: &BTreeMap<String, Ty>, d: &mut Vec<Diagnostic>) {
    match ty {
        Ty::Ref { name } if !ents.contains_key(name) => d.push(Diagnostic::error(
            "PLUGIN_BAD_REF",
            path,
            format!("reference to unknown entity '{name}'"),
        )),
        Ty::Opaque { reason } => d.push(Diagnostic::warning(
            "UNSUPPORTED_CONSTRUCT",
            path,
            reason.clone(),
        )),
        Ty::Record { fields, .. } => {
            for f in fields {
                walk(&f.ty, &format!("{path}/{}", f.name), ents, d);
            }
        }
        Ty::Vector { item, .. } => walk(item, &format!("{path}/[]"), ents, d),
        _ => {}
    }
}
