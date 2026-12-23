//! qemu-uid: the qemu-ui daemon (plan.md §3).

mod api;
mod api_backups;
mod api_disks;
mod api_expert;
mod api_fetch;
mod api_forwards;
mod api_guest_net;
mod api_hardware;
mod api_import;
mod api_limits;
mod api_nics;
mod api_rules;
mod api_snapshots;
mod api_stats;
mod api_storage;
mod api_templates;
mod api_upload;
mod api_vms;
mod audit;
mod auth;
mod consoles;
mod discovery;
mod display;
mod guacd;
mod guard;
mod guest_net;
mod helper_client;
mod hostnet;
mod image_ops;
mod images;
mod jobs;
mod lint_matrix;
mod netswitch;
mod networks;
mod openapi;
mod passt;
mod probe;
mod procs;
mod qga;
mod recording;
mod scan;
mod screens;
mod server_config;
mod shares;
mod spice;
mod store;
mod supervisor;
mod swtpm;
mod tls;
mod usb;
#[cfg(windows)]
mod winservice;

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Parser;
use tracing_subscriber::EnvFilter;

#[derive(Parser, Debug)]
#[command(name = "qemu-uid", version, about = "qemu-ui daemon")]
struct Args {
    /// Address to listen on. Anything beyond loopback needs first-run setup
    /// (the admin account) to be complete.
    #[arg(long, env = "QEMU_UI_LISTEN", default_value = "127.0.0.1:7480")]
    listen: SocketAddr,

    /// Directory for the database, run directories and logs.
    #[arg(long, env = "QEMU_UI_DATA_DIR")]
    data_dir: Option<PathBuf>,

    /// Extra directories to search for QEMU binaries (repeatable).
    #[arg(long = "qemu-dir")]
    qemu_dirs: Vec<PathBuf>,

    /// Directory of the built web UI (web/dist).
    #[arg(long, env = "QEMU_UI_WEB_DIR")]
    web_dir: Option<PathBuf>,

    /// Directory for per-VM sockets. Must be short: unix socket paths are
    /// limited to 108 bytes. Defaults to `<data-dir>/r`.
    #[arg(long, env = "QEMU_UI_RUN_DIR")]
    run_dir: Option<PathBuf>,

    /// The privileged helper's socket (default: the platform's standard path).
    #[arg(long, env = "QEMU_UI_HELPER_SOCKET")]
    helper_socket: Option<PathBuf>,

    /// File holding the helper's shared secret (Windows helpers require it).
    #[arg(long, env = "QEMU_UI_HELPER_SECRET")]
    helper_secret: Option<PathBuf>,

    /// Allow URL downloads from private network ranges (RFC 1918, CGNAT,
    /// IPv6 ULA), e.g. a NAS on the LAN. Loopback and link-local addresses
    /// (including cloud metadata) stay refused.
    #[arg(long, env = "QEMU_UI_ALLOW_PRIVATE_FETCH")]
    allow_private_fetch: bool,

    /// Re-probe every binary at startup even if a cached snapshot exists.
    #[arg(long)]
    rescan: bool,

    /// HTTPS policy: `auto` serves HTTPS beyond loopback and plain HTTP on
    /// loopback; `on` always; `off` only on loopback.
    #[arg(long, env = "QEMU_UI_TLS", value_enum, default_value = "auto")]
    tls: server_config::TlsMode,

    /// Your own certificate chain (PEM, server certificate first) instead
    /// of the generated one. Needs --tls-key.
    #[arg(long, env = "QEMU_UI_TLS_CERT", requires = "tls_key")]
    tls_cert: Option<PathBuf>,

    /// Private key (PEM) for --tls-cert.
    #[arg(long, env = "QEMU_UI_TLS_KEY", requires = "tls_cert")]
    tls_key: Option<PathBuf>,

    /// Windows: start QEMU with a restricted token (no administrator rights,
    /// no privileges). Off by default; see docs/process-survival.md.
    #[arg(long, env = "QEMU_UI_RESTRICTED_QEMU")]
    restricted_qemu: bool,

    /// Run under the Windows service control manager (set by
    /// `qemu-ui service install`; not for interactive use).
    #[arg(long, hide = true)]
    service: bool,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let args = Args::parse();
    if args.service {
        #[cfg(windows)]
        return winservice::run(Box::new(move |stop| {
            tokio::runtime::Runtime::new()?.block_on(serve(args, async {
                let _ = stop.await;
            }))
        }));
        #[cfg(not(windows))]
        bail!("--service is for the Windows service manager; on Linux use the systemd unit");
    }
    tokio::runtime::Runtime::new()?.block_on(serve(args, shutdown_signal()))
}

/// Ctrl-C, and SIGTERM on Unix (what `systemctl stop`/`restart` sends; with
/// `KillMode=process` only the daemon gets it and VMs keep running).
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("installing the SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
    tracing::info!("shutting down; running VMs keep running and are reattached on the next start");
}

async fn serve(
    args: Args,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let data_dir = match args.data_dir {
        Some(d) => d,
        None => dirs::data_local_dir()
            .context("no local data directory")?
            .join("qemu-ui"),
    };
    std::fs::create_dir_all(&data_dir)
        .with_context(|| format!("creating {}", data_dir.display()))?;
    let store = store::Store::open(&data_dir.join("qemu-ui.db"))?;
    audit::init(
        store.clone(),
        qemu_ui_core::security::AuditRetention::default(),
    );
    let lan = !args.listen.ip().is_loopback();
    if lan && store.admin()?.is_none() {
        bail!(
            "refusing to listen on {}: complete first-run setup (create the admin account)              on a loopback address first, e.g. https://127.0.0.1:7480",
            args.listen
        );
    }

    let project_dirs = project_qemu_dirs();
    let scanner = scan::Scanner::new(store.clone(), project_dirs, args.qemu_dirs);
    scanner.start(args.rescan).await;

    let run_dir = args.run_dir.unwrap_or_else(|| data_dir.join("r"));
    let store_for_auth = store.clone();
    let supervisor = supervisor::Supervisor::new(store, scanner.clone(), &data_dir, run_dir)?;
    if args.helper_socket.is_some() || args.helper_secret.is_some() {
        let mut h = helper_client::HelperClient::default_paths();
        if let Some(s) = args.helper_socket {
            h.socket = s;
        }
        if let Some(s) = args.helper_secret {
            h.secret_file = Some(s);
        }
        supervisor.set_helper(h);
    }
    // VMs kept running while the daemon was down: find them again.
    supervisor.enable_restarts();
    supervisor.reattach_all().await;
    // Then start the autostart VMs that are not running (M7-08).
    tokio::spawn(supervisor.clone().autostart_all());
    // Host sleep and log rotation (X-02).
    tokio::spawn(supervisor.clone().housekeeping());
    // Resource samples for sparklines, kept in memory.
    tokio::spawn(supervisor.clone().sample_stats());

    let web_dir = args.web_dir.or_else(|| {
        let d = std::env::current_dir().ok()?.join("web").join("dist");
        d.is_dir().then_some(d)
    });
    api_fetch::set_allow_private(args.allow_private_fetch);
    if args.restricted_qemu {
        if !cfg!(windows) {
            anyhow::bail!("--restricted-qemu is Windows-only");
        }
        procs::set_restricted_qemu(true);
    }
    let token = guard::load_or_create_token(&data_dir)?;
    let use_tls = server_config::want_tls(args.tls, args.listen).map_err(anyhow::Error::msg)?;
    server_config::set(server_config::ServerConfig { tls: use_tls });
    let tls = if use_tls {
        let source = match (args.tls_cert, args.tls_key) {
            (Some(cert), Some(key)) => tls::Source::Provided { cert, key },
            _ => tls::Source::Generated {
                dir: data_dir.join("tls"),
            },
        };
        let t = tls::Tls::new(source, tls::default_names(args.listen))?;
        t.install();
        tls::reload_on_sighup(t.clone());
        Some(t)
    } else {
        None
    };
    let auth = auth::Auth::new(store_for_auth, use_tls, lan);
    let mut app = api::router(
        api::App::with_auth(scanner, supervisor, token, auth),
        web_dir,
    );
    if tls.is_some() {
        app = app.layer(axum::middleware::from_fn(tls::hsts));
    }

    let listener = tokio::net::TcpListener::bind(args.listen)
        .await
        .with_context(|| format!("binding {}", args.listen))?;
    audit::record(
        "daemon",
        "daemon.start",
        "daemon",
        serde_json::json!({ "version": env!("CARGO_PKG_VERSION"), "tls": use_tls }),
    );
    match tls {
        Some(t) => {
            tracing::info!("listening on https://{}", args.listen);
            tls::serve(listener, app, t, shutdown).await?;
        }
        None => {
            tracing::info!("listening on http://{}", args.listen);
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .with_graceful_shutdown(shutdown)
            .await?;
        }
    }
    crate::guacd::stop_servers().await;
    Ok(())
}

/// Project-local QEMU: `$QEMU_UI_QEMU_DIR` (set by scripts/env.sh) and
/// `./.tools/qemu` relative to the working directory.
fn project_qemu_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(d) = std::env::var_os("QEMU_UI_QEMU_DIR") {
        v.push(PathBuf::from(d));
    }
    if let Ok(cwd) = std::env::current_dir() {
        let d = cwd.join(".tools").join("qemu");
        if d.is_dir() {
            v.push(d);
        }
    }
    v
}
