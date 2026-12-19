//! Kian kernel (Rust edition), slices 1-4: structured errors, config, logger,
//! app lifecycle, in-memory router, schema & validation, HTTP server adapter
//! on `std::net`. Zero external dependencies.

#![forbid(unsafe_code)]

pub mod app;
pub mod config;
pub mod error;
pub mod extract;
pub mod http;
pub mod log;
pub mod router;
pub mod schema;

pub use app::{App, AppState};
pub use config::AppConfig;
pub use error::{ErrorCode, KianError, Result};
pub use extract::{
    extract_headers, extract_json_body, extract_json_body_with, extract_params, extract_query,
    header, query,
};
pub use http::{HttpServer, ServerConfig, ServerState};
pub use log::{LogLevel, LogRecord, Logger, MemorySink, Sink, StderrSink};
pub use router::{Handler, Method, Middleware, Next, Request, Response, Router};
pub use schema::{parse, validate, FieldError, FieldErrorCode, Schema, Value};
