//! Project configuration (`contractlens.yaml`) and schema resolution.
use crate::{Failure, Res};
use contractlens_core::limits::Limits;
use contractlens_core::schema::{AnnotationSet, SchemaIr};
use contractlens_import::{Format, ImportOptions, detect, import};
use contractlens_verify::Profile;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const PROJECT_FILE: &str = "contractlens.yaml";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SchemaEntry {
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// Licence of the schema (SPDX id or free text), recorded in bundle manifests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Policy {
    /// `compile`/`generate`/`bundle export` require a `verified` result unless overridden.
    #[serde(default = "yes")]
    pub require_verified: bool,
    /// The gate fails on UNKNOWN and stale results, not only on validated violations.
    #[serde(default)]
    pub strict_gate: bool,
    /// Bundles must be signed by a trusted key to verify.
    #[serde(default = "yes")]
    pub require_signature: bool,
}

fn yes() -> bool {
    true
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            require_verified: true,
            strict_gate: false,
            require_signature: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectFile {
    pub api_version: String,
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub schemas: BTreeMap<String, SchemaEntry>,
    /// Approved annotation sets (files). A set applies to the schema it names; a set whose
    /// schema digest no longer matches is stale and blocks (CL-FR-08).
    #[serde(default)]
    pub annotations: Vec<String>,
    /// Remote `$ref`s approved by URI with a pinned digest and a local copy.
    #[serde(default)]
    pub approved_refs: BTreeMap<String, ApprovedRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<Profile>,
    #[serde(default)]
    pub policy: Policy,
    /// Hex Ed25519 public key files trusted for bundle verification.
    #[serde(default)]
    pub trusted_keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<String>,
    /// Plugins by name: directory with plugin.json, the pinned module digest and the granted
    /// capabilities.
    #[serde(default)]
    pub plugins: BTreeMap<String, PluginPin>,
    /// Approved typed schema node budget for imports (CL-NFR-02 "larger caps approved"); the
    /// default is 1000 typed nodes. Recorded in every revision imported under it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_limits: Option<contractlens_import::SchemaLimitsProfile>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginPin {
    pub dir: String,
    pub digest: String,
    /// Also pin the plugin version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Granted capabilities. Only `schema-import` is granted by default; a runtime adapter
    /// needs `[runtime-adapter]`.
    #[serde(default = "import_only", skip_serializing_if = "is_import_only")]
    pub capabilities: Vec<String>,
}

fn import_only() -> Vec<String> {
    vec![contractlens_compile::adapter::SCHEMA_IMPORT.into()]
}

fn is_import_only(c: &[String]) -> bool {
    c == import_only()
}

impl PluginPin {
    pub fn grant(&self) -> contractlens_compile::adapter::Grant {
        contractlens_compile::adapter::Grant {
            digest: self.digest.clone(),
            version: self.version.clone(),
            capabilities: self.capabilities.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovedRef {
    pub digest: String,
    pub file: String,
}

#[derive(Clone, Debug)]
pub struct Project {
    pub root: PathBuf,
    pub file: Option<ProjectFile>,
}

pub fn read_text(p: &Path) -> Res<String> {
    let meta =
        std::fs::metadata(p).map_err(|e| Failure::invalid(format!("{}: {e}", p.display())))?;
    if meta.len() > Limits::default().max_bytes as u64 * 4 {
        return Err(Failure::new(
            crate::exit::INVALID,
            "RESOURCE_LIMIT",
            format!("{} is too large", p.display()),
        ));
    }
    std::fs::read_to_string(p).map_err(|e| Failure::invalid(format!("{}: {e}", p.display())))
}

/// Parse YAML/JSON configuration through the restricted front-end into a typed value.
pub fn parse_config<T: serde::de::DeserializeOwned>(text: &str, what: &str) -> Res<T> {
    let parsed = contractlens_core::srcmap::parse(text, &Limits::default())
        .map_err(|d| Failure::invalid(format!("{what}: invalid YAML/JSON")).with_diags(vec![d]))?;
    serde_json::from_value(parsed.value).map_err(|e| Failure::invalid(format!("{what}: {e}")))
}

impl Project {
    /// Find `contractlens.yaml` in `start` or its parents; without one the project is ad hoc.
    pub fn discover(start: &Path) -> Res<Project> {
        let start = std::fs::canonicalize(start).unwrap_or_else(|_| start.to_path_buf());
        let mut cur = Some(start.as_path());
        while let Some(d) = cur {
            let f = d.join(PROJECT_FILE);
            if f.is_file() {
                return Self::open(&f);
            }
            cur = d.parent();
        }
        Ok(Project {
            root: start,
            file: None,
        })
    }

    pub fn open(file: &Path) -> Res<Project> {
        let pf: ProjectFile = parse_config(&read_text(file)?, PROJECT_FILE)?;
        if pf.api_version != contractlens_core::dsl::API_VERSION || pf.kind != "Project" {
            return Err(Failure::invalid(format!(
                "{PROJECT_FILE}: expected apiVersion {} and kind Project",
                contractlens_core::dsl::API_VERSION
            )));
        }
        let root = file.parent().map(Path::to_path_buf).unwrap_or_default();
        Ok(Project {
            root,
            file: Some(pf),
        })
    }

    pub fn name(&self) -> String {
        self.file
            .as_ref()
            .map(|f| f.name.clone())
            .unwrap_or_else(|| "adhoc".into())
    }

    pub fn policy(&self) -> Policy {
        self.file
            .as_ref()
            .map(|f| f.policy.clone())
            .unwrap_or_default()
    }

    pub fn profile(&self) -> Profile {
        self.file
            .as_ref()
            .and_then(|f| f.profile.clone())
            .unwrap_or_default()
    }

    pub fn store_dir(&self) -> PathBuf {
        self.root.join(
            self.file
                .as_ref()
                .and_then(|f| f.store.clone())
                .unwrap_or_else(|| ".contractlens".into()),
        )
    }

    pub fn trusted_keys(&self) -> Res<Vec<ed25519_dalek_key::VerifyingKey>> {
        let mut out = vec![];
        for k in self
            .file
            .as_ref()
            .map(|f| f.trusted_keys.clone())
            .unwrap_or_default()
        {
            let text = read_text(&self.root.join(&k))?;
            out.push(
                contractlens_compile::bundle::verifying_key_from_hex(&text)
                    .map_err(|e| Failure::invalid(format!("{k}: {e}")))?,
            );
        }
        Ok(out)
    }

    fn import_options(&self) -> Res<ImportOptions> {
        let mut o = ImportOptions::new();
        if let Some(f) = &self.file {
            o.schema_limits = f.schema_limits.clone();
            for (uri, r) in &f.approved_refs {
                let text = read_text(&self.root.join(&r.file))?;
                o.approved_refs
                    .insert(uri.clone(), (r.digest.clone(), text));
            }
        }
        Ok(o)
    }

    /// Import a schema file (format auto-detected unless given).
    pub fn import_file(&self, path: &Path, format: Option<&str>, csv_infer: bool) -> Res<SchemaIr> {
        let text = read_text(path)?;
        if let Some(pname) = format.and_then(|f| f.strip_prefix("plugin:")) {
            return self.import_with_plugin(pname, path, &text);
        }
        let fname = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let fmt = match format {
            Some(f) => Format::parse(f)
                .ok_or_else(|| Failure::invalid(format!("unknown schema format '{f}'")))?,
            None => detect(&fname, &text).ok_or_else(|| {
                Failure::invalid(format!(
                    "cannot detect the schema format of {}; pass --format",
                    path.display()
                ))
            })?,
        };
        let mut o = self.import_options()?;
        o.csv_infer = csv_infer;
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "schema".into());
        let mut s = import(&stem, &text, fmt, &o).map_err(|d| {
            Failure::invalid(format!("{} could not be imported", path.display())).with_diags(d)
        })?;
        self.apply_annotations(&mut s, path)?;
        Ok(s)
    }

    fn import_with_plugin(&self, pname: &str, path: &Path, text: &str) -> Res<SchemaIr> {
        let pin = self
            .file
            .as_ref()
            .and_then(|f| f.plugins.get(pname).cloned())
            .ok_or_else(|| {
                Failure::policy(format!(
                    "plugin '{pname}' is not declared in the project file"
                ))
            })?;
        let plugin = contractlens_compile::plugin::Plugin::load_granted(
            &self.root.join(&pin.dir),
            &pin.grant(),
        )
        .map_err(|e| Failure::policy(e.to_string()))?;
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "schema".into());
        let mut s = plugin
            .import_with(
                &stem,
                text,
                &contractlens_compile::host::Limits::default(),
                &self.import_options()?,
                None,
            )
            .map_err(|d| {
                Failure::invalid(format!("{} could not be imported", path.display())).with_diags(d)
            })?;
        self.apply_annotations(&mut s, path)?;
        Ok(s)
    }

    /// Apply the annotation sets that name this schema (by its project schema name, or by the
    /// file stem for a schema file outside `schemas`). A set for this schema whose digest no
    /// longer matches reports `ANNOTATIONS_STALE`, which blocks compilation (CL-FR-08).
    fn apply_annotations(&self, s: &mut SchemaIr, path: &Path) -> Res<()> {
        let same = |a: &Path, b: &Path| {
            a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
        };
        let mut names: Vec<String> = self
            .file
            .as_ref()
            .map(|f| {
                f.schemas
                    .iter()
                    .filter(|(_, e)| same(&self.root.join(&e.file), path))
                    .map(|(n, _)| n.clone())
                    .collect()
            })
            .unwrap_or_default();
        names.push(s.name.clone());
        for a in self
            .file
            .as_ref()
            .map(|f| f.annotations.clone())
            .unwrap_or_default()
        {
            let set: AnnotationSet = parse_config(&read_text(&self.root.join(&a))?, &a)?;
            if names.iter().any(|n| set.names(n)) {
                let d = set.apply(s);
                s.diagnostics.extend(d);
            }
        }
        Ok(())
    }

    /// Resolve a schema reference of a mapping: a project schema name, or a file path
    /// relative to the mapping file, then to the project root.
    pub fn resolve_schema(
        &self,
        name: &str,
        format: Option<&str>,
        mapping_dir: &Path,
    ) -> Res<SchemaIr> {
        if let Some(e) = self.file.as_ref().and_then(|f| f.schemas.get(name)) {
            let mut s = self.import_file(
                &self.root.join(&e.file),
                format.or(e.format.as_deref()),
                false,
            )?;
            s.name = name.into();
            return Ok(s);
        }
        for base in [mapping_dir, self.root.as_path()] {
            let p = base.join(name);
            if p.is_file() {
                return self.import_file(&p, format, false);
            }
        }
        Err(Failure::invalid(format!(
            "schema '{name}' is neither a project schema nor a file"
        )))
    }
}

/// Re-export so callers do not depend on the signature crate directly.
pub mod ed25519_dalek_key {
    pub use contractlens_compile::bundle::VerifyingKey;
}
