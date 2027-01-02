//! Slice 6: capability registry. What the host/runtime supports is
//! queryable; an unsupported capability is a clear structured error,
//! never a silent fallback. Observable behavior matches the TS edition.

use crate::error::{ErrorCode, KianError, Result};
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capability {
    pub name: String,
    pub supported: bool,
}

/// Capabilities every App reports as supported from birth.
pub const BUILTIN_CAPABILITIES: [&str; 20] = [
    "config.profiles",
    "error.problem",
    "http.server",
    "schema.validation",
    "jobs.queue",
    "auth.core",
    "cache.memory",
    "rate.limit",
    "events.bus",
    "metrics.registry",
    "http.cors",
    "http.security_headers",
    "docs.openapi",
    "upload.multipart",
    "realtime.sse",
    "http.client",
    "http.static",
    "i18n.translator",
    "config.file",
    "cli.parser",
];

pub fn is_valid_capability_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 128 {
        return false;
    }
    name.split('.').all(|segment| {
        let mut chars = segment.chars();
        matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    })
}

/// Interior mutability: an `Arc<App>` can register/query capabilities
/// from any thread, like the lifecycle state.
#[derive(Debug, Default)]
pub struct CapabilityRegistry {
    capabilities: Mutex<BTreeMap<String, bool>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl CapabilityRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, name: &str, supported: bool) -> Result<()> {
        if !is_valid_capability_name(name) {
            return Err(KianError::new(
                ErrorCode::CapabilityInvalid,
                format!("Invalid capability name: \"{name}\"."),
            )
            .with_remediation(
                "Use a lowercase dotted name like \"http.server\" (segments of [a-z0-9_-] starting with a letter, max 128 chars).",
            )
            .with_detail("capability", name));
        }
        let mut capabilities = lock(&self.capabilities);
        if capabilities.contains_key(name) {
            return Err(KianError::new(
                ErrorCode::CapabilityDuplicate,
                format!("Capability \"{name}\" is already registered."),
            )
            .with_remediation(format!(
                "Register \"{name}\" only once; check has(\"{name}\") first."
            ))
            .with_detail("capability", name));
        }
        capabilities.insert(name.to_string(), supported);
        Ok(())
    }

    /// Unknown or invalid names read as unsupported; never errors.
    pub fn has(&self, name: &str) -> bool {
        lock(&self.capabilities).get(name) == Some(&true)
    }

    /// Unknown and registered-unsupported fail identically: no silent fallback.
    pub fn require(&self, name: &str) -> Result<()> {
        if self.has(name) {
            return Ok(());
        }
        Err(KianError::new(
            ErrorCode::CapabilityUnsupported,
            format!("Capability \"{name}\" is not supported."),
        )
        .with_remediation(format!(
            "Enable or install \"{name}\", or check has(\"{name}\") before using it."
        ))
        .with_detail("capability", name))
    }

    /// Sorted by name (BTreeMap order).
    pub fn list(&self) -> Vec<Capability> {
        lock(&self.capabilities)
            .iter()
            .map(|(name, supported)| Capability {
                name: name.clone(),
                supported: *supported,
            })
            .collect()
    }
}

pub fn builtin_registry() -> CapabilityRegistry {
    let registry = CapabilityRegistry::new();
    for name in BUILTIN_CAPABILITIES {
        // Built-in names are valid and unique by construction.
        let _ = registry.register(name, true);
    }
    registry
}
