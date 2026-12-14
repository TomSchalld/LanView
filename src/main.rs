mod audio;
mod auth;
mod capture;
mod clipboard;
mod config;
mod encode;
mod input;
mod protocol;
mod server;
mod tls;
mod tray;

use std::{net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};

use clap::Parser;
use directories::ProjectDirs;

#[derive(Parser)]
#[command(version, about = "Remote-control this Mac from a browser on your LAN")]
struct Args {
    /// Address to listen on.
    #[arg(long)]
    bind: Option<SocketAddr>,
    /// Listen port; overrides the port in --bind (e.g. 443 if a firewall only allows that).
    #[arg(long, short)]
    port: Option<u16>,
    /// Run without the menu-bar UI (log to the terminal, stop with Ctrl-C).
    #[arg(long)]
    headless: bool,
    /// TLS certificate chain (PEM). Use with --key to skip the local CA.
    #[arg(long, requires = "key")]
    cert: Option<PathBuf>,
    /// TLS private key (PEM).
    #[arg(long, requires = "cert")]
    key: Option<PathBuf>,
    /// Extra DNS names / IPs to put in the local-CA server certificate.
    #[arg(long = "san")]
    sans: Vec<String>,
    /// Seconds a pairing PIN stays valid.
    #[arg(long, long)]
    pin_ttl: Option<u64>,

    /// Seconds a session token stays valid after the viewer last disconnected (reconnect window).
    #[arg(long, long)]
    token_ttl: Option<u64>,
    /// Where to keep the local CA. Defaults to ~/Library/Application Support/macviewer.
    #[arg(long)]
    data_dir: Option<PathBuf>,
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let args = Args::parse();

    let dir = match args.data_dir.clone() {
        Some(d) => d,
        None => ProjectDirs::from("", "", "macviewer")
            .ok_or_else(|| anyhow::anyhow!("no home directory"))?
            .data_dir()
            .to_path_buf(),
    };
    let cfg = config::Config::load(&dir)?;

    // Port precedence: --port > --bind > config.json > 8443.
    let mut bind = args.bind.unwrap_or_else(|| SocketAddr::from(([0, 0, 0, 0], 8443)));
    if args.bind.is_none() {
        if let Some(p) = cfg.port {
            bind.set_port(p);
        }
    }
    if let Some(p) = args.port {
        bind.set_port(p);
    }
    let pin_ttl = args.pin_ttl.or(cfg.pin_ttl).unwrap_or(300);
    let token_ttl = args.token_ttl.or(cfg.token_ttl).unwrap_or(1800);

    let imported = matches!((&args.cert, &args.key), (Some(_), Some(_)));
    let tls = match (&args.cert, &args.key) {
        (Some(c), Some(k)) => tls::load_imported(c, k)?,
        _ => tls::local_ca(&dir, &args.sans)?,
    };
    if tls.ca_pem.is_some() {
        println!("Local CA: trust it once on the viewer via https://<host>:{}/ca.pem", bind.port());
    }

    let auth = Arc::new(auth::Auth::new(Duration::from_secs(pin_ttl)).with_token_ttl(Duration::from_secs(token_ttl)));
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;

    if args.headless {
        let (pin, _) = auth.current_pin();
        println!("Pairing PIN: {pin}  (valid {pin_ttl}s, single use)");
        return rt.block_on(async {
            tokio::select! {
                r = server::run(bind, tls, auth) => r,
                _ = tokio::signal::ctrl_c() => Ok(()),
            }
        });
    }

    // Menu-bar mode: tao needs the main thread, so the server runs on a background thread.
    let status: tray::ServerStatus = Default::default();
    let (st, a) = (status.clone(), auth.clone());
    std::thread::spawn(move || {
        let r = rt.block_on(server::run(bind, tls, a));
        let msg = match r {
            Ok(()) => "stopped".to_string(),
            Err(e) => format!("{e:#}"),
        };
        tracing::error!("server stopped: {msg}");
        *st.lock().unwrap() = Some(msg);
    });
    // The data dir only holds the CA when we generated it.
    tray::run(auth, bind.port(), (!imported).then_some(dir), status)
}
