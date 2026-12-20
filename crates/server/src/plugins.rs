//! Plugins of the server (CL-FR-35, spec §17.2 "trusted admin installs explicitly"). They come
//! from the operator's configuration only: no endpoint uploads, names a path to or enables one.
//! Every plugin is loaded under its pin when the server starts and stays in memory, so a module
//! replaced on disk later is not used.
use crate::problem::Problem;
use axum::http::StatusCode;
use contractlens_core::schema::SchemaIr;
use contractlens_engine::adapters::{Installed, install};
use contractlens_engine::project::PluginPin;
use contractlens_import::ImportOptions;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub type Plugins = BTreeMap<String, Installed>;

/// Load the configured plugins. One that is unpinned, changed or not granted what it declares
/// stops the start-up instead of being left out silently.
pub fn load(cfg: &BTreeMap<String, PluginPin>) -> Result<Plugins, String> {
    cfg.iter()
        .map(|(name, pin)| {
            let p = install(name, pin, Path::new(""))
                .map_err(|e| format!("plugins.{name}: {}: {e}", e.code()))?;
            tracing::info!(plugin = %name, identity = %p.describe(), "plugin installed");
            Ok((name.clone(), p))
        })
        .collect()
}

/// Stops the guest when the request that waits for it is dropped.
struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Import a document with an installed schema-import plugin, under the limits and checks of the
/// built-in importers.
pub async fn import(
    plugins: &Plugins,
    plugin: &str,
    name: &str,
    text: &str,
    opts: &ImportOptions,
) -> Result<SchemaIr, Problem> {
    let Some(Installed::Importer(p)) = plugins.get(plugin) else {
        return Err(Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "UNSUPPORTED",
            format!(
                "schema format 'plugin:{plugin}' needs an installed, pinned schema-import plugin; the operator installed none under this name"
            ),
        ));
    };
    let (p, name, text, opts) = (p.clone(), name.to_string(), text.to_string(), opts.clone());
    let cancel = Arc::new(AtomicBool::new(false));
    let _stop = CancelOnDrop(cancel.clone());
    tokio::task::spawn_blocking(move || {
        let limits = contractlens_compile::host::Limits::default();
        p.import_with(&name, &text, &limits, &opts, Some(&cancel))
    })
    .await
    .map_err(Problem::internal)?
    .map_err(|d| {
        Problem::invalid("schema could not be imported").with_fields(
            d.iter()
                .map(|x| serde_json::to_value(x).expect("diag"))
                .collect(),
        )
    })
}

/// The plugin a requested schema format names, for the revision and the audit event (null: a
/// built-in importer). It goes by the requested format, not by the result: a schema IR document
/// that only claims a plugin format is not attributed to a plugin.
pub fn identity(plugins: &Plugins, format: Option<&str>) -> Value {
    format
        .and_then(|f| f.strip_prefix("plugin:"))
        .and_then(|n| plugins.get(n))
        .map_or(Value::Null, Installed::describe)
}
