//! Plugins of a project (CL-FR-35): what the operator declared, pinned and granted in
//! `contractlens.yaml` (or in the server configuration), and the host that runs the granted
//! runtime adapters while mappings are evaluated.
use crate::project::{PluginPin, Project};
use crate::{Failure, Res};
use contractlens_compile::adapter::{
    self, ADAPTER_KIND, Adapter, AdapterError, AdapterLimits, AdapterSet, RUNTIME_ADAPTER,
};
use contractlens_compile::plugin::Plugin;
use contractlens_core::diag::Diagnostic;
use contractlens_core::ir::TransformIr;
use contractlens_core::plugin_op;
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// An installed plugin: declared by the operator, pinned and loaded.
#[derive(Clone)]
pub enum Installed {
    Importer(Arc<Plugin>),
    Adapter(Arc<Adapter>),
}

impl Installed {
    pub fn name(&self) -> &str {
        match self {
            Installed::Importer(p) => &p.manifest.name,
            Installed::Adapter(a) => &a.manifest.name,
        }
    }

    /// Identity recorded in provenance, audit events and the capabilities list.
    pub fn describe(&self) -> serde_json::Value {
        match self {
            Installed::Importer(p) => serde_json::json!({
                "name": p.manifest.name, "version": p.manifest.version, "digest": p.digest,
                "manifestDigest": p.manifest_digest, "capabilities": p.manifest.capabilities,
                "formats": p.manifest.formats}),
            Installed::Adapter(a) => serde_json::json!({
                "name": a.manifest.name, "version": a.manifest.version, "digest": a.digest,
                "manifestDigest": a.manifest_digest, "capabilities": a.manifest.capabilities,
                "abiVersion": a.manifest.abi_version,
                "operations": a.manifest.operations.keys().collect::<Vec<_>>()}),
        }
    }
}

/// Load one declared plugin under its pin. `root`: what a relative `dir` is relative to.
pub fn install(name: &str, pin: &PluginPin, root: &Path) -> Result<Installed, AdapterError> {
    let dir = root.join(&pin.dir);
    let grant = pin.grant();
    let kind = contractlens_compile::plugin::manifest_kind(&dir)?;
    let p = if kind == ADAPTER_KIND {
        Installed::Adapter(Arc::new(Adapter::load(&dir, &grant)?))
    } else {
        Installed::Importer(Arc::new(Plugin::load_granted(&dir, &grant)?))
    };
    if p.name() != name && matches!(p, Installed::Adapter(_)) {
        return Err(AdapterError::Invalid(format!(
            "plugin '{}' is declared under the name '{name}'",
            p.name()
        )));
    }
    Ok(p)
}

/// The runtime adapters among installed plugins.
pub fn adapters_of<'a>(installed: impl IntoIterator<Item = &'a Installed>) -> Vec<Arc<Adapter>> {
    installed
        .into_iter()
        .filter_map(|p| match p {
            Installed::Adapter(a) => Some(a.clone()),
            Installed::Importer(_) => None,
        })
        .collect()
}

/// Compatibility check before anything runs: every plugin operation of `ir` must be installed
/// at the pinned digest, granted, and used with its declared types.
pub fn preflight(ir: &TransformIr, adapters: &[Arc<Adapter>]) -> Vec<Diagnostic> {
    let installed = adapters.iter().map(|a| a.as_ref());
    adapter::check_uses(installed, &plugin_op::uses(ir))
        .into_iter()
        .map(|(at, e)| {
            let code = match e {
                AdapterError::Input(_) | AdapterError::Result(_) => "PLUGIN_CONTRACT_MISMATCH",
                AdapterError::DigestMismatch(_) => "PLUGIN_DIGEST_MISMATCH",
                _ => "PLUGIN_NOT_INSTALLED",
            };
            Diagnostic::error(code, at, e.to_string())
        })
        .collect()
}

/// Let `adapters` serve the plugin operations of the mappings evaluated on this thread while the
/// guard lives, within the default limits. Any other plugin operation is denied.
#[must_use]
pub fn serve(adapters: Vec<Arc<Adapter>>, cancel: Option<Arc<AtomicBool>>) -> plugin_op::HostGuard {
    let set = AdapterSet::new(adapters, AdapterLimits::default(), cancel);
    plugin_op::install(Rc::new(set))
}

impl Project {
    /// The granted runtime adapters that `irs` call, loaded and checked against their pins.
    /// Empty when no mapping calls a plugin, so other projects never load one.
    pub fn adapters_for<'a>(
        &self,
        irs: impl IntoIterator<Item = &'a TransformIr>,
    ) -> Res<Vec<Arc<Adapter>>> {
        let mut out: BTreeMap<String, Arc<Adapter>> = BTreeMap::new();
        for ir in irs {
            for u in plugin_op::uses(ir) {
                let name = u.call.plugin;
                let Some(pin) = self.file.as_ref().and_then(|f| f.plugins.get(name)) else {
                    return Err(Failure::policy(format!(
                        "plugin '{name}' is not declared in the project file"
                    )));
                };
                if out.contains_key(name) {
                    continue;
                }
                match install(name, pin, &self.root) {
                    Ok(Installed::Adapter(a)) => {
                        out.insert(name.into(), a);
                    }
                    Ok(Installed::Importer(_)) => {
                        return Err(Failure::policy(format!(
                            "plugin '{name}' has no {RUNTIME_ADAPTER} capability"
                        )));
                    }
                    Err(e) => return Err(Failure::policy(e.to_string())),
                }
            }
        }
        Ok(out.into_values().collect())
    }
}
