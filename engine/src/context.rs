//! Minimal `HostRpcContext` for the headless engine host.

use std::future::Future;
use std::sync::Arc;

use mailx_core::{AiService, AppError, Assistant, ErrorCode, MailxCore, SettingsStore};
use mailx_host_rpc::HostRpcContext;

pub struct EngineContext {
    core: MailxCore,
    settings: Arc<SettingsStore>,
    ai: Arc<AiService>,
}

impl EngineContext {
    pub fn new(core: MailxCore, settings: Arc<SettingsStore>, ai: Arc<AiService>) -> Self {
        Self { core, settings, ai }
    }
}

impl HostRpcContext for EngineContext {
    fn core(&self) -> Result<MailxCore, AppError> {
        Ok(self.core.clone())
    }

    fn run_core<T, F>(&self, op: F) -> impl Future<Output = Result<T, AppError>> + Send
    where
        T: Send + 'static,
        F: FnOnce(&MailxCore) -> Result<T, AppError> + Send + 'static,
    {
        let core = self.core.clone();
        async move {
            tokio::task::spawn_blocking(move || op(&core))
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))?
        }
    }

    fn run_settings<T, F>(&self, op: F) -> impl Future<Output = Result<T, AppError>> + Send
    where
        T: Send + 'static,
        F: FnOnce(&SettingsStore) -> Result<T, AppError> + Send + 'static,
    {
        let settings = Arc::clone(&self.settings);
        async move {
            tokio::task::spawn_blocking(move || op(&settings))
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))?
        }
    }

    fn ai(&self) -> Result<Arc<AiService>, AppError> {
        Ok(Arc::clone(&self.ai))
    }

    fn assistant(&self) -> Result<Assistant, AppError> {
        Err(AppError {
            code: ErrorCode::Unsupported,
            message: "mailx-engine 不提供内置助手能力。".into(),
            field: None,
            affected_count: None,
        })
    }
}
