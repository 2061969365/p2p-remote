use std::net::SocketAddr;
use std::path::PathBuf;

use clap::Parser;
use p2p_controller::{build_router, AppState, MasterToken, Store};
use tokio::net::TcpListener;
use tracing::info;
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

    /// Directory containing built Web console static assets (web/dist).
    #[arg(long, env = "P2P_WEB_DIR")]
    web_dir: Option<PathBuf>,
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

fn default_public_url(addr: SocketAddr) -> String {
    let port = addr.port();
    if addr.ip().is_unspecified() {
        format!("http://127.0.0.1:{port}")
    } else {
        format!("http://{addr}")
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    let store = Store::open(&cli.db)?;
    let (token, was_generated) = store.load_or_create_master_token(cli.master_token.as_deref())?;

    if was_generated {
        println!("Generated initial master token (save this — shown once):");
        println!("  P2P_MASTER_TOKEN={token}");
    }

    let public_url = cli
        .public_url
        .unwrap_or_else(|| default_public_url(cli.listen));
    let web_dir = cli.web_dir.unwrap_or_else(default_web_dir);

    let state = AppState::new(
        store,
        MasterToken::new(token),
        public_url.clone(),
        web_dir.clone(),
    );
    let router = build_router(state).await;

    let listener = TcpListener::bind(cli.listen).await?;
    let bound = listener.local_addr()?;
    info!(
        listen = %bound,
        public_url = %public_url,
        web_dir = %web_dir.display(),
        relay_enabled = false,
        "p2p-controller started"
    );

    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            info!("shutdown signal received");
        })
        .await?;

    Ok(())
}
