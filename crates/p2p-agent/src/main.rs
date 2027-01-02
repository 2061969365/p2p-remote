use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use clap::Parser;
use p2p_agent::{
    build_local_api_router, run_controller_client, AgentConfig, LocalApiState, SessionManager,
};
use tokio::net::TcpListener;
use tracing::{error, info};

#[derive(Debug, Parser)]
#[command(
    name = "p2p-agent",
    version,
    about = "Headless cross-platform multi-session node agent for p2p-remote"
)]
struct Cli {
    /// Path to TOML configuration file.
    #[arg(long, env = "P2P_AGENT_CONFIG")]
    config: Option<PathBuf>,

    /// Controller HTTP/HTTPS base URL (e.g. http://127.0.0.1:18080).
    #[arg(long, env = "P2P_CONTROLLER_URL")]
    controller: Option<String>,

    /// Optional fallback controller URL(s) for active-standby failover.
    #[arg(
        long = "fallback-controller",
        env = "P2P_FALLBACK_CONTROLLER_URLS",
        value_delimiter = ','
    )]
    fallback_controllers: Vec<String>,

    /// Master token for authenticating with p2p-controller.
    #[arg(long, env = "P2P_MASTER_TOKEN")]
    token: Option<String>,

    /// Explicit device ID (defaults to generated stable ID).
    #[arg(long, env = "P2P_DEVICE_ID")]
    device_id: Option<String>,

    /// Human-friendly device name (defaults to hostname).
    #[arg(long, env = "P2P_DEVICE_NAME")]
    name: Option<String>,

    /// Agent role: auto | host | guest.
    #[arg(long, env = "P2P_ROLE")]
    role: Option<String>,

    /// Local loopback management API bind address (default 127.0.0.1:18800).
    #[arg(long, env = "P2P_LOCAL_API_LISTEN")]
    local_api: Option<String>,

    /// Dry-run mode for remote power actions (returns command string without executing).
    #[arg(long, env = "P2P_POWER_DRY_RUN")]
    power_dry_run: bool,

    /// Disable the remote file manager RPC endpoint.
    #[arg(long)]
    disable_fs: bool,

    /// Enforce read-only mode on the remote file manager RPC endpoint.
    #[arg(long)]
    fs_read_only: bool,

    /// Restrict remote file manager access to one or more root directories.
    #[arg(long = "fs-root")]
    fs_roots: Vec<PathBuf>,

    /// Disable the remote power control RPC endpoint.
    #[arg(long)]
    disable_power: bool,

    /// Enable optional Layer-3 TUN overlay support (inactive in PortForward mode).
    #[arg(long, env = "P2P_TUN_ENABLED")]
    enable_tun: bool,

    /// Disable IPv6 discovery and enforce pure IPv4-only punching.
    #[arg(long, env = "P2P_DISABLE_IPV6")]
    disable_ipv6: bool,

    /// Base64-encoded 32-byte shared mesh PSK (never logged).
    #[arg(long, env = "P2P_PSK_BASE64")]
    psk: Option<String>,

    /// Direct UDP bind address for deterministic peer/CI testing (e.g. 127.0.0.1:19100).
    #[arg(long)]
    direct_bind: Option<SocketAddr>,

    /// Direct UDP peer address for deterministic peer/CI testing (e.g. 127.0.0.1:19101).
    #[arg(long)]
    direct_peer: Option<SocketAddr>,

    /// Direct mode role: host (responder) | guest (initiator).
    #[arg(long)]
    direct_role: Option<String>,

    /// Peer device ID label used in direct mode (defaults to "direct-peer").
    #[arg(long)]
    direct_peer_id: Option<String>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut rt_builder = tokio::runtime::Builder::new_multi_thread();
    rt_builder.enable_all();
    #[cfg(any(target_arch = "arm", target_os = "android"))]
    rt_builder.worker_threads(2);
    let rt = rt_builder.build()?;
    rt.block_on(async_main())
}

async fn async_main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();

    // Best-effort cleanup of stale .old / .update.tmp.* files from prior self-updates.
    p2p_agent::updater::cleanup_old_binaries();

    let mut cfg = match cli.config {
        Some(ref path) => AgentConfig::from_toml_file(path)?,
        None => AgentConfig::default(),
    };

    if let Some(v) = cli.controller {
        cfg.controller_url = v;
    }
    if !cli.fallback_controllers.is_empty() {
        cfg.fallback_controller_urls = cli.fallback_controllers;
    }
    if let Some(v) = cli.token {
        cfg.master_token = v;
    }
    if let Some(v) = cli.device_id {
        cfg.device_id = v;
    }
    cfg.device_id = p2p_agent::config::load_or_persist_device_id(
        cli.config.as_deref(),
        &cfg.device_id,
    );
    if let Some(v) = cli.name {
        cfg.device_name = v;
    }
    if let Some(v) = cli.role {
        cfg.role = v;
    }
    if let Some(v) = cli.local_api {
        cfg.local_api_listen = v;
    }
    if cli.power_dry_run {
        cfg.power_dry_run = true;
    }
    if cli.disable_fs {
        cfg.fs_enabled = false;
    }
    if cli.fs_read_only {
        cfg.fs_read_only = true;
    }
    if !cli.fs_roots.is_empty() {
        cfg.fs_allowed_roots = cli.fs_roots;
    }
    if cli.disable_power {
        cfg.power_enabled = false;
    }
    if cli.enable_tun {
        cfg.tun_enabled = true;
    }
    if cli.disable_ipv6 {
        cfg.disable_ipv6_discovery = true;
    }
    if cli.psk.is_some() {
        cfg.psk_base64 = cli.psk;
    }

    let manager = Arc::new(SessionManager::new(cfg.clone())?);

    // Optional controller WS signaling client (tunnels survive controller disconnects).
    let controller_handle =
        if !cfg.controller_url.trim().is_empty() && !cfg.master_token.trim().is_empty() {
            let (handle, _ws_task) = run_controller_client(Arc::clone(&manager));
            Some(handle)
        } else {
            info!("Controller URL or token not provided; running without signaling WS");
            None
        };

    // Optional deterministic direct-peer mode for cross-OS / loopback CI testing.
    if let Some(bind_addr) = cli.direct_bind {
        let mgr = Arc::clone(&manager);
        let role = cli.direct_role.unwrap_or_else(|| "guest".to_string());
        let peer_id = cli
            .direct_peer_id
            .unwrap_or_else(|| "direct-peer".to_string());
        let peer_addr = cli.direct_peer;
        tokio::spawn(async move {
            let res = match role.as_str() {
                "host" | "responder" => {
                    mgr.accept_direct_host_session(peer_id.clone(), bind_addr, peer_addr)
                        .await
                }
                _ => match peer_addr {
                    Some(addr) => {
                        mgr.add_direct_peer_session(peer_id.clone(), bind_addr, addr)
                            .await
                    }
                    None => {
                        error!("--direct-peer is required when --direct-role=guest");
                        return;
                    }
                },
            };
            match res {
                Ok(_) => info!(peer = %peer_id, role = %role, "Direct peer session established"),
                Err(e) => {
                    error!(peer = %peer_id, role = %role, error = %e, "Direct peer session failed")
                }
            }
        });
    }

    // Bind local loopback management API strictly on the configured address.
    let api_addr: SocketAddr = cfg.local_api_listen.parse()?;
    let listener = TcpListener::bind(api_addr).await?;
    info!(
        device_id = %cfg.device_id,
        device_name = %cfg.device_name,
        local_api = %api_addr,
        power_dry_run = cfg.power_dry_run,
        tun_enabled = cfg.tun_enabled,
        "p2p-agent started"
    );

    let api_state = LocalApiState {
        manager: Arc::clone(&manager),
        controller: controller_handle.clone(),
        master_token: cfg.master_token.clone(),
    };
    let router = build_local_api_router(api_state);

    let server = axum::serve(listener, router).with_graceful_shutdown(async {
        let update_shutdown = p2p_agent::updater::update_shutdown_notify();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                info!("Received shutdown signal");
            }
            _ = update_shutdown.notified() => {
                info!("Received self-update graceful shutdown signal");
            }
        }
    });
    server.await?;

    if let Some(ctrl) = controller_handle {
        ctrl.shutdown();
    }
    manager.shutdown().await;
    info!("p2p-agent exited cleanly");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_disable_ipv6_flag_parses() {
        let default_cli = Cli::try_parse_from(["p2p-agent"]).expect("parse default");
        assert!(!default_cli.disable_ipv6);

        let v4_cli =
            Cli::try_parse_from(["p2p-agent", "--disable-ipv6"]).expect("parse --disable-ipv6");
        assert!(v4_cli.disable_ipv6);
    }
}
