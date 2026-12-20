//! Local content-addressed result store (`.contractlens/results/<id>/`).
use crate::{Failure, Res};
use contractlens_core::ir::TransformIr;
use contractlens_core::schema::SchemaIr;
use contractlens_verify::Report;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ResultMeta {
    pub id: String,
    /// `verification` or `composition`.
    pub kind: String,
    pub name: String,
    pub created_at: u64,
    /// Mapping files relative to the project root (used for staleness checks).
    pub mapping_paths: Vec<String>,
    pub mapping_digests: Vec<String>,
    pub ir_digests: Vec<String>,
    pub source_schema_digests: Vec<String>,
    pub target_schema_digests: Vec<String>,
    pub verdict: String,
}

#[derive(Clone, Debug)]
pub struct Stored {
    pub meta: ResultMeta,
    pub report: Report,
    pub irs: Vec<TransformIr>,
    pub specs: Vec<String>,
    pub schemas: Vec<(SchemaIr, SchemaIr)>,
}

fn write_atomic(p: &Path, bytes: &[u8]) -> Res<()> {
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, bytes).map_err(|e| Failure::infra(format!("{}: {e}", tmp.display())))?;
    std::fs::rename(&tmp, p).map_err(|e| Failure::infra(format!("{}: {e}", p.display())))
}

fn json<T: Serialize>(v: &T) -> Vec<u8> {
    let mut b = serde_json::to_vec_pretty(v).expect("json");
    b.push(b'\n');
    b
}

pub fn results_dir(store: &Path) -> PathBuf {
    store.join("results")
}

pub fn save(store: &Path, s: &mut Stored) -> Res<String> {
    let key = format!(
        "{}|{}",
        s.meta.ir_digests.join(","),
        contractlens_core::value::canonical_json(&serde_json::to_value(&s.report).expect("report"))
    );
    let id = contractlens_core::digest::sha256(key.as_bytes())[7..19].to_string();
    s.meta.id = id.clone();
    let dir = results_dir(store).join(&id);
    std::fs::create_dir_all(&dir).map_err(|e| Failure::infra(format!("{}: {e}", dir.display())))?;
    write_atomic(&dir.join("meta.json"), &json(&s.meta))?;
    write_atomic(&dir.join("report.json"), &json(&s.report))?;
    for (i, ir) in s.irs.iter().enumerate() {
        write_atomic(&dir.join(format!("ir-{i}.json")), &json(ir))?;
        write_atomic(
            &dir.join(format!("mapping-{i}.yaml")),
            s.specs[i].as_bytes(),
        )?;
        write_atomic(
            &dir.join(format!("source-{i}.json")),
            &json(&s.schemas[i].0),
        )?;
        write_atomic(
            &dir.join(format!("target-{i}.json")),
            &json(&s.schemas[i].1),
        )?;
    }
    write_atomic(&store.join("latest"), id.as_bytes())?;
    Ok(id)
}

fn read_json<T: serde::de::DeserializeOwned>(p: &Path) -> Res<T> {
    let b = std::fs::read(p).map_err(|e| Failure::invalid(format!("{}: {e}", p.display())))?;
    serde_json::from_slice(&b)
        .map_err(|e| Failure::invalid(format!("{} is corrupt: {e}", p.display())))
}

/// Resolve `latest`, a full id or a unique prefix (at least 4 characters).
pub fn resolve(store: &Path, id: &str) -> Res<String> {
    let id = if id == "latest" {
        std::fs::read_to_string(store.join("latest"))
            .map_err(|_| Failure::invalid("no results stored yet"))?
            .trim()
            .to_string()
    } else {
        id.to_string()
    };
    if id.len() < 4 || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(Failure::invalid(format!("'{id}' is not a result id")));
    }
    let dir = results_dir(store);
    let mut hits = vec![];
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.starts_with(&id) {
                hits.push(n);
            }
        }
    }
    match hits.len() {
        1 => Ok(hits.remove(0)),
        0 => Err(Failure::invalid(format!(
            "result '{id}' not found in {}",
            dir.display()
        ))),
        _ => Err(Failure::invalid(format!("result id '{id}' is ambiguous"))),
    }
}

pub fn load(store: &Path, id: &str) -> Res<Stored> {
    let id = resolve(store, id)?;
    let dir = results_dir(store).join(&id);
    let meta: ResultMeta = read_json(&dir.join("meta.json"))?;
    let report: Report = read_json(&dir.join("report.json"))?;
    let mut irs = vec![];
    let mut specs = vec![];
    let mut schemas = vec![];
    for i in 0..meta.ir_digests.len() {
        let ir: TransformIr = read_json(&dir.join(format!("ir-{i}.json")))?;
        if ir.digest() != meta.ir_digests[i] {
            return Err(Failure::invalid(format!(
                "stored IR {i} of result {id} does not match its digest (tampered store)"
            )));
        }
        irs.push(ir);
        specs.push(
            std::fs::read_to_string(dir.join(format!("mapping-{i}.yaml")))
                .map_err(|e| Failure::invalid(e.to_string()))?,
        );
        schemas.push((
            read_json(&dir.join(format!("source-{i}.json")))?,
            read_json(&dir.join(format!("target-{i}.json")))?,
        ));
    }
    Ok(Stored {
        meta,
        report,
        irs,
        specs,
        schemas,
    })
}

pub fn list(store: &Path) -> Vec<ResultMeta> {
    let mut out = vec![];
    if let Ok(rd) = std::fs::read_dir(results_dir(store)) {
        for e in rd.flatten() {
            if let Ok(m) = read_json::<ResultMeta>(&e.path().join("meta.json")) {
                out.push(m);
            }
        }
    }
    out.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(a.id.cmp(&b.id)));
    out
}
