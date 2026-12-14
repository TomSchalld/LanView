mod acme;
mod audio;
mod auth;
mod capture;
mod clipboard;
mod config;
mod desec;
mod dns;
mod encode;
mod i18n;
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
    /// Where to keep the local CA. Defaults to ~/Library/Application Support/lanview.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// EXPERIMENTAL: get a publicly trusted certificate for this domain via ACME DNS-01
    /// (Let's Encrypt). The domain must resolve to this Mac's LAN IP (set once in your DNS).
    #[arg(long)]
    acme_domain: Option<String>,
    /// Contact e-mail for the ACME account (expiry notices). Using ACME means you accept the CA's terms of service.
    #[arg(long)]
    acme_email: Option<String>,
    /// DNS provider that hosts the domain. Only `desec` is supported so far.
    #[arg(long)]
    acme_dns: Option<String>,
    /// Max seconds to wait for the challenge TXT record to propagate before validation (default 600).
    #[arg(long)]
    acme_propagation_wait: Option<u64>,
    /// ACME directory URL (default: Let's Encrypt production). Use the staging URL to test without rate limits.
    #[arg(long)]
    acme_directory: Option<String>,
    /// Read a deSEC API token from stdin and store it in the macOS Keychain, then exit.
    /// (Alternatively set LANVIEW_DESEC_TOKEN in the environment.)
    #[arg(long)]
    desec_save_token: bool,
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let args = Args::parse();

    if args.desec_save_token {
        let mut tok = String::new();
        std::io::stdin().read_line(&mut tok)?;
        let tok = tok.trim();
        anyhow::ensure!(!tok.is_empty(), "no token on stdin");
        desec::save_token(tok)?;
        println!("deSEC token saved to the macOS Keychain.");
        return Ok(());
    }

    let dir = match args.data_dir.clone() {
        Some(d) => d,
        None => ProjectDirs::from("", "", "lanview")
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

    let ctl = server::Controller::new(rt.handle().clone(), bind, tls, auth.clone())?;

    if let Some(domain) = args.acme_domain.clone().or(cfg.acme_domain.clone()) {
        let provider = args.acme_dns.clone().or(cfg.acme_dns.clone()).unwrap_or_else(|| "desec".into());
        anyhow::ensure!(provider == "desec", "unsupported --acme-dns '{provider}' (only 'desec' so far)");
        let token = desec::load_token()?;
        let dns: Arc<dyn dns::DnsProvider> = Arc::new(desec::Desec::new(token)?);
        let c = acme::AcmeConfig {
            domain,
            email: args.acme_email.clone().or(cfg.acme_email.clone()),
            directory: args.acme_directory.clone().or(cfg.acme_directory.clone()).unwrap_or_else(acme::PRODUCTION),
            propagation_wait: Duration::from_secs(args.acme_propagation_wait.or(cfg.acme_propagation_wait).unwrap_or(600)),
            dir: dir.clone(),
        };
        tracing::warn!("ACME certificates are EXPERIMENTAL");
        acme::spawn(rt.handle(), c, dns, ctl.clone());
    }

    if args.headless {
        let (pin, _) = auth.current_pin();
        println!("Pairing PIN: {pin}  (valid {pin_ttl}s, single use)");
        ctl.resume()?;
        return rt.block_on(async {
            tokio::signal::ctrl_c().await?;
            Ok(())
        });
    }

    // Menu-bar mode: tao needs the main thread; the runtime's worker threads serve connections.
    // A failed first bind is shown in the menu rather than aborting.
    if let Err(e) = ctl.resume() {
        tracing::error!("{e:#}");
    }
    // The port is fixed by the command line when --port/--bind was given.
    let port_locked = args.port.is_some() || args.bind.is_some();
    // The data dir only holds the CA when we generated it.
    tray::run(auth, ctl, dir, !imported, port_locked, rt)
}
