//! Single-binary, zero-relay control plane and Web console server for `p2p-remote`.

pub mod api;
pub mod auth;
pub mod proxy_fs;
pub mod state;
pub mod store;
pub mod stun_server;
pub mod updates;
pub mod ws;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use axum::extract::DefaultBodyLimit;
use axum::http::header;
use axum::routing::{delete, get, post};
use axum::Router;
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::oneshot;
use tower_http::cors::{Any, CorsLayer};

pub use auth::MasterToken;
pub use state::{AppState, FileProxyReply, ProxyError};
pub use store::{Store, StoreError};

/// Builds the full Axum router for `p2p-controller` (REST API, WebSocket signaling, static UI).
pub async fn build_router(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any)
        .expose_headers([
            header::CONTENT_LENGTH,
            header::CONTENT_RANGE,
            header::ACCEPT_RANGES,
            header::CONTENT_DISPOSITION,
            header::ETAG,
        ]);

    let proxy_upload_route =
        post(proxy_fs::proxy_fs_upload).layer(DefaultBodyLimit::max(proxy_fs::MAX_UPLOAD_BYTES));
    let proxy_upload_chunk_route = post(proxy_fs::proxy_fs_upload_chunk)
        .layer(DefaultBodyLimit::max(proxy_fs::CHUNKED_PROXY_UPLOAD_ROUTE_BODY_LIMIT));

    Router::new()
        .route("/api/v1/health", get(api::health))
        .route("/api/v1/auth/verify", post(api::verify_auth))
        .route("/api/v1/overview", get(api::get_overview))
        .route("/api/v1/events", get(api::sse_events))
        .route("/api/v1/devices", get(api::list_devices))
        .route(
            "/api/v1/devices/prune-offline",
            post(api::prune_offline_devices),
        )
        .route(
            "/api/v1/devices/update-all",
            post(api::trigger_update_all),
        )
        .route("/api/v1/devices/:id", delete(api::delete_device))
        .route("/api/v1/devices/:id/reconnect", post(api::reconnect_device))
        .route("/api/v1/devices/:id/update", post(api::trigger_device_update))
        .route("/api/v1/devices/:id/power", post(api::trigger_device_power))
        .route("/api/v1/updates", get(api::list_update_jobs))
        .route(
            "/api/v1/network",
            get(api::get_network)
                .put(api::put_network)
                .post(api::put_network),
        )
        .route("/api/v1/links", get(api::list_links))
        .route("/api/v1/install/:platform", get(api::get_install_payload))
        .route("/api/v1/releases", get(api::list_releases))
        .route("/api/v1/releases/manifest", get(api::get_release_manifest))
        .route(
            "/api/v1/releases/refresh",
            post(api::refresh_release_manifest),
        )
        .route(
            "/api/v1/releases/download/:target/:component",
            get(api::download_release_artifact).head(api::head_release_artifact),
        )
        .route("/api/v1/app/version", get(api::get_app_version))
        .route(
            "/api/v1/releases/android/latest.apk",
            get(api::download_android_latest_apk).head(api::head_android_latest_apk),
        )
        .route("/api/v1/proxy-fs/roots", get(proxy_fs::proxy_fs_roots))
        .route(
            "/api/v1/proxy-fs/shortcuts",
            get(proxy_fs::proxy_fs_shortcuts),
        )
        .route("/api/v1/proxy-fs/list", get(proxy_fs::proxy_fs_list))
        .route("/api/v1/proxy-fs/stat", get(proxy_fs::proxy_fs_stat))
        .route("/api/v1/proxy-fs/thumb", get(proxy_fs::proxy_fs_thumb))
        .route(
            "/api/v1/proxy-fs/download",
            get(proxy_fs::proxy_fs_download).head(proxy_fs::proxy_fs_download_head),
        )
        .route("/api/v1/proxy-fs/upload", proxy_upload_route)
        .route(
            "/api/v1/proxy-fs/upload-init",
            post(proxy_fs::proxy_fs_upload_init),
        )
        .route("/api/v1/proxy-fs/upload-chunk", proxy_upload_chunk_route)
        .route(
            "/api/v1/proxy-fs/upload-finish",
            post(proxy_fs::proxy_fs_upload_finish),
        )
        .route(
            "/api/v1/proxy-fs/upload-abort",
            post(proxy_fs::proxy_fs_upload_abort),
        )
        .route("/api/v1/proxy-fs/mkdir", post(proxy_fs::proxy_fs_mkdir))
        .route("/api/v1/proxy-fs/rename", post(proxy_fs::proxy_fs_rename))
        .route("/api/v1/proxy-fs/delete", post(proxy_fs::proxy_fs_delete))
        .route("/install/windows.ps1", get(api::install_windows_script))
        .route("/install/linux.sh", get(api::install_linux_script))
        .route("/ws/agent", get(ws::ws_agent_handler))
        .fallback(api::static_fallback)
        .layer(cors)
        .with_state(state)
}

/// Handle to a running embedded `p2p-controller` instance (useful for integration tests).
pub struct ControllerHandle {
    pub local_addr: SocketAddr,
    pub stun_addr: Option<SocketAddr>,
    pub master_token: String,
    pub state: AppState,
    shutdown_tx: Option<oneshot::Sender<()>>,
    stun_shutdown_tx: Option<oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
    stun_task: Option<tokio::task::JoinHandle<()>>,
}

impl ControllerHandle {
    /// Spawns an in-memory controller bound to `127.0.0.1:0` with an ephemeral loopback UDP STUN server.
    pub async fn spawn_ephemeral(master_token: Option<String>) -> Result<Self, StoreError> {
        let store = Store::open_in_memory()?;
        let (token, _) = store.load_or_create_master_token(master_token.as_deref())?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let local_addr = listener.local_addr()?;
        let public_url = format!("http://{local_addr}");

        let stun_socket = UdpSocket::bind("127.0.0.1:0").await?;
        let stun_local_addr = stun_socket.local_addr()?;
        let (stun_shutdown_tx, stun_shutdown_rx) = oneshot::channel::<()>();
        let stun_task = tokio::spawn(stun_server::serve_stun(stun_socket, stun_shutdown_rx));

        let state = AppState::new(
            store,
            MasterToken::new(token.clone()),
            public_url,
            PathBuf::from("web/dist"),
        )
        .with_stun_public_addr(Some(stun_local_addr.to_string()));

        let mut handle = Self::spawn_with_listener(listener, state, token).await?;
        handle.stun_addr = Some(stun_local_addr);
        handle.stun_shutdown_tx = Some(stun_shutdown_tx);
        handle.stun_task = Some(stun_task);
        Ok(handle)
    }

    pub async fn spawn_with_listener(
        listener: TcpListener,
        state: AppState,
        master_token: String,
    ) -> Result<Self, StoreError> {
        let local_addr = listener.local_addr()?;
        let router = build_router(state.clone()).await;
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

        let task = tokio::spawn(async move {
            let server = axum::serve(listener, router).with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            });
            let _ = server.await;
        });

        Ok(Self {
            local_addr,
            stun_addr: None,
            master_token,
            state,
            shutdown_tx: Some(shutdown_tx),
            stun_shutdown_tx: None,
            task,
            stun_task: None,
        })
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.local_addr)
    }

    pub fn ws_url(&self) -> String {
        format!(
            "ws://{}/ws/agent?token={}",
            self.local_addr, self.master_token
        )
    }

    pub async fn shutdown(mut self) {
        self.state.notify_shutdown();
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(tx) = self.stun_shutdown_tx.take() {
            let _ = tx.send(());
        }
        if tokio::time::timeout(Duration::from_secs(2), &mut self.task)
            .await
            .is_err()
        {
            self.task.abort();
            let _ = self.task.await;
        }
        if let Some(mut stun_task) = self.stun_task.take() {
            if tokio::time::timeout(Duration::from_secs(2), &mut stun_task)
                .await
                .is_err()
            {
                stun_task.abort();
                let _ = stun_task.await;
            }
        }
    }
}
