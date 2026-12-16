use crate::error::{ErrorCode, KianError, Result};
use crate::log::LogLevel;

/// Typed app config with documented defaults, validated at boot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub name: String,
    pub log_level: LogLevel,
    pub shutdown_timeout_ms: u64,
}

impl AppConfig {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            log_level: LogLevel::Info,
            shutdown_timeout_ms: 5000,
        }
    }

    pub fn with_log_level(mut self, level: LogLevel) -> Self {
        self.log_level = level;
        self
    }

    pub fn with_shutdown_timeout_ms(mut self, ms: u64) -> Self {
        self.shutdown_timeout_ms = ms;
        self
    }

    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(invalid("name", "a non-empty string"));
        }
        if self.shutdown_timeout_ms == 0 {
            return Err(invalid("shutdownTimeoutMs", "a positive integer"));
        }
        Ok(())
    }
}

fn invalid(key: &str, expected: &str) -> KianError {
    KianError::new(
        ErrorCode::ConfigInvalid,
        format!("Invalid config: \"{key}\" must be {expected}."),
    )
    .with_remediation(format!("Set \"{key}\" to {expected}."))
    .with_detail("key", key)
    .with_detail("expected", expected)
}
