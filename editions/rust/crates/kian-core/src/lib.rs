//! Kian kernel (Rust edition): structured errors, config profiles
//! and capabilities, logger, app lifecycle, in-memory router, schema
//! & validation, HTTP server adapter on `std::net`, background jobs.
//! Zero external dependencies.

#![forbid(unsafe_code)]

pub mod app;
pub mod capability;
pub mod config;
pub mod error;
pub mod extract;
pub mod http;
pub mod jobs;
pub mod log;
pub mod problem;
pub mod router;
pub mod schema;

pub use app::{App, AppState};
pub use capability::{
    builtin_registry, is_valid_capability_name, Capability, CapabilityRegistry,
    BUILTIN_CAPABILITIES,
};
pub use config::{AppConfig, Profile, MAX_SHUTDOWN_TIMEOUT_MS};
pub use error::{ErrorCode, KianError, Result};
pub use extract::{
    extract_headers, extract_json_body, extract_json_body_with, extract_params, extract_query,
    header, query,
};
pub use http::{HttpServer, ServerConfig, ServerState};
pub use jobs::{JobContext, JobHandler, JobOptions, JobQueue, JobState, JobStatus, WeakJobQueue};
pub use log::{LogLevel, LogRecord, Logger, MemorySink, Sink, StderrSink};
pub use problem::{
    error_status, generate_request_id, is_valid_request_id, problem_response, resolve_request_id,
};
pub use router::{Handler, Method, Middleware, Next, Request, Response, Router};
pub use schema::{parse, validate, FieldError, FieldErrorCode, Schema, Value};
