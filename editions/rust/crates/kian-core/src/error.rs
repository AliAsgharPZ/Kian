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
    HttpBadRequest,
    HttpMethodNotSupported,
    HttpPayloadTooLarge,
    HttpHeadersTooLarge,
    HttpRequestTimeout,
    HttpBindFailed,
    CapabilityUnsupported,
    CapabilityDuplicate,
    CapabilityInvalid,
    DataInvalid,
    DataOpenFailed,
    DataQueryFailed,
    DataConstraint,
    DataClosed,
    DataPoolExhausted,
    JobInvalid,
    JobNotFound,
    JobDuplicate,
    JobCancelled,
    JobFailed,
    JobClosed,
    AuthInvalid,
    AuthUnauthenticated,
    AuthForbidden,
    AuthExpired,
    CacheInvalid,
    RateInvalid,
    RateLimited,
    EventInvalid,
    MetricInvalid,
    CorsInvalid,
    SecurityInvalid,
    OpenApiInvalid,
    UploadInvalid,
    UploadTooLarge,
    SseInvalid,
    ClientInvalid,
    ClientFailed,
    ClientTimeout,
    StaticInvalid,
    StaticNotFound,
    StaticForbidden,
    I18nInvalid,
    I18nMissing,
    ConfigFileInvalid,
    CliInvalid,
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
            ErrorCode::HttpBadRequest => "http.bad_request",
            ErrorCode::HttpMethodNotSupported => "http.method_not_supported",
            ErrorCode::HttpPayloadTooLarge => "http.payload_too_large",
            ErrorCode::HttpHeadersTooLarge => "http.headers_too_large",
            ErrorCode::HttpRequestTimeout => "http.request_timeout",
            ErrorCode::HttpBindFailed => "http.bind_failed",
            ErrorCode::CapabilityUnsupported => "capability.unsupported",
            ErrorCode::CapabilityDuplicate => "capability.duplicate",
            ErrorCode::CapabilityInvalid => "capability.invalid",
            ErrorCode::DataInvalid => "data.invalid",
            ErrorCode::DataOpenFailed => "data.open_failed",
            ErrorCode::DataQueryFailed => "data.query_failed",
            ErrorCode::DataConstraint => "data.constraint",
            ErrorCode::DataClosed => "data.closed",
            ErrorCode::DataPoolExhausted => "data.pool_exhausted",
            ErrorCode::JobInvalid => "job.invalid",
            ErrorCode::JobNotFound => "job.not_found",
            ErrorCode::JobDuplicate => "job.duplicate",
            ErrorCode::JobCancelled => "job.cancelled",
            ErrorCode::JobFailed => "job.failed",
            ErrorCode::JobClosed => "job.closed",
            ErrorCode::AuthInvalid => "auth.invalid",
            ErrorCode::AuthUnauthenticated => "auth.unauthenticated",
            ErrorCode::AuthForbidden => "auth.forbidden",
            ErrorCode::AuthExpired => "auth.expired",
            ErrorCode::CacheInvalid => "cache.invalid",
            ErrorCode::RateInvalid => "rate.invalid",
            ErrorCode::RateLimited => "rate.limited",
            ErrorCode::EventInvalid => "event.invalid",
            ErrorCode::MetricInvalid => "metric.invalid",
            ErrorCode::CorsInvalid => "cors.invalid",
            ErrorCode::SecurityInvalid => "security.invalid",
            ErrorCode::OpenApiInvalid => "openapi.invalid",
            ErrorCode::UploadInvalid => "upload.invalid",
            ErrorCode::UploadTooLarge => "upload.too_large",
            ErrorCode::SseInvalid => "sse.invalid",
            ErrorCode::ClientInvalid => "client.invalid",
            ErrorCode::ClientFailed => "client.failed",
            ErrorCode::ClientTimeout => "client.timeout",
            ErrorCode::StaticInvalid => "static.invalid",
            ErrorCode::StaticNotFound => "static.not_found",
            ErrorCode::StaticForbidden => "static.forbidden",
            ErrorCode::I18nInvalid => "i18n.invalid",
            ErrorCode::I18nMissing => "i18n.missing",
            ErrorCode::ConfigFileInvalid => "config.file_invalid",
            ErrorCode::CliInvalid => "cli.invalid",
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
