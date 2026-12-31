#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod status;

#[cfg(windows)]
mod tray_windows;

use std::path::PathBuf;
use std::time::Duration;

use clap::Parser;
use tracing_subscriber::EnvFilter;

use crate::status::{collect_once_report, load_tray_config};

#[derive(Debug, Parser)]
#[command(
    name = "p2p-tray",
    version,
    about = "System tray companion for p2p-remote"
)]
struct Args {
    /// Optional path to agent.toml (reads master_token and local_api_listen).
    #[arg(long)]
    config: Option<PathBuf>,

    /// Local p2p-agent HTTP API base URL.
    #[arg(long)]
    agent_api: Option<String>,

    /// Optional master token override (defaults to agent.toml or P2P_MASTER_TOKEN).
    #[arg(long)]
    token: Option<String>,

    /// Controller Web console base URL (defaults to local agent loopback proxy).
    #[arg(long)]
    console_url: Option<String>,

    /// Query agent status once, print JSON summary, and exit 0.
    #[arg(long)]
    once: bool,
}

fn build_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .expect("failed to construct HTTP client")
}

fn run_once(agent_api: &str, console_url: &str, master_token: Option<&str>) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("failed to construct tokio runtime");
    let client = build_http_client();
    let report = rt.block_on(collect_once_report(
        &client,
        agent_api,
        console_url,
        master_token,
    ));
    let json = serde_json::to_string_pretty(&report).expect("failed to serialize status report");
    println!("{json}");
}

#[cfg(not(windows))]
fn run_watcher_stub(agent_api: &str, console_url: &str, master_token: Option<&str>) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("failed to construct tokio runtime");
    let client = build_http_client();

    tracing::info!(
        agent_api,
        console_url,
        "p2p-tray running in non-Windows CLI status watcher mode"
    );

    rt.block_on(async {
        let mut last_tooltip = String::new();
        loop {
            let report = collect_once_report(&client, agent_api, console_url, master_token).await;
            if report.tooltip != last_tooltip {
                tracing::info!(health = ?report.health, tooltip = %report.tooltip, "status changed");
                last_tooltip = report.tooltip;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                _ = tokio::signal::ctrl_c() => {
                    tracing::info!("shutting down p2p-tray status watcher");
                    break;
                }
            }
        }
    });
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_target(false)
        .init();

    let args = Args::parse();
    if let Ok(exe) = std::env::current_exe() {
        let mut old = exe.as_os_str().to_os_string();
        old.push(".old");
        let _ = std::fs::remove_file(old);
    }
    let cfg = load_tray_config(args.config.as_deref());

    let agent_api = args
        .agent_api
        .or_else(|| {
            cfg.local_api_listen.map(|addr| {
                if addr.starts_with("http://") || addr.starts_with("https://") {
                    addr
                } else {
                    format!("http://{addr}")
                }
            })
        })
        .unwrap_or_else(|| "http://127.0.0.1:18800".to_string());

    let console_url = args.console_url.unwrap_or_else(|| agent_api.clone());

    let master_token = args
        .token
        .or_else(|| std::env::var("P2P_MASTER_TOKEN").ok())
        .or(cfg.master_token)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if args.once {
        run_once(&agent_api, &console_url, master_token.as_deref());
        return;
    }

    #[cfg(windows)]
    {
        if let Err(err) = tray_windows::run_tray(agent_api, console_url, master_token) {
            tracing::error!("tray exited with error: {err}");
            std::process::exit(1);
        }
    }

    #[cfg(not(windows))]
    {
        run_watcher_stub(&agent_api, &console_url, master_token.as_deref());
    }
}
