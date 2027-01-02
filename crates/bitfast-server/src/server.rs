//! Session lifecycle: bind, serve, refresh the pairing code, stop.

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bitfast_core::db::Db;
use bitfast_core::pairing::{self, Transport};
use bitfast_core::session::{SessionConfig, SessionStarted};
use bitfast_core::tls::Fingerprint;
use bitfast_core::tokens::now_ms;
use bitfast_core::{CoreError, Result};
use serde::Serialize;
use tokio::sync::oneshot;

use crate::qr;
use crate::routes;
use crate::state::{AppState, StateSetup};
use crate::tls::TlsIdentity;

/// Default name shown to phones.
pub const DEFAULT_HOST_NAME: &str = "Bit-Fast host";

/// Everything needed to start a session.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// Private LAN address to bind. Never a public interface by design.
    pub bind_ip: IpAddr,
    /// TCP port. `0` asks the OS for a free port.
    pub port: u16,
    pub host_name: String,
    /// Destination folder for completed uploads.
    pub incoming_dir: PathBuf,
    /// SQLite file that stores resume metadata.
    pub db_path: PathBuf,
    /// Lifetime of a pairing code.
    pub pairing_ttl: Duration,
    /// Accept uploads from approved devices without a per-file prompt.
    pub auto_accept_uploads: bool,
    /// Resume granularity (8 MiB per the release scope).
    pub chunk_size: u64,
    /// Hard cap on how long a session may stay open.
    pub max_session_duration: Duration,
    /// Keep resume metadata in memory only (used by tests and `--ephemeral`).
    pub ephemeral_db: bool,
    /// Which transport the session speaks.
    ///
    /// `Browser` is the plain-HTTP mode used by Chrome/Safari on the same LAN
    /// and is explicitly unencrypted. `Native` serves the same API over TLS 1.3
    /// with a certificate the client pins, and its QR payload carries the
    /// fingerprint instead of an `http://` URL.
    pub transport: TransportMode,
}

/// Transport a session is served over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportMode {
    /// Plain HTTP for browser clients. Unencrypted by design.
    Browser,
    /// TLS 1.3 with a pinned, ephemeral certificate, for native app clients.
    Native,
}

impl TransportMode {
    pub fn is_encrypted(self) -> bool {
        matches!(self, TransportMode::Native)
    }
}

impl ServerConfig {
    pub fn new(bind_ip: IpAddr, incoming_dir: PathBuf, db_path: PathBuf) -> Self {
        Self {
            bind_ip,
            port: crate::net::DEFAULT_PORT,
            host_name: DEFAULT_HOST_NAME.to_string(),
            incoming_dir,
            db_path,
            pairing_ttl: Duration::from_secs(300),
            auto_accept_uploads: false,
            chunk_size: bitfast_core::DEFAULT_CHUNK_SIZE,
            max_session_duration: Duration::from_secs(12 * 60 * 60),
            ephemeral_db: false,
            transport: TransportMode::Browser,
        }
    }
}

/// What the host UI needs in order to show the QR code.
#[derive(Debug, Clone, Serialize)]
pub struct SessionInfo {
    pub session_id: String,
    pub host_name: String,
    pub ip: String,
    pub port: u16,
    /// Address without the secret, e.g. `http://192.168.1.5:47823`.
    pub url: String,
    /// `ip:port` for manual typing.
    pub manual_address: String,
    /// Short-lived pairing code.
    pub pairing_code: String,
    /// Full link (with the code in the URL fragment) that the QR encodes.
    pub pairing_link: String,
    pub pairing_expires_at_ms: u64,
    pub qr_svg: String,
    pub qr_terminal: String,
    pub incoming_dir: String,
    pub started_at_ms: u64,
    pub session_expires_at_ms: u64,
    /// True only when the session is served over TLS 1.3.
    pub encrypted: bool,
    /// SHA-256 of the session certificate, hex. `Some` in native mode only: this
    /// is the value native clients pin and browsers cannot use.
    pub certificate_fingerprint: Option<String>,
    /// `bitfast://pair?...` link for native clients. `Some` in native mode only.
    pub native_pairing_link: Option<String>,
}

/// Build the shared state (DB, upload manager, recovery) without serving yet.
pub fn prepare_state(config: &ServerConfig) -> Result<AppState> {
    let db = if config.ephemeral_db {
        Arc::new(Db::open_in_memory()?)
    } else {
        Arc::new(Db::open(&config.db_path)?)
    };
    let state = AppState::new(StateSetup {
        db,
        host_name: config.host_name.clone(),
        incoming_dir: config.incoming_dir.clone(),
        chunk_size: config.chunk_size,
        auto_accept_uploads: config.auto_accept_uploads,
        pairing_ttl: config.pairing_ttl,
    })?;
    let report = state.inner.uploads.recover()?;
    if report.interrupted > 0 || report.dropped > 0 {
        tracing::info!(
            interrupted = report.interrupted,
            dropped = report.dropped,
            "resume state recovered"
        );
    }
    Ok(state)
}

/// Start the sharing session (pairing code) on prepared state.
pub fn begin_session(state: &AppState, config: &ServerConfig) -> Result<SessionStarted> {
    state.inner.session.start(SessionConfig {
        host_name: config.host_name.clone(),
        pairing_ttl: config.pairing_ttl,
        transport_encrypted: config.transport.is_encrypted(),
        auto_accept_uploads: config.auto_accept_uploads,
    })
}

/// A running LAN server. Dropping it does **not** keep serving: call
/// [`LanServer::stop`] so listeners, tokens and shares are torn down.
pub struct LanServer {
    state: AppState,
    info: Mutex<SessionInfo>,
    config: ServerConfig,
    shutdown: Mutex<Option<ShutdownHandle>>,
    serve_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    watchdog: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

/// How the listener is asked to stop, per transport.
enum ShutdownHandle {
    /// `axum::serve` with a graceful-shutdown future.
    Browser(oneshot::Sender<()>),
    /// `axum-server` keeps its own handle.
    Native(axum_server::Handle),
}

impl LanServer {
    pub fn info(&self) -> SessionInfo {
        self.info
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    pub fn state(&self) -> &AppState {
        &self.state
    }

    pub fn config(&self) -> &ServerConfig {
        &self.config
    }

    pub fn set_auto_accept_uploads(&self, enabled: bool) {
        self.state.set_auto_accept_uploads(enabled);
    }

    /// Issue a new pairing code (and QR) after the previous one expired.
    pub fn refresh_pairing_code(&self) -> Result<SessionInfo> {
        let started = self
            .state
            .inner
            .session
            .refresh_pairing_code(self.config.pairing_ttl)?;
        let mut info = self.info.lock().unwrap_or_else(|err| err.into_inner());
        let refreshed = compose_info(
            &self.config,
            &info.ip,
            info.port,
            &info.session_id,
            &started.pairing_code,
            started.pairing_expires_at_ms,
            info.started_at_ms,
            info.certificate_fingerprint
                .as_deref()
                .and_then(|hex| Fingerprint::parse(hex).ok())
                .as_ref(),
        )?;
        *info = refreshed.clone();
        Ok(refreshed)
    }

    /// Stop serving, invalidate every token and drop the share list.
    pub async fn stop(self) {
        // Each guard is released before the next await: a std::sync::MutexGuard
        // is not Send, so holding one across an await point makes the whole
        // future non-Send (the Tauri command that awaits this would not compile).
        let shutdown = {
            let mut guard = self.shutdown.lock().unwrap_or_else(|err| err.into_inner());
            guard.take()
        };
        match shutdown {
            Some(ShutdownHandle::Browser(tx)) => {
                let _ = tx.send(());
            }
            Some(ShutdownHandle::Native(handle)) => {
                // Give in-flight handshakes a moment, then drop the listener.
                handle.graceful_shutdown(Some(Duration::from_millis(250)));
            }
            None => {}
        }
        let serve_task = {
            let mut guard = self
                .serve_task
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            guard.take()
        };
        if let Some(task) = serve_task {
            let _ = task.await;
        }
        let watchdog = {
            let mut guard = self.watchdog.lock().unwrap_or_else(|err| err.into_inner());
            guard.take()
        };
        if let Some(watchdog) = watchdog {
            watchdog.abort();
        }
        self.state.inner.session.stop();
        self.state.clear_shared_files();
        tracing::info!("sharing session stopped");
    }
}

/// Bind the listener and start serving. Returns once the socket is listening.
pub async fn start_session(config: ServerConfig) -> Result<LanServer> {
    // Binding every interface would expose the session on whatever network the
    // laptop happens to be on, including a public one. The user picks the LAN
    // address explicitly instead.
    if config.bind_ip.is_unspecified() {
        return Err(CoreError::Other(
            "refusing to listen on 0.0.0.0: choose the specific local network address to share on"
                .to_string(),
        ));
    }

    let state = prepare_state(&config)?;

    let requested = SocketAddr::new(config.bind_ip, config.port);
    let app = routes::router(state.clone());

    // Both transports serve the same router; only the listener differs.
    let (address, identity, shutdown, serve_task) = match config.transport {
        TransportMode::Browser => {
            let listener = tokio::net::TcpListener::bind(requested)
                .await
                .map_err(|err| listen_error(requested, err))?;
            let address = listener.local_addr()?;
            let (stop_tx, stop_rx) = oneshot::channel::<()>();
            let task = tokio::spawn(async move {
                let served = axum::serve(
                    listener,
                    app.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .with_graceful_shutdown(async move {
                    let _ = stop_rx.await;
                })
                .await;
                if let Err(err) = served {
                    tracing::error!(error = %err, "the LAN server stopped with an error");
                }
            });
            (
                address,
                None,
                ShutdownHandle::Browser(stop_tx),
                task,
            )
        }
        TransportMode::Native => {
            // A std listener so `axum-server` can take it over; binding first
            // means `local_addr` reports the real port even when port 0 was
            // requested.
            let listener = std::net::TcpListener::bind(requested)
                .map_err(|err| listen_error(requested, err))?;
            listener
                .set_nonblocking(true)
                .map_err(|err| CoreError::Other(format!("could not configure the listener: {err}")))?;
            let address = listener.local_addr()?;

            let identity = TlsIdentity::generate(&config.host_name, &address.ip().to_string())?;
            let rustls_config =
                axum_server::tls_rustls::RustlsConfig::from_config(identity.server_config()?);
            let handle = axum_server::Handle::new();
            let serve_handle = handle.clone();
            let task = tokio::spawn(async move {
                let served = axum_server::from_tcp_rustls(listener, rustls_config)
                    .handle(serve_handle)
                    .serve(app.into_make_service_with_connect_info::<SocketAddr>())
                    .await;
                if let Err(err) = served {
                    tracing::error!(error = %err, "the TLS server stopped with an error");
                }
            });
            (
                address,
                Some(identity),
                ShutdownHandle::Native(handle),
                task,
            )
        }
    };

    let started = begin_session(&state, &config)?;
    let info = compose_info(
        &config,
        &address.ip().to_string(),
        address.port(),
        &started.session_id,
        &started.pairing_code,
        started.pairing_expires_at_ms,
        now_ms(),
        identity.as_ref().map(TlsIdentity::fingerprint),
    )?;

    // Sessions expire on their own so a forgotten host does not stay reachable.
    let watchdog = {
        let state = state.clone();
        let duration = config.max_session_duration;
        tokio::spawn(async move {
            tokio::time::sleep(duration).await;
            if state.inner.session.is_running() {
                tracing::info!("session lifetime reached; closing the sharing session");
                state.inner.session.stop();
            }
        })
    };

    tracing::info!(
        address = %info.manual_address,
        host = %config.host_name,
        "sharing session started"
    );

    Ok(LanServer {
        state,
        info: Mutex::new(info),
        config,
        shutdown: Mutex::new(Some(shutdown)),
        serve_task: Mutex::new(Some(serve_task)),
        watchdog: Mutex::new(Some(watchdog)),
    })
}

fn listen_error(requested: SocketAddr, err: std::io::Error) -> CoreError {
    CoreError::Other(format!(
        "could not listen on {requested}: {err}. Another app may be using this port, or the \
         firewall blocks it."
    ))
}

#[allow(clippy::too_many_arguments)]
fn compose_info(
    config: &ServerConfig,
    ip: &str,
    port: u16,
    session_id: &str,
    pairing_code: &str,
    pairing_expires_at_ms: u64,
    started_at_ms: u64,
    fingerprint: Option<&Fingerprint>,
) -> Result<SessionInfo> {
    // Native sessions encode the pinned fingerprint; browser sessions encode a
    // plain http:// link and carry no pin at all.
    let native_pairing_link = fingerprint.map(|pin| {
        pairing::native_link(ip, port, pairing_code, pin.as_hex())
    });
    let pairing_link = match &native_pairing_link {
        Some(link) => link.clone(),
        None => qr::pairing_url(ip, port, pairing_code),
    };
    let transport = if fingerprint.is_some() {
        Transport::NativeTls
    } else {
        Transport::Browser
    };
    Ok(SessionInfo {
        session_id: session_id.to_string(),
        host_name: config.host_name.clone(),
        ip: ip.to_string(),
        port,
        url: match transport {
            Transport::NativeTls => format!("https://{ip}:{port}"),
            Transport::Browser => qr::base_url(ip, port),
        },
        manual_address: format!("{ip}:{port}"),
        pairing_code: pairing_code.to_string(),
        qr_svg: qr::qr_svg(&pairing_link)?,
        qr_terminal: qr::qr_terminal(&pairing_link)?,
        pairing_link,
        pairing_expires_at_ms,
        incoming_dir: config.incoming_dir.display().to_string(),
        started_at_ms,
        session_expires_at_ms: started_at_ms + config.max_session_duration.as_millis() as u64,
        encrypted: transport.is_encrypted(),
        certificate_fingerprint: fingerprint.map(|pin| pin.as_hex().to_string()),
        native_pairing_link,
    })
}
