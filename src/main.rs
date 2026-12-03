mod api;
mod cache;
mod config;
mod ffi;
mod gallery;
mod html;
mod lists;
mod media;
mod scanner;
mod server;

use std::sync::Arc;

use anyhow::{Context, Result};
use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::EnvFilter;

use crate::cache::ByteLruCache;
use crate::config::{parse_cli_args, print_usage, AppConfig, CliAction};
use crate::lists::{spawn_flusher, ListStore, FLUSH_INTERVAL};
use crate::media::MediaProcessor;
use crate::scanner::{detect_ffmpeg, scan_directory_once};
use crate::server::{build_router, LocationState};

#[tokio::main]
async fn main() -> Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .compact()
        .init();

    let config_path = match parse_cli_args(std::env::args())? {
        CliAction::Help => {
            print_usage();
            return Ok(());
        }
        CliAction::Version => {
            println!("rust-photo-server {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        CliAction::Run { config_path } => config_path,
    };

    let cfg = AppConfig::from_file(&config_path)?;
    ffi::ensure_heif_initialized();
    let video_enabled = detect_ffmpeg();

    let cache = Arc::new(ByteLruCache::new(cfg.memcache_bytes));
    let media = Arc::new(MediaProcessor::new(Arc::clone(&cache)));

    let mut location_states = Vec::with_capacity(cfg.locations.len());
    // One registry of `LIST-*.txt` lists per gallery location; each one is flushed back
    // to disk by its own background task below.
    let mut list_stores: Vec<Arc<ListStore>> = Vec::with_capacity(cfg.locations.len());
    for loc in cfg.locations {
        let files = scan_directory_once(&loc.url_prefix, &loc.dir_path, video_enabled)?;
        let lists = Arc::new(ListStore::load(&loc.dir_path, &loc.url_prefix));
        list_stores.push(Arc::clone(&lists));
        location_states.push(Arc::new(LocationState {
            config: loc,
            files,
            media: Arc::clone(&media),
            lists,
        }));
    }

    // Background flushers: every 5 seconds only the lists modified during the previous
    // interval are rewritten into their `LIST-*.txt` files.
    for store in &list_stores {
        spawn_flusher(Arc::clone(store), FLUSH_INTERVAL);
    }
    info!(
        interval_secs = FLUSH_INTERVAL.as_secs(),
        "List flusher started (modified LIST-*.txt files are written back every 5 s)"
    );

    let app = build_router(location_states, Arc::clone(&media));

    let listener = TcpListener::bind(cfg.listen_addr)
        .await
        .with_context(|| format!("Failed to bind HTTP listener on {}", cfg.listen_addr))?;

    info!(
        listen = %cfg.listen_addr,
        memcache_mb = format!("{:.1}", cfg.memcache_bytes as f64 / (1024.0 * 1024.0)),
        video_first_frame = video_enabled,
        "rust-photo-server started and ready to accept HTTP connections"
    );

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("HTTP server terminated with error")?;

    info!("rust-photo-server shut down cleanly");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sigterm) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sigterm.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
