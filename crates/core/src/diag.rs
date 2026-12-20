use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct Span {
    pub line: usize,
    pub col: usize,
}

/// A diagnostic with a stable machine code, a JSON-pointer like location inside the
/// source document, and a line/column span when the front-end tracked one.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct Diagnostic {
    pub code: String,
    pub severity: Severity,
    pub message: String,
    #[serde(default)]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<Span>,
}

impl Diagnostic {
    pub fn error(code: &str, path: impl Into<String>, msg: impl Into<String>) -> Self {
        Diagnostic {
            code: code.into(),
            severity: Severity::Error,
            message: msg.into(),
            path: path.into(),
            span: None,
        }
    }
    pub fn warning(code: &str, path: impl Into<String>, msg: impl Into<String>) -> Self {
        Diagnostic {
            code: code.into(),
            severity: Severity::Warning,
            message: msg.into(),
            path: path.into(),
            span: None,
        }
    }
    pub fn info(code: &str, path: impl Into<String>, msg: impl Into<String>) -> Self {
        Diagnostic {
            code: code.into(),
            severity: Severity::Info,
            message: msg.into(),
            path: path.into(),
            span: None,
        }
    }
}

pub fn has_errors(d: &[Diagnostic]) -> bool {
    d.iter().any(|x| x.severity == Severity::Error)
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sev = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        };
        match &self.span {
            Some(s) => write!(
                f,
                "{sev}[{}] {}:{} {}: {}",
                self.code, s.line, s.col, self.path, self.message
            ),
            None => write!(f, "{sev}[{}] {}: {}", self.code, self.path, self.message),
        }
    }
}
