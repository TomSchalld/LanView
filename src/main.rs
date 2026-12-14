mod audio;
mod auth;
mod capture;
mod clipboard;
mod encode;
mod input;
mod protocol;
mod server;
mod tls;

use std::{net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};

use clap::Parser;
use directories::ProjectDirs;

#[derive(Parser)]
#[command(version, about = "Remote-control this Mac from a browser on your LAN")]
struct Args {
    /// Address to listen on.
    #[arg(long, default_value = "0.0.0.0:8443")]
    bind: SocketAddr,
    /// Listen port; overrides the port in --bind (e.g. 443 if a firewall only allows that).
    #[arg(long, short)]
    port: Option<u16>,
    /// Run without the menu-bar UI (currently the only mode).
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
    #[arg(long, default_value_t = 300)]
    pin_ttl: u64,

    /// Seconds a session token stays valid after the viewer last disconnected (reconnect window).
    #[arg(long, default_value_t = 1800)]
    token_ttl: u64,
    /// Where to keep the local CA. Defaults to ~/Library/Application Support/macviewer.
    #[arg(long)]
    data_dir: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let mut args = Args::parse();
    if let Some(p) = args.port {
        args.bind.set_port(p);
    }

    let tls = match (&args.cert, &args.key) {
        (Some(c), Some(k)) => tls::load_imported(c, k)?,
        _ => {
            let dir = match args.data_dir {
                Some(d) => d,
                None => ProjectDirs::from("", "", "macviewer")
                    .ok_or_else(|| anyhow::anyhow!("no home directory"))?
                    .data_dir()
                    .to_path_buf(),
            };
            tls::local_ca(&dir, &args.sans)?
        }
    };
    if tls.ca_pem.is_some() {
        println!("Local CA: trust it once on the viewer Mac via https://<host>:{}/ca.pem", args.bind.port());
    }

    let auth = Arc::new(auth::Auth::new(Duration::from_secs(args.pin_ttl)).with_token_ttl(Duration::from_secs(args.token_ttl)));
    let (pin, _) = auth.current_pin();
    println!("Pairing PIN: {pin}  (valid {}s, single use)", args.pin_ttl);

    tokio::select! {
        r = server::run(args.bind, tls, auth) => r,
        _ = tokio::signal::ctrl_c() => Ok(()),
    }
}
