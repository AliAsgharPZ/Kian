//! Kian kernel (Rust edition): structured errors, config profiles
//! and capabilities, logger, app lifecycle, in-memory router, schema
//! & validation, HTTP server adapter on `std::net`, background jobs,
//! SSE, an HTTP client with retry, static file serving, i18n,
//! config files, and a CLI parser.
//! Zero external dependencies.

#![forbid(unsafe_code)]

pub mod app;
pub mod auth;
pub mod cache;
pub mod capability;
pub mod cli;
pub mod client;
pub mod config;
pub mod config_file;
pub mod cors;
pub mod error;
pub mod events;
pub mod extract;
pub mod http;
pub mod i18n;
pub mod jobs;
pub mod log;
pub mod metrics;
pub mod multipart;
pub mod openapi;
pub mod problem;
pub mod rate;
pub mod router;
pub mod schema;
pub mod sse;
pub mod static_files;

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
pub use cli::{
    format_cli_help, parse_cli, CliOption, CliOptionKind, CliPositional, CliResult, CliSpec,
    CliValue,
};
pub use client::{
    parse_retry_after, retry_delay_ms, should_retry_status, ClientRequest, ClientResponse,
    ClientTransport, HttpClient, HttpClientOptions,
};
pub use config::{AppConfig, Profile, MAX_SHUTDOWN_TIMEOUT_MS};
pub use config_file::{config_get, flatten_config, merge_config, parse_dotenv, parse_json_config};
pub use cors::{
    cors_middleware, security_headers_middleware, CorsOptions, HstsOptions, SecurityHeadersOptions,
};
pub use error::{ErrorCode, KianError, Result};
pub use events::{EmitResult, EventBus, EventFailure};
pub use extract::{
    extract_headers, extract_json_body, extract_json_body_with, extract_params, extract_query,
    header, query,
};
pub use http::{HttpServer, ServerConfig, ServerState};
pub use i18n::{
    locale_fallback_chain, negotiate_locale, normalize_locale, MissingPolicy, Translator,
};
pub use jobs::{JobContext, JobHandler, JobOptions, JobQueue, JobState, JobStatus};
pub use log::{LogLevel, LogRecord, Logger, MemorySink, Sink, StderrSink};
pub use metrics::{
    metrics_middleware, BucketBound, BucketSnapshot, MetricSnapshot, MetricType, MetricsRegistry,
    SeriesSnapshot, DEFAULT_HISTOGRAM_BUCKETS,
};
pub use multipart::{parse_multipart, safe_filename, Multipart, MultipartOptions, UploadedFile};
pub use openapi::{schema_to_json_schema, OpenApiBuilder, OpenApiResponse, OpenApiRoute};
pub use problem::{
    error_status, generate_request_id, is_valid_request_id, problem_response, resolve_request_id,
};
pub use rate::{rate_limit_middleware, RateLimitDecision, RateLimitOptions, RateLimiter};
pub use router::{Handler, Method, Middleware, Next, Request, Response, Router};
pub use schema::{parse, validate, FieldError, FieldErrorCode, Schema, Value};
pub use sse::{
    encode_sse_comment, encode_sse_event, parse_sse, SseEvent, SseEventInput, SseHub, SseHubOptions,
};
pub use static_files::{content_type_for, serve_static, StaticOptions, StaticResponse};
