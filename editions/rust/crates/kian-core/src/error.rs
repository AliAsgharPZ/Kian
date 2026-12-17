use std::fmt;

/// Stable, language-neutral error codes (same strings as the TypeScript edition).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    ConfigInvalid,
    RouteNotFound,
    RouteMethodNotAllowed,
    RouteDuplicate,
    AppInvalidState,
    HandlerError,
    ValidationFailed,
    SchemaInvalid,
}

impl ErrorCode {
    pub fn as_str(&self) -> &'static str {
        match self {
            ErrorCode::ConfigInvalid => "config.invalid",
            ErrorCode::RouteNotFound => "route.not_found",
            ErrorCode::RouteMethodNotAllowed => "route.method_not_allowed",
            ErrorCode::RouteDuplicate => "route.duplicate",
            ErrorCode::AppInvalidState => "app.invalid_state",
            ErrorCode::HandlerError => "handler.error",
            ErrorCode::ValidationFailed => "validation.failed",
            ErrorCode::SchemaInvalid => "schema.invalid",
        }
    }
}

/// Structured error: stable code, message, optional cause/remediation/details.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KianError {
    pub code: ErrorCode,
    pub message: String,
    pub cause: Option<String>,
    pub remediation: Option<String>,
    pub details: Vec<(String, String)>,
}

impl KianError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            cause: None,
            remediation: None,
            details: Vec::new(),
        }
    }

    pub fn with_remediation(mut self, remediation: impl Into<String>) -> Self {
        self.remediation = Some(remediation.into());
        self
    }

    pub fn with_detail(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.details.push((key.into(), value.into()));
        self
    }

    pub fn detail(&self, key: &str) -> Option<&str> {
        self.details
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

impl fmt::Display for KianError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for KianError {}

pub type Result<T> = std::result::Result<T, KianError>;
