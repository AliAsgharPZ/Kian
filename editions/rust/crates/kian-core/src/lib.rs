//! Kian kernel (Rust edition): structured errors, config profiles
//! and capabilities, logger, app lifecycle, in-memory router, schema
//! & validation, HTTP server adapter on `std::net`, background jobs.
//! Zero external dependencies.

#![forbid(unsafe_code)]

pub mod app;
pub mod auth;
pub mod cache;
pub mod capability;
pub mod config;
pub mod cors;
pub mod error;
pub mod etag;
pub mod events;
pub mod extract;
pub mod http;
pub mod jobs;
pub mod log;
pub mod metrics;
pub mod openapi;
pub mod problem;
pub mod rate;
pub mod router;
pub mod schema;
pub mod security_headers;

pub use app::{App, AppState};
pub use auth::{
    auth_middleware, current_roles, current_subject, hash_password, password_needs_rehash,
    require_roles, sign_token, verify_password, verify_token, AuthMiddlewareOptions, Session,
    SessionStore, SessionStoreOptions, SignTokenOptions, TokenClaims, VerifyTokenOptions,
    DEFAULT_PASSWORD_ITERATIONS, DEFAULT_SESSION_ABSOLUTE_TTL_SEC, DEFAULT_SESSION_TTL_SEC,
    DEFAULT_TOKEN_EXPIRES_IN_SEC,
};
pub use cache::{CacheStats, MemoryCache, MemoryCacheOptions};
pub use capability::{
    builtin_registry, is_valid_capability_name, Capability, CapabilityRegistry,
    BUILTIN_CAPABILITIES,
};
pub use config::{AppConfig, Profile, MAX_SHUTDOWN_TIMEOUT_MS};
pub use error::{ErrorCode, KianError, Result};
pub use events::{EmitResult, EventBus, EventFailure};
pub use extract::{
    extract_headers, extract_json_body, extract_json_body_with, extract_params, extract_query,
    header, query,
};
pub use http::{HttpServer, ServerConfig, ServerState};
pub use jobs::{JobContext, JobHandler, JobOptions, JobQueue, JobState, JobStatus};
pub use log::{LogLevel, LogRecord, Logger, MemorySink, Sink, StderrSink};
pub use metrics::{
    metrics_middleware, BucketBound, BucketSnapshot, MetricSnapshot, MetricType, MetricsRegistry,
    SeriesSnapshot, DEFAULT_HISTOGRAM_BUCKETS,
};
pub use problem::{
    error_status, generate_request_id, is_valid_request_id, problem_response, resolve_request_id,
};
pub use rate::{rate_limit_middleware, RateLimitDecision, RateLimitOptions, RateLimiter};
pub use router::{Handler, Method, Middleware, Next, Request, Response, Router};
pub use schema::{parse, validate, FieldError, FieldErrorCode, Schema, Value};
pub use openapi::{
    generate_openapi, openapi_json, schema_to_json_schema, OpenApiInfo, OpenApiOperation,
    OpenApiParameter, OpenApiRequestBody, OpenApiResponse, ParameterLocation,
};
pub use cors::{cors_middleware, CorsOptions, CorsPolicy};
pub use etag::{etag_for, etag_matches, etag_middleware, EtagOptions};
pub use security_headers::{
    security_headers, security_headers_middleware, HeaderOption, SecurityHeadersOptions,
};
