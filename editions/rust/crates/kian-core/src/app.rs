use crate::capability::{builtin_registry, CapabilityRegistry};
use crate::config::AppConfig;
use crate::error::{ErrorCode, KianError, Result};
use crate::log::Logger;
use crate::router::{Request, Response, Router};
use std::sync::{Mutex, MutexGuard};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppState {
    Created,
    Configured,
    Running,
    Stopping,
    Stopped,
}

impl AppState {
    pub fn as_str(&self) -> &'static str {
        match self {
            AppState::Created => "created",
            AppState::Configured => "configured",
            AppState::Running => "running",
            AppState::Stopping => "stopping",
            AppState::Stopped => "stopped",
        }
    }
}

/// App lifecycle: created -> configured -> running -> stopping -> stopped.
/// Illegal transitions return `app.invalid_state`; stop() is idempotent
/// from `stopping` and `stopped` (concurrent stop calls all succeed,
/// exactly one stopping->stopped transition; Amendment 3).
///
/// Lifecycle state has interior mutability: an `Arc<App>` shared with the
/// HTTP adapter can be started/stopped and observed from another thread,
/// and a stop after bind is seen by the next dispatched request.
pub struct App {
    config: AppConfig,
    logger: Logger,
    router: Router,
    capabilities: CapabilityRegistry,
    state: Mutex<AppState>,
    history: Mutex<Vec<AppState>>,
}

/// Lock without panicking on a poisoned mutex.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl App {
    pub fn new(config: AppConfig) -> Result<Self> {
        config.validate()?;
        let logger = Logger::new(config.log_level);
        Ok(Self::build(config, logger))
    }

    pub fn with_logger(config: AppConfig, logger: Logger) -> Result<Self> {
        config.validate()?;
        Ok(Self::build(config, logger))
    }

    fn build(config: AppConfig, logger: Logger) -> Self {
        Self {
            config,
            logger,
            router: Router::new(),
            capabilities: builtin_registry(),
            state: Mutex::new(AppState::Configured),
            history: Mutex::new(vec![AppState::Created, AppState::Configured]),
        }
    }

    pub fn config(&self) -> &AppConfig {
        &self.config
    }

    pub fn logger(&self) -> &Logger {
        &self.logger
    }

    pub fn capabilities(&self) -> &CapabilityRegistry {
        &self.capabilities
    }

    pub fn require_capability(&self, name: &str) -> Result<()> {
        self.capabilities.require(name)
    }

    pub fn router_mut(&mut self) -> &mut Router {
        &mut self.router
    }

    pub fn state(&self) -> AppState {
        *lock(&self.state)
    }

    pub fn state_history(&self) -> Vec<AppState> {
        lock(&self.history).clone()
    }

    /// Atomically move from `from` to `next` (check and transition under
    /// one lock, so concurrent start/stop cannot both win).
    fn transition_from(&self, from: AppState, next: AppState) -> bool {
        let mut state = lock(&self.state);
        if *state != from {
            return false;
        }
        *state = next;
        lock(&self.history).push(next);
        true
    }

    fn transition(&self, next: AppState) {
        *lock(&self.state) = next;
        lock(&self.history).push(next);
    }

    fn invalid_state(&self, action: &str) -> KianError {
        let state = self.state();
        KianError::new(
            ErrorCode::AppInvalidState,
            format!("Cannot {action} while app is \"{}\".", state.as_str()),
        )
        .with_detail("action", action)
        .with_detail("state", state.as_str())
    }

    pub fn start(&self) -> Result<()> {
        if !self.transition_from(AppState::Configured, AppState::Running) {
            return Err(self.invalid_state("start"));
        }
        self.logger
            .info("app started", &[("name", &self.config.name)]);
        Ok(())
    }

    pub fn stop(&self) -> Result<()> {
        if matches!(self.state(), AppState::Stopping | AppState::Stopped) {
            return Ok(());
        }
        if !self.transition_from(AppState::Running, AppState::Stopping) {
            // Lost the race to a concurrent stop: that is success, not
            // an invalid state (the TS edition's synchronous stop is
            // idempotent the same way).
            if matches!(self.state(), AppState::Stopping | AppState::Stopped) {
                return Ok(());
            }
            return Err(self.invalid_state("stop"));
        }
        self.transition(AppState::Stopped);
        self.logger
            .info("app stopped", &[("name", &self.config.name)]);
        Ok(())
    }

    pub fn dispatch(&self, request: Request) -> Result<Response> {
        if self.state() != AppState::Running {
            return Err(self.invalid_state("dispatch"));
        }
        self.router.dispatch(request)
    }
}
