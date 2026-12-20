//! RFC 9457 problem+json errors with stable codes (§17.1).
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;

/// Every stable error code (§17.1) of problems and of failed jobs. The OpenAPI document and
/// both SDKs list exactly these; clients match on them, so a code is never renamed.
pub const CODES: &[&str] = &[
    "APPROVAL_REQUIRED",
    "CONFLICT",
    "INCONCLUSIVE",
    "INTERNAL_ERROR",
    "INVALID_INPUT",
    "NOT_FOUND",
    "POLICY_DENIED",
    "RESOURCE_LIMIT",
    "UNAUTHENTICATED",
    "UNSUPPORTED",
];

#[derive(Debug, Clone)]
pub struct Problem {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    pub fields: Vec<serde_json::Value>,
    /// Seconds for a `Retry-After` header.
    pub retry_after: Option<u64>,
}

impl Problem {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Problem {
            status,
            code,
            message: message.into(),
            fields: vec![],
            retry_after: None,
        }
    }
    pub fn invalid(m: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "INVALID_INPUT", m)
    }
    /// Unknown *or* unauthorized objects are indistinguishable (404 as policy).
    pub fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "NOT_FOUND", "object not found")
    }
    pub fn denied(m: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "POLICY_DENIED", m)
    }
    pub fn unauthenticated() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "UNAUTHENTICATED",
            "a valid bearer token is required",
        )
    }
    pub fn conflict(m: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "CONFLICT", m)
    }
    pub fn approval(m: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "APPROVAL_REQUIRED", m)
    }
    pub fn limit(m: impl Into<String>) -> Self {
        Self::new(StatusCode::TOO_MANY_REQUESTS, "RESOURCE_LIMIT", m)
    }
    pub fn internal(m: impl std::fmt::Display) -> Self {
        // Internal details are logged server-side, not echoed.
        tracing::error!(error = %crate::telemetry::redact(&m.to_string()), "internal error");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "internal error",
        )
    }
    pub fn with_fields(mut self, f: Vec<serde_json::Value>) -> Self {
        self.fields = f;
        self
    }
    pub fn with_retry_after(mut self, secs: u64) -> Self {
        self.retry_after = Some(secs);
        self
    }
}

impl From<contractlens_engine::Failure> for Problem {
    fn from(f: contractlens_engine::Failure) -> Self {
        let code: &'static str = match f.code.as_str() {
            "APPROVAL_REQUIRED" => "APPROVAL_REQUIRED",
            "POLICY_DENIED" => "POLICY_DENIED",
            "RESOURCE_LIMIT" => "RESOURCE_LIMIT",
            "CONFLICT" => "CONFLICT",
            "INTERNAL_ERROR" => "INTERNAL_ERROR",
            "UNSUPPORTED" => "UNSUPPORTED",
            "INCONCLUSIVE" => "INCONCLUSIVE",
            _ => "INVALID_INPUT",
        };
        let status = match code {
            "INTERNAL_ERROR" => StatusCode::INTERNAL_SERVER_ERROR,
            "APPROVAL_REQUIRED" | "CONFLICT" | "INCONCLUSIVE" => StatusCode::CONFLICT,
            "POLICY_DENIED" => StatusCode::FORBIDDEN,
            "RESOURCE_LIMIT" => StatusCode::TOO_MANY_REQUESTS,
            _ => StatusCode::UNPROCESSABLE_ENTITY,
        };
        let fields = f
            .diagnostics
            .iter()
            .map(|d| serde_json::to_value(d).expect("diag"))
            .collect();
        Problem {
            status,
            code,
            message: f.message,
            fields,
            retry_after: None,
        }
    }
}

tokio::task_local! {
    pub static REQUEST_ID: String;
}

pub fn request_id() -> String {
    REQUEST_ID.try_with(|r| r.clone()).unwrap_or_default()
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let body = json!({
            "type": format!("https://contractlens.dev/problems/{}", self.code.to_lowercase()),
            "title": self.code,
            "status": self.status.as_u16(),
            "code": self.code,
            "detail": self.message,
            "requestId": request_id(),
            "errors": self.fields,
        });
        let mut r = (self.status, axum::Json(body)).into_response();
        r.headers_mut().insert(
            "content-type",
            HeaderValue::from_static("application/problem+json"),
        );
        if let Some(s) = self.retry_after {
            r.headers_mut().insert("retry-after", HeaderValue::from(s));
        }
        r
    }
}

pub type ApiResult<T> = Result<T, Problem>;
