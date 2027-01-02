use std::net::{SocketAddr, SocketAddrV6};
use std::path::{Path, PathBuf};

use clap::Parser;
use p2p_controller::{build_router, stun_server, AppState, MasterToken, Store};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::oneshot;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "p2p-controller",
    version,
    about = "Single-binary zero-relay control plane and Web console for p2p-remote"
)]
struct Cli {
    /// Address and port to listen on.
    #[arg(long, env = "P2P_LISTEN", default_value = "0.0.0.0:18080")]
    listen: SocketAddr,

    /// Path to SQLite database file.
    #[arg(long, env = "P2P_DB", default_value = "p2p-controller.db")]
    db: PathBuf,

    /// Master bearer token (auto-generated and persisted if unset on first start).
    #[arg(long, env = "P2P_MASTER_TOKEN")]
    master_token: Option<String>,

    /// Public base URL used in install commands and Android QR binding payload.
    #[arg(long, env = "P2P_PUBLIC_URL")]
    public_url: Option<String>,

    /// Optional fallback controller URL (e.g., direct grey-cloud endpoint) included in install payloads and Android bind URI.
    #[arg(long, env = "P2P_FALLBACK_PUBLIC_URL")]
    fallback_public_url: Option<String>,

    /// Trust reverse-proxy headers such as X-Forwarded-Proto (defaults to true when --listen binds loopback).
    #[arg(long, env = "P2P_TRUST_PROXY_HEADERS")]
    trust_proxy_headers: bool,

    /// Directory containing built Web console static assets (web/dist).
    #[arg(long, env = "P2P_WEB_DIR")]
    web_dir: Option<PathBuf>,

    /// Directory containing release artifacts (android-latest.json, p2p-remote-android.apk).
    #[arg(long, env = "P2P_RELEASES_DIR")]
    releases_dir: Option<PathBuf>,

    /// UDP address for the built-in zero-relay STUN Binding responder (defaults to --listen; "off" disables).
    #[arg(long, env = "P2P_STUN_LISTEN")]
    stun_listen: Option<String>,

    /// Optional IPv6-only UDP address for the built-in STUN Binding responder (e.g. "[::]:3478"; "off" disables).
    #[arg(long, env = "P2P_STUN_LISTEN_V6")]
    stun_listen_v6: Option<String>,

    /// Public host:port advertised to agents for built-in STUN (auto-derived from --public-url when omitted).
    #[arg(long, env = "P2P_STUN_PUBLIC_ADDR")]
    stun_public_addr: Option<String>,
}

fn default_web_dir() -> PathBuf {
    let cwd_dist = PathBuf::from("web/dist");
    if cwd_dist.is_dir() {
        return cwd_dist;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let exe_dist = dir.join("web/dist");
            if exe_dist.is_dir() {
                return exe_dist;
            }
        }
    }
    cwd_dist
}

fn default_releases_dir(db_path: &Path) -> PathBuf {
    let opt_releases = PathBuf::from("/opt/p2p-remote/releases");
    if opt_releases.is_dir() {
        return opt_releases;
    }
    if db_path.as_os_str() != ":memory:" {
        if let Some(parent) = db_path.parent() {
            if !parent.as_os_str().is_empty() {
                let data_releases = parent.join("releases");
                if data_releases.is_dir() {
                    return data_releases;
                }
            }
        }
    }
    PathBuf::from("releases")
}

fn default_public_url(addr: SocketAddr) -> String {
    let port = addr.port();
    if addr.ip().is_unspecified() {
        format!("http://127.0.0.1:{port}")
    } else {
        format!("http://{addr}")
    }
}

fn parse_stun_listen(
    raw: Option<&str>,
    default_listen: SocketAddr,
) -> Result<Option<SocketAddr>, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(Some(default_listen)),
        Some(val) if val.eq_ignore_ascii_case("off") || val.eq_ignore_ascii_case("none") => {
            Ok(None)
        }
        Some(val) => val
            .parse::<SocketAddr>()
            .map(Some)
            .map_err(|e| format!("invalid --stun-listen '{val}': {e}")),
    }
}

fn parse_stun_listen_v6(raw: Option<&str>) -> Result<Option<SocketAddrV6>, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(val) if val.eq_ignore_ascii_case("off") || val.eq_ignore_ascii_case("none") => {
            Ok(None)
        }
        Some(val) => match val.parse::<SocketAddr>() {
            Ok(SocketAddr::V6(v6)) => Ok(Some(v6)),
            Ok(SocketAddr::V4(_)) => Err(format!(
                "invalid --stun-listen-v6 '{val}': expected an IPv6 socket address (e.g. [::]:3478)"
            )),
            Err(e) => Err(format!("invalid --stun-listen-v6 '{val}': {e}")),
        },
    }
}

fn should_warn_auto_derived_https_stun(
    public_url: &str,
    auto_derived: bool,
    stun_public_addr: Option<&str>,
) -> bool {
    auto_derived
        && stun_public_addr.is_some()
        && public_url
            .trim()
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
}

fn derive_stun_public_addr(public_url: &str, stun_port: u16) -> Option<String> {
    let trimmed = public_url.trim();
    let without_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let authority = without_scheme.split(['/', '?', '#']).next()?.trim();
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, right)| right)
        .unwrap_or(authority);
    if host_port.is_empty() {
        return None;
    }

    let host = if let Some(rest) = host_port.strip_prefix('[') {
        let end = rest.find(']')?;
        format!("[{}]", &rest[..end])
    } else if let Some((h, _)) = host_port.rsplit_once(':') {
        h.to_string()
    } else {
        host_port.to_string()
    };

    if host.is_empty() {
        return None;
    }
    Some(format!("{host}:{stun_port}"))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    let store = if cli.db.as_os_str() == ":memory:" {
        Store::open_in_memory()?
    } else {
        Store::open(&cli.db)?
    };
    let (token, was_generated) = store.load_or_create_master_token(cli.master_token.as_deref())?;

    if was_generated {
        println!("Generated initial master token (save this — shown once):");
        println!("  P2P_MASTER_TOKEN={token}");
    }

    let public_url_explicit = cli
        .public_url
        .as_deref()
        .map(str::trim)
        .is_some_and(|value| !value.is_empty());
    let public_url = cli
        .public_url
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| default_public_url(cli.listen));
    let fallback_public_url = cli
        .fallback_public_url
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty());
    let trust_proxy_headers = cli.trust_proxy_headers || cli.listen.ip().is_loopback();
    let web_dir = cli.web_dir.unwrap_or_else(default_web_dir);
    let releases_dir = cli
        .releases_dir
        .unwrap_or_else(|| default_releases_dir(&cli.db));

    let stun_listen_addr =
        parse_stun_listen(cli.stun_listen.as_deref(), cli.listen).map_err(std::io::Error::other)?;
    let stun_listen_v6_addr =
        parse_stun_listen_v6(cli.stun_listen_v6.as_deref()).map_err(std::io::Error::other)?;

    let mut stun_shutdown_tx = None;
    let mut stun_task = None;
    let mut bound_stun_addr = None;

    if let Some(addr) = stun_listen_addr {
        let udp_sock = UdpSocket::bind(addr).await?;
        let local_stun = udp_sock.local_addr()?;
        let (tx, rx) = oneshot::channel::<()>();
        stun_shutdown_tx = Some(tx);
        stun_task = Some(tokio::spawn(stun_server::serve_stun(udp_sock, rx)));
        bound_stun_addr = Some(local_stun);
    }

    let mut stun_v6_shutdown_tx = None;
    let mut stun_v6_task = None;
    let mut bound_stun_v6_addr = None;

    if let Some(addr_v6) = stun_listen_v6_addr {
        let udp_sock_v6 = stun_server::bind_ipv6_only_udp(addr_v6)?;
        let local_stun_v6 = udp_sock_v6.local_addr()?;
        let (tx, rx) = oneshot::channel::<()>();
        stun_v6_shutdown_tx = Some(tx);
        stun_v6_task = Some(tokio::spawn(stun_server::serve_stun(udp_sock_v6, rx)));
        bound_stun_v6_addr = Some(local_stun_v6);
    }

    let stun_public_addr_explicit = cli
        .stun_public_addr
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let stun_public_addr_auto_derived = stun_public_addr_explicit.is_none();
    let stun_public_addr = stun_public_addr_explicit.or_else(|| {
        bound_stun_addr
            .or(bound_stun_v6_addr)
            .and_then(|addr| derive_stun_public_addr(&public_url, addr.port()))
    });

    if should_warn_auto_derived_https_stun(
        &public_url,
        stun_public_addr_auto_derived,
        stun_public_addr.as_deref(),
    ) {
        warn!(
            public_url = %public_url,
            stun_public_addr = ?stun_public_addr,
            "HTTPS --public-url detected with auto-derived --stun-public-addr; if this host is proxied behind Cloudflare orange-cloud/CDN, UDP STUN packets will be blackholed. Pass --stun-public-addr <direct-host-or-ip:port> pointing to a grey-cloud DNS name or direct IP."
        );
    }

    let state = AppState::new(
        store,
        MasterToken::new(token),
        public_url.clone(),
        web_dir.clone(),
    )
    .with_releases_dir(releases_dir.clone())
    .with_stun_public_addr(stun_public_addr.clone())
    .with_fallback_public_url(fallback_public_url.clone())
    .with_trust_proxy_headers(trust_proxy_headers)
    .with_dynamic_public_url(!public_url_explicit);
    let shutdown_state = state.clone();
    let watchdog_state = state.clone();
    let mut watchdog_shutdown = state.subscribe_shutdown();
    let wal_store = state.store.clone();
    let mut wal_shutdown = state.subscribe_shutdown();
    let _ = state.load_or_refresh_manifest(true).await;
    let watchdog_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(5));
        loop {
            tokio::select! {
                _ = interval.tick() => {
                    watchdog_state.reap_stale_update_jobs().await;
                    watchdog_state.reap_expired_proxy_uploads().await;
                }
                _ = watchdog_shutdown.changed() => {
                    break;
                }
            }
        }
    });
    let wal_checkpoint_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(3600));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        interval.tick().await; // skip immediate tick on startup
        loop {
            tokio::select! {
                _ = interval.tick() => {
                    if let Err(err) = wal_store.checkpoint_wal_async().await {
                        warn!(error = %err, "periodic SQLite WAL checkpoint failed");
                    }
                }
                _ = wal_shutdown.changed() => {
                    break;
                }
            }
        }
    });
    let router = build_router(state).await;

    let listener = TcpListener::bind(cli.listen).await?;
    let bound = listener.local_addr()?;
    info!(
        listen = %bound,
        public_url = %public_url,
        fallback_public_url = ?fallback_public_url,
        trust_proxy_headers,
        stun_listen = ?bound_stun_addr,
        stun_listen_v6 = ?bound_stun_v6_addr,
        stun_public_addr = ?stun_public_addr,
        web_dir = %web_dir.display(),
        releases_dir = %releases_dir.display(),
        relay_enabled = false,
        "p2p-controller started"
    );

    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            info!("shutdown signal received");
            shutdown_state.notify_shutdown();
        })
        .await?;

    if let Some(tx) = stun_shutdown_tx {
        let _ = tx.send(());
    }
    if let Some(tx) = stun_v6_shutdown_tx {
        let _ = tx.send(());
    }
    if let Some(task) = stun_task {
        let _ = task.await;
    }
    if let Some(task) = stun_v6_task {
        let _ = task.await;
    }
    let _ = watchdog_task.await;
    let _ = wal_checkpoint_task.await;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stun_cli_helpers_derive_and_parse_correctly() {
        let default_addr: SocketAddr = "0.0.0.0:18080".parse().unwrap();
        assert_eq!(
            parse_stun_listen(None, default_addr).unwrap(),
            Some(default_addr)
        );
        assert_eq!(parse_stun_listen(Some("off"), default_addr).unwrap(), None);
        assert_eq!(parse_stun_listen(Some("OFF"), default_addr).unwrap(), None);
        assert_eq!(
            parse_stun_listen(Some("127.0.0.1:3478"), default_addr).unwrap(),
            Some("127.0.0.1:3478".parse().unwrap())
        );
        assert!(parse_stun_listen(Some("not-an-addr"), default_addr).is_err());

        assert_eq!(
            derive_stun_public_addr("http://127.0.0.1:18080", 18080).as_deref(),
            Some("127.0.0.1:18080")
        );
        assert_eq!(
            derive_stun_public_addr("https://ctrl.example.com:8443/app", 3478).as_deref(),
            Some("ctrl.example.com:3478")
        );
        assert_eq!(
            derive_stun_public_addr("http://[2001:db8::1]:18080", 18080).as_deref(),
            Some("[2001:db8::1]:18080")
        );

        assert_eq!(parse_stun_listen_v6(None).unwrap(), None);
        assert_eq!(parse_stun_listen_v6(Some("off")).unwrap(), None);
        assert_eq!(
            parse_stun_listen_v6(Some("[::]:3478")).unwrap(),
            Some("[::]:3478".parse().unwrap())
        );
        assert!(parse_stun_listen_v6(Some("0.0.0.0:3478")).is_err());
        assert!(parse_stun_listen_v6(Some("bad-addr")).is_err());

        assert!(should_warn_auto_derived_https_stun(
            "https://ctrl.example.com",
            true,
            Some("ctrl.example.com:3478")
        ));
        assert!(!should_warn_auto_derived_https_stun(
            "https://ctrl.example.com",
            false,
            Some("direct.example.com:3478")
        ));
        assert!(!should_warn_auto_derived_https_stun(
            "http://ctrl.example.com",
            true,
            Some("ctrl.example.com:3478")
        ));
        assert!(!should_warn_auto_derived_https_stun(
            "https://ctrl.example.com",
            true,
            None
        ));
    }
}
