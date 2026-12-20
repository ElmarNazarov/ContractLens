//! Validation of live requests and responses against schemas/openapi.json (SD-04): the
//! operation, its declared status codes and media types, and the JSON Schema 2020-12 of the
//! body. The shared harness checks every response of every test it serves.
#![allow(dead_code)]
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

pub struct Contract {
    pub doc: Value,
    compiled: Mutex<HashMap<String, Arc<(boon::Schemas, boon::SchemaIndex)>>>,
}

/// What a checked response was: the operation as documented, and whether it succeeded.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Checked {
    pub method: String,
    pub path: String,
    pub success: bool,
}

pub fn contract() -> &'static Contract {
    static C: OnceLock<Contract> = OnceLock::new();
    C.get_or_init(|| Contract {
        doc: serde_json::from_str(include_str!("../../../../schemas/openapi.json")).unwrap(),
        compiled: Mutex::default(),
    })
}

impl Contract {
    /// Every documented operation as (METHOD, path template).
    pub fn operations(&self) -> Vec<(String, String)> {
        let mut out = vec![];
        for (path, ops) in self.doc["paths"].as_object().unwrap() {
            for m in ops.as_object().unwrap().keys() {
                out.push((m.to_uppercase(), path.clone()));
            }
        }
        out
    }

    /// The documented path template a request path matches.
    pub fn template(&self, method: &str, path: &str) -> Option<&str> {
        let want: Vec<&str> = path.split('/').collect();
        let method = method.to_lowercase();
        self.doc["paths"]
            .as_object()
            .unwrap()
            .iter()
            .find(|(t, ops)| {
                let have: Vec<&str> = t.split('/').collect();
                ops.get(&method).is_some()
                    && have.len() == want.len()
                    && have
                        .iter()
                        .zip(&want)
                        .all(|(h, w)| h == w || (h.starts_with('{') && !w.is_empty()))
            })
            .map(|(t, _)| t.as_str())
    }

    pub fn operation(&self, method: &str, template: &str) -> &Value {
        &self.doc["paths"][template][method.to_lowercase()]
    }

    /// Validate `v` against a schema of the document (component references resolve).
    pub fn validate(&self, schema: &Value, v: &Value) -> Result<(), String> {
        let key = schema.to_string();
        let compiled = self.compiled.lock().unwrap().get(&key).cloned();
        let c = match compiled {
            Some(c) => c,
            None => {
                let root = json!({
                    "$schema": "https://json-schema.org/draft/2020-12/schema",
                    "allOf": [schema], "components": self.doc["components"],
                });
                let (mut schemas, mut compiler) = (boon::Schemas::new(), boon::Compiler::new());
                let at = "https://contractlens.test/openapi.json";
                compiler.add_resource(at, root).map_err(|e| e.to_string())?;
                let index = compiler
                    .compile(at, &mut schemas)
                    .map_err(|e| format!("{e:#}"))?;
                let c = Arc::new((schemas, index));
                self.compiled.lock().unwrap().insert(key, c.clone());
                c
            }
        };
        c.0.validate(v, c.1).map_err(|e| format!("{e:#}"))
    }

    /// The request body schema of an operation.
    pub fn request_schema(&self, method: &str, template: &str) -> Option<&Value> {
        self.operation(method, template)
            .pointer("/requestBody/content/application~1json/schema")
    }

    /// Check a response: a documented operation answers with a declared status, the declared
    /// media type and a body that matches its schema; every error is a problem document whose
    /// `status` is the HTTP status. `None` for a request outside the document, which must fail.
    pub fn response(
        &self,
        method: &str,
        path: &str,
        status: u16,
        media: &str,
        bytes: &[u8],
    ) -> Result<Option<Checked>, String> {
        let media = media.split(';').next().unwrap_or("").trim();
        let at = format!("{method} {path} {status}");
        let success = (200..300).contains(&status);
        let template = self.template(method, path);
        if !success {
            if media != "application/problem+json" {
                return Err(format!("{at}: an error must be a problem, got '{media}'"));
            }
            let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("{at}: {e}"))?;
            if v["status"] != json!(status) {
                return Err(format!("{at}: problem status {}", v["status"]));
            }
            self.validate(&json!({"$ref": "#/components/schemas/Problem"}), &v)
                .map_err(|e| format!("{at}: {e}"))?;
            return Ok(template.map(|t| Checked {
                method: method.into(),
                path: t.into(),
                success,
            }));
        }
        let t = template.ok_or_else(|| format!("{at}: not a documented operation"))?;
        let declared = &self.operation(method, t)["responses"][status.to_string()];
        let content = declared["content"]
            .as_object()
            .ok_or_else(|| format!("{at}: status is not declared"))?;
        let schema = content
            .get(media)
            .ok_or_else(|| format!("{at}: media type '{media}' is not declared"))?;
        if let Some(s) = schema.get("schema") {
            let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("{at}: {e}"))?;
            self.validate(s, &v).map_err(|e| format!("{at}: {e}"))?;
        }
        Ok(Some(Checked {
            method: method.into(),
            path: t.into(),
            success,
        }))
    }
}
