//! Artifact backends and signed bundles.
pub mod bundle;
pub mod host;
pub mod plugin;
pub mod runtime;
pub mod wrappers;
pub mod zipfile;

use contractlens_core::ir::TransformIr;

/// All generated artifact files for a mapping: patched WASM module, Python package and
/// TypeScript package (each wrapper ships its own copy of the module).
pub fn artifacts(
    ir: &TransformIr,
    runtime_wasm: &[u8],
    name: &str,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let wasm = runtime::patch(runtime_wasm, ir)?;
    let module = wrappers_name(name);
    let mut files = vec![("wasm/mapping.wasm".to_string(), wasm.clone())];
    files.extend(wrappers::python_package(ir, &module));
    files.push((format!("python/{module}/runtime.wasm"), wasm.clone()));
    files.extend(wrappers::ts_package(ir, &module));
    files.push(("ts/runtime.wasm".into(), wasm));
    Ok(files)
}

pub fn wrappers_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("contractlens_{}", s.trim_matches('_'))
}
