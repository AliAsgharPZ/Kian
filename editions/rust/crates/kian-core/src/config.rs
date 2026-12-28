use crate::error::{ErrorCode, KianError, Result};
use crate::log::LogLevel;

/// Slice 6: config profiles. Explicit values always win over profile
/// defaults; environment overrides win over explicit values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Development,
    Test,
    Production,
}

impl Profile {
    pub fn as_str(&self) -> &'static str {
        match self {
            Profile::Development => "development",
            Profile::Test => "test",
            Profile::Production => "production",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "development" => Ok(Profile::Development),
            "test" => Ok(Profile::Test),
            "production" => Ok(Profile::Production),
            _ => Err(invalid("profile", "one of development|test|production")),
        }
    }

    pub fn is_production(&self) -> bool {
        matches!(self, Profile::Production)
    }

    fn defaults(&self) -> (LogLevel, u64) {
        match self {
            Profile::Development => (LogLevel::Info, 5000),
            Profile::Test => (LogLevel::Warn, 1000),
            Profile::Production => (LogLevel::Info, 10000),
        }
    }
}

pub const MAX_SHUTDOWN_TIMEOUT_MS: u64 = 2_147_483_647;

/// Typed app config with documented defaults, validated at boot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub name: String,
    pub profile: Profile,
    pub log_level: LogLevel,
    pub shutdown_timeout_ms: u64,
    log_level_explicit: bool,
    shutdown_timeout_explicit: bool,
}

impl AppConfig {
    pub fn new(name: impl Into<String>) -> Self {
        let (log_level, shutdown_timeout_ms) = Profile::Development.defaults();
        Self {
            name: name.into(),
            profile: Profile::Development,
            log_level,
            shutdown_timeout_ms,
            log_level_explicit: false,
            shutdown_timeout_explicit: false,
        }
    }

    /// Switch profile; fields set explicitly keep their values, the rest
    /// take the new profile's defaults.
    pub fn with_profile(mut self, profile: Profile) -> Self {
        self.profile = profile;
        let (log_level, shutdown_timeout_ms) = profile.defaults();
        if !self.log_level_explicit {
            self.log_level = log_level;
        }
        if !self.shutdown_timeout_explicit {
            self.shutdown_timeout_ms = shutdown_timeout_ms;
        }
        self
    }

    pub fn with_log_level(mut self, level: LogLevel) -> Self {
        self.log_level = level;
        self.log_level_explicit = true;
        self
    }

    pub fn with_shutdown_timeout_ms(mut self, ms: u64) -> Self {
        self.shutdown_timeout_ms = ms;
        self.shutdown_timeout_explicit = true;
        self
    }

    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(invalid("name", "a non-empty string"));
        }
        if self.shutdown_timeout_ms == 0 || self.shutdown_timeout_ms > MAX_SHUTDOWN_TIMEOUT_MS {
            return Err(invalid("shutdownTimeoutMs", "a positive integer"));
        }
        Ok(())
    }

    /// Slice 6: environment overrides (pure; pairs passed in, duplicate
    /// keys last-wins). Unknown `KIAN_*` keys fail fast; other keys are
    /// ignored. Validation order: unknown keys (alphabetical), profile,
    /// name, logLevel, shutdownTimeoutMs — identical to the TS edition.
    pub fn apply_env(mut self, pairs: &[(String, String)]) -> Result<Self> {
        const KNOWN: [&str; 4] = [
            "KIAN_NAME",
            "KIAN_PROFILE",
            "KIAN_LOG_LEVEL",
            "KIAN_SHUTDOWN_TIMEOUT_MS",
        ];
        let get = |key: &str| {
            pairs
                .iter()
                .rev()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
        };
        let mut unknown: Vec<&str> = pairs
            .iter()
            .map(|(k, _)| k.as_str())
            .filter(|k| k.starts_with("KIAN_") && !KNOWN.contains(k))
            .collect();
        unknown.sort_unstable();
        unknown.dedup();
        if let Some(key) = unknown.first() {
            return Err(invalid(key, "a known KIAN_* environment variable"));
        }
        if let Some(value) = get("KIAN_PROFILE") {
            self = self.with_profile(Profile::parse(value)?);
        }
        // Validate the effective name (env if present, else the base
        // value) before parsing logLevel/timeout, so the error order
        // profile -> name -> logLevel -> timeout holds regardless of
        // which source supplied the invalid value.
        if let Some(value) = get("KIAN_NAME") {
            self.name = value.to_string();
        }
        if self.name.trim().is_empty() {
            return Err(invalid("name", "a non-empty string"));
        }
        if let Some(value) = get("KIAN_LOG_LEVEL") {
            self = self.with_log_level(parse_log_level(value)?);
        }
        if let Some(value) = get("KIAN_SHUTDOWN_TIMEOUT_MS") {
            self = self.with_shutdown_timeout_ms(parse_env_timeout(value)?);
        }
        self.validate()?;
        Ok(self)
    }

    /// Thin wrapper over `apply_env` reading the real process environment.
    ///
    /// Non-UTF8 contract: `vars_os`, never `vars()`, so no environment
    /// pair can panic config loading (Kiwi review). A pair whose key is
    /// not valid UTF-8, or whose key does not start with `KIAN_`, is
    /// skipped. But a valid-UTF8 `KIAN_*` key with a non-UTF8 value is
    /// a config error (`config.invalid`, fail-fast, alphabetically
    /// first such key) — silently dropping a Kian setting would boot
    /// with the wrong config. The TS edition reads `process.env`,
    /// whose values are always strings, so this case cannot arise
    /// there; the observable contract is the same.
    pub fn from_env(name: impl Into<String>) -> Result<Self> {
        let mut pairs: Vec<(String, String)> = Vec::new();
        let mut non_utf8_kian: Vec<String> = Vec::new();
        for (key, value) in std::env::vars_os() {
            let Ok(key) = key.into_string() else {
                continue;
            };
            match value.into_string() {
                Ok(value) => pairs.push((key, value)),
                Err(_) if key.starts_with("KIAN_") => non_utf8_kian.push(key),
                Err(_) => {}
            }
        }
        non_utf8_kian.sort_unstable();
        if let Some(key) = non_utf8_kian.first() {
            return Err(invalid(key, "a UTF-8 value"));
        }
        Self::new(name).apply_env(&pairs)
    }
}

fn parse_log_level(value: &str) -> Result<LogLevel> {
    match value {
        "debug" => Ok(LogLevel::Debug),
        "info" => Ok(LogLevel::Info),
        "warn" => Ok(LogLevel::Warn),
        "error" => Ok(LogLevel::Error),
        _ => Err(invalid("logLevel", "one of debug|info|warn|error")),
    }
}

fn parse_env_timeout(value: &str) -> Result<u64> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid("shutdownTimeoutMs", "a positive integer"));
    }
    // Digits only; a value too large for u64 is out of range, not a panic.
    let parsed: u64 = value
        .parse()
        .map_err(|_| invalid("shutdownTimeoutMs", "a positive integer"))?;
    if parsed == 0 || parsed > MAX_SHUTDOWN_TIMEOUT_MS {
        return Err(invalid("shutdownTimeoutMs", "a positive integer"));
    }
    Ok(parsed)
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
