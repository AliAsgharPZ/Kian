use crate::config::AppConfig;
use crate::error::{ErrorCode, KianError, Result};
use crate::log::Logger;
use crate::router::{Request, Response, Router};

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
/// from `stopped`.
pub struct App {
    config: AppConfig,
    logger: Logger,
    router: Router,
    state: AppState,
    history: Vec<AppState>,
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
            state: AppState::Configured,
            history: vec![AppState::Created, AppState::Configured],
        }
    }

    pub fn config(&self) -> &AppConfig {
        &self.config
    }

    pub fn logger(&self) -> &Logger {
        &self.logger
    }

    pub fn router_mut(&mut self) -> &mut Router {
        &mut self.router
    }

    pub fn state(&self) -> AppState {
        self.state
    }

    pub fn state_history(&self) -> &[AppState] {
        &self.history
    }

    fn transition(&mut self, next: AppState) {
        self.state = next;
        self.history.push(next);
    }

    fn invalid_state(&self, action: &str) -> KianError {
        KianError::new(
            ErrorCode::AppInvalidState,
            format!("Cannot {action} while app is \"{}\".", self.state.as_str()),
        )
        .with_detail("action", action)
        .with_detail("state", self.state.as_str())
    }

    pub fn start(&mut self) -> Result<()> {
        if self.state != AppState::Configured {
            return Err(self.invalid_state("start"));
        }
        self.transition(AppState::Running);
        self.logger
            .info("app started", &[("name", &self.config.name)]);
        Ok(())
    }

    pub fn stop(&mut self) -> Result<()> {
        if self.state == AppState::Stopped {
            return Ok(());
        }
        if self.state != AppState::Running {
            return Err(self.invalid_state("stop"));
        }
        self.transition(AppState::Stopping);
        self.transition(AppState::Stopped);
        self.logger
            .info("app stopped", &[("name", &self.config.name)]);
        Ok(())
    }

    pub fn dispatch(&self, request: Request) -> Result<Response> {
        if self.state != AppState::Running {
            return Err(self.invalid_state("dispatch"));
        }
        self.router.dispatch(request)
    }
}
