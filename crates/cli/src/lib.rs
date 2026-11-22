//! The local ContractLens engine shared by the CLI, the REST server and the MCP bridge:
//! project configuration, schema resolution, the check/verify/compile/bundle pipeline and the
//! content-addressed local result store.
pub mod engine;
pub mod project;
pub mod store;
pub mod suggest;

pub use engine::*;

/// Documented process exit codes (§17.1).
pub mod exit {
    /// Operation completed as expected (not a universal safety claim).
    pub const OK: u8 = 0;
    /// Invalid input, policy violation or blocked operation.
    pub const INVALID: u8 = 2;
    /// A validated violation / known failed condition.
    pub const VIOLATION: u8 = 3;
    /// Inconclusive, unsupported or unapproved.
    pub const INCONCLUSIVE: u8 = 4;
    /// Infrastructure error (solver, runtime, filesystem).
    pub const INFRA: u8 = 5;
}

/// An error that carries its exit code, stable code and diagnostics.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Failure {
    #[serde(skip)]
    pub exit: u8,
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<contractlens_core::diag::Diagnostic>,
}

impl Failure {
    pub fn new(exit: u8, code: &str, message: impl Into<String>) -> Self {
        Failure {
            exit,
            code: code.into(),
            message: message.into(),
            diagnostics: vec![],
        }
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(exit::INVALID, "INVALID_INPUT", message)
    }
    pub fn policy(message: impl Into<String>) -> Self {
        Self::new(exit::INVALID, "POLICY_DENIED", message)
    }
    pub fn infra(message: impl Into<String>) -> Self {
        Self::new(exit::INFRA, "INTERNAL_ERROR", message)
    }
    pub fn with_diags(mut self, d: Vec<contractlens_core::diag::Diagnostic>) -> Self {
        self.diagnostics = d;
        self
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

pub type Res<T> = Result<T, Failure>;
