//! `mailx-engine`: a headless MailX host for external agents (Zenbot).
//!
//! It owns one MailX data directory, exposes the shared `mailx-host-rpc`
//! domain commands over a local Unix domain socket guarded by a per-start
//! token, and pushes new-mail events (`mailx://new-mail`, `mailx://inbox-arrivals`)
//! to subscribed local clients. Discovery lives in `<data_dir>/engine-discovery.json`
//! (0600), mirroring the desktop MCP endpoint conventions.

pub mod context;
pub mod discovery;
pub mod events;
pub mod protocol;
pub mod secrets;

use std::fmt;
use std::path::PathBuf;

use mailx_core::AppError;
use mailx_core::secrets::SecretStoreError;

/// Startup configuration for one engine process.
#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub data_dir: PathBuf,
    /// Overrides the default `<data_dir>/engine.sock` (used by tests).
    pub socket: Option<PathBuf>,
}

#[derive(Debug)]
pub enum EngineError {
    DataDirBusy(PathBuf),
    AlreadyRunning(PathBuf),
    Core(AppError),
    SecretStore(SecretStoreError),
    Io(std::io::Error),
    UnsupportedPlatform,
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DataDirBusy(dir) => write!(
                f,
                "data directory is already in use by another MailX process: {}",
                dir.display()
            ),
            Self::AlreadyRunning(socket) => write!(
                f,
                "another mailx-engine is already listening on {}",
                socket.display()
            ),
            Self::Core(error) => {
                write!(f, "mailx core error ({:?}): {}", error.code, error.message)
            }
            Self::SecretStore(error) => write!(f, "credential store error: {error:?}"),
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::UnsupportedPlatform => {
                write!(
                    f,
                    "mailx-engine only supports Unix domain socket hosts in this build"
                )
            }
        }
    }
}

impl EngineError {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::DataDirBusy(_) | Self::AlreadyRunning(_) => 3,
            _ => 1,
        }
    }
}

fn random_token() -> Result<String, EngineError> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| EngineError::Io(std::io::Error::other("getrandom")))?;
    Ok(hex::encode(bytes))
}

#[cfg(unix)]
pub async fn run(config: EngineConfig) -> Result<(), EngineError> {
    host::run(config).await
}

#[cfg(not(unix))]
pub async fn run(_config: EngineConfig) -> Result<(), EngineError> {
    Err(EngineError::UnsupportedPlatform)
}

#[cfg(unix)]
mod host {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use mailx_core::events::Events;
    use mailx_core::{
        AiService, CoreOpenOptions, ErrorCode, MailxCore, SettingsStore, SupportedLocale,
    };
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
    use tokio::net::{UnixListener, UnixStream};
    use tokio::sync::{Notify, broadcast, mpsc};

    use super::{EngineConfig, EngineError, random_token};
    use crate::context::EngineContext;
    use crate::discovery::{self, Discovery};
    use crate::events::EngineEventSink;
    use crate::protocol;
    use crate::secrets::FileSecretStore;

    pub async fn run(config: EngineConfig) -> Result<(), EngineError> {
        let data_dir = config.data_dir;
        fs::create_dir_all(&data_dir).map_err(EngineError::Io)?;
        let _ = fs::set_permissions(&data_dir, fs::Permissions::from_mode(0o700));

        let settings = Arc::new(
            SettingsStore::open_with_locale(&data_dir, SupportedLocale::En)
                .map_err(EngineError::Core)?,
        );
        let snapshot = settings.get().map_err(EngineError::Core)?;
        let secrets = Arc::new(FileSecretStore::open(&data_dir).map_err(EngineError::SecretStore)?);
        let (event_tx, _) = broadcast::channel::<String>(256);
        let events: Events = Arc::new(EngineEventSink::new(event_tx.clone()));
        let core = match MailxCore::open_with_options(
            &data_dir,
            secrets.clone(),
            tokio::runtime::Handle::current(),
            events,
            CoreOpenOptions::default(),
        ) {
            Ok(core) => core,
            Err(error) if error.code == ErrorCode::AlreadyOpen => {
                return Err(EngineError::DataDirBusy(data_dir));
            }
            Err(error) => return Err(EngineError::Core(error)),
        };
        core.attach_settings_store(settings.clone());
        let mail = &snapshot.settings.mail;
        core.set_mark_read_on_archive_or_delete(mail.mark_read_on_archive_or_delete);
        core.set_unread_counts_main_list_only(mail.unread_counts_main_list_only);
        let _ = core.set_sync_window(mail.sync_window);
        core.set_sync_interval(mail.sync_interval);
        let _ = core.set_offline_window(mail.offline_window, snapshot.revision);
        if !snapshot.stored {
            let _ = settings.update(snapshot.settings.clone());
        }
        let ai = Arc::new(AiService::new(settings.clone(), secrets.clone(), &data_dir));
        let ctx = Arc::new(EngineContext::new(core, settings, ai));

        let socket_path = config
            .socket
            .unwrap_or_else(|| discovery::socket_path(&data_dir));
        if let Some(parent) = socket_path.parent() {
            fs::create_dir_all(parent).map_err(EngineError::Io)?;
        }
        if tokio::fs::try_exists(&socket_path).await.unwrap_or(false) {
            match UnixStream::connect(&socket_path).await {
                Ok(_) => return Err(EngineError::AlreadyRunning(socket_path)),
                Err(_) => {
                    // Stale socket left by an unclean shutdown.
                    let _ = fs::remove_file(&socket_path);
                }
            }
        }
        let listener = UnixListener::bind(&socket_path).map_err(EngineError::Io)?;
        let _ = fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600));

        let token = Arc::new(random_token()?);
        let instance_id = uuid::Uuid::new_v4().to_string();
        let discovery_path = discovery::discovery_path(&data_dir);
        let record = Discovery {
            version: discovery::DISCOVERY_VERSION,
            endpoint: socket_path.to_string_lossy().into_owned(),
            token: (*token).clone(),
            pid: std::process::id(),
            instance_id: instance_id.clone(),
        };
        if let Err(error) = discovery::write_atomic(&discovery_path, &record) {
            let _ = fs::remove_file(&socket_path);
            return Err(EngineError::Io(error));
        }
        eprintln!(
            "mailx-engine: listening on {} (data dir {})",
            socket_path.display(),
            data_dir.display()
        );

        let mut interrupt =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
                .map_err(EngineError::Io)?;
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .map_err(EngineError::Io)?;
        let shutdown = Arc::new(Notify::new());
        let subscribers = Arc::new(AtomicUsize::new(0));
        loop {
            tokio::select! {
                _ = interrupt.recv() => { break; }
                _ = terminate.recv() => { break; }
                _ = shutdown.notified() => { break; }
                accepted = listener.accept() => match accepted {
                    Ok((stream, _)) => {
                        let ctx = Arc::clone(&ctx);
                        let token = Arc::clone(&token);
                        let events = event_tx.subscribe();
                        let shutdown = Arc::clone(&shutdown);
                        let subscribers = Arc::clone(&subscribers);
                        tokio::spawn(async move {
                            handle_connection(stream, ctx, token, events, shutdown, subscribers).await;
                        });
                    }
                    Err(error) => {
                        eprintln!("mailx-engine: accept failed: {error}");
                    }
                }
            }
        }

        drop(listener);
        let _ = fs::remove_file(&socket_path);
        discovery::remove_if_mine(&discovery_path, &instance_id);
        Ok(())
    }

    struct SubscriberGuard(Arc<AtomicUsize>);

    impl Drop for SubscriberGuard {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::Relaxed);
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn handle_connection(
        stream: UnixStream,
        ctx: Arc<EngineContext>,
        token: Arc<String>,
        mut events: broadcast::Receiver<String>,
        shutdown: Arc<Notify>,
        subscribers: Arc<AtomicUsize>,
    ) {
        let (read_half, mut write_half) = stream.into_split();
        let mut reader = BufReader::new(read_half);
        let mut first = String::new();
        let auth =
            tokio::time::timeout(Duration::from_secs(10), reader.read_line(&mut first)).await;
        let parsed: Option<protocol::AuthLine> = match auth {
            Ok(Ok(n)) if n > 0 => serde_json::from_str(first.trim()).ok(),
            _ => None,
        };
        let authenticated = match parsed {
            Some(line) if line.kind == "auth" => {
                constant_time_eq(line.token.as_bytes(), token.as_bytes())
            }
            _ => false,
        };
        if !authenticated {
            let _ = write_half
                .write_all(protocol::auth_error_line("authentication required").as_bytes())
                .await;
            let _ = write_half.shutdown().await;
            return;
        }
        if write_half
            .write_all(protocol::auth_ok_line().as_bytes())
            .await
            .is_err()
        {
            return;
        }
        subscribers.fetch_add(1, Ordering::Relaxed);
        let _subscriber_guard = SubscriberGuard(Arc::clone(&subscribers));

        let (tx, mut rx) = mpsc::channel::<String>(128);
        let mut writer = tokio::spawn(async move {
            while let Some(line) = rx.recv().await {
                if write_half.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
            }
            let _ = write_half.shutdown().await;
        });

        let event_tx = tx.clone();
        let event_task = tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(line) => {
                        if event_tx.send(line).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        loop {
            let mut line = String::new();
            match reader.read_line(&mut line).await {
                Ok(0) => break,
                Ok(_) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(request) = serde_json::from_str::<protocol::Request>(trimmed) {
                        match request.command.as_str() {
                            "engine_shutdown" => {
                                let _ = tx
                                    .send(protocol::ok_line(
                                        request.id,
                                        serde_json::json!({ "stopping": true }),
                                    ))
                                    .await;
                                shutdown.notify_one();
                                break;
                            }
                            "engine_status" => {
                                let _ = tx
                                    .send(protocol::ok_line(
                                        request.id,
                                        serde_json::json!({
                                            "engine": "mailx-engine",
                                            "version": env!("CARGO_PKG_VERSION"),
                                            "pid": std::process::id(),
                                            "subscribers": subscribers.load(Ordering::Relaxed),
                                        }),
                                    ))
                                    .await;
                                continue;
                            }
                            _ => {}
                        }
                    }
                    let response = protocol::process_line(&ctx, trimmed).await;
                    if tx.send(response).await.is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }

        event_task.abort();
        drop(tx);
        let _ = tokio::time::timeout(Duration::from_secs(2), &mut writer).await;
    }

    fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
        use subtle::ConstantTimeEq as _;
        a.len() == b.len() && bool::from(a.ct_eq(b))
    }

    #[allow(dead_code)]
    fn _assert_send_sync<T: Send + Sync>() {}

    #[allow(dead_code)]
    fn _assert_types() {
        _assert_send_sync::<EngineContext>();
        let _: Option<PathBuf> = None;
        let _: Option<Events> = None;
    }
}
