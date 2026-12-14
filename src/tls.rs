//! TLS material: a local CA (default) or user-imported PEM files.
//!
//! The local CA is constrained with X.509 NameConstraints so that, even if its
//! key leaks and the user has trusted it system-wide, it can only mint certs
//! for `.local`, `localhost` and private IP ranges, never for public sites.

use std::{
    fs,
    io::Write,
    net::{IpAddr, UdpSocket},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};

use anyhow::{Context, Result};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType,
    ExtendedKeyUsagePurpose, GeneralSubtree, IsCa, Issuer, KeyPair, KeyUsagePurpose, NameConstraints,
    SanType,
};

/// PEM material ready to hand to rustls.
#[derive(Clone)]
pub struct TlsMaterial {
    pub cert_pem: Vec<u8>,
    pub key_pem: Vec<u8>,
    /// Public CA cert (PEM), offered for download so the viewer Mac can trust it.
    pub ca_pem: Option<String>,
}

pub fn load_imported(cert: &Path, key: &Path) -> Result<TlsMaterial> {
    Ok(TlsMaterial {
        cert_pem: fs::read(cert).with_context(|| format!("reading {}", cert.display()))?,
        key_pem: fs::read(key).with_context(|| format!("reading {}", key.display()))?,
        ca_pem: None,
    })
}

pub fn local_ca(dir: &Path, extra_sans: &[String]) -> Result<TlsMaterial> {
    fs::create_dir_all(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    let ca_cert_path = dir.join("ca.pem");
    let ca_key_path = dir.join("ca-key.pem");

    let issuer = if ca_cert_path.exists() && ca_key_path.exists() {
        let key = KeyPair::from_pem(&fs::read_to_string(&ca_key_path)?)?;
        Issuer::from_ca_cert_pem(&fs::read_to_string(&ca_cert_path)?, key)
            .context("loading existing CA (delete the files in the data dir to regenerate)")?
    } else {
        let mut p = CertificateParams::default();
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, "LanView local CA");
        p.distinguished_name = dn;
        p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        p.name_constraints = Some(NameConstraints {
            permitted_subtrees: vec![
                GeneralSubtree::DnsName("local".into()),
                GeneralSubtree::DnsName("localhost".into()),
                GeneralSubtree::IpAddress(cidr([10, 0, 0, 0], 8)),
                GeneralSubtree::IpAddress(cidr([172, 16, 0, 0], 12)),
                GeneralSubtree::IpAddress(cidr([192, 168, 0, 0], 16)),
                GeneralSubtree::IpAddress(cidr([127, 0, 0, 0], 8)),
                GeneralSubtree::IpAddress(cidr([169, 254, 0, 0], 16)),
            ],
            excluded_subtrees: vec![],
        });
        // ~5 years; the CA only ever signs LAN names.
        let now = time::OffsetDateTime::now_utc();
        p.not_before = now - time::Duration::days(1);
        p.not_after = now + time::Duration::days(365 * 5);
        let key = KeyPair::generate()?;
        let cert = p.self_signed(&key)?;
        write_private(&ca_key_path, key.serialize_pem().as_bytes())?;
        fs::write(&ca_cert_path, cert.pem())?;
        tracing::info!("generated new local CA in {}", dir.display());
        Issuer::new(p, key)
    };

    let mut sans = vec!["localhost".to_string(), "127.0.0.1".to_string()];
    if let Some(h) = local_hostname() {
        sans.push(format!("{h}.local"));
    }
    if let Some(ip) = primary_lan_ip() {
        sans.push(ip.to_string());
    }
    sans.extend(extra_sans.iter().cloned());
    sans.sort();
    sans.dedup();

    let mut params = CertificateParams::new(Vec::<String>::new())?;
    params.subject_alt_names = sans
        .iter()
        .map(|s| match s.parse::<IpAddr>() {
            Ok(ip) => Ok(SanType::IpAddress(ip)),
            Err(_) => Ok(SanType::DnsName(s.clone().try_into()?)),
        })
        .collect::<Result<_, rcgen::Error>>()?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "LanView host");
    params.distinguished_name = dn;
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    // Apple rejects server certs valid for more than 398 days.
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::days(1);
    params.not_after = now + time::Duration::days(397);
    let key = KeyPair::generate()?;
    let cert = params.signed_by(&key, &issuer)?;
    tracing::info!("server cert SANs: {}", sans.join(", "));

    Ok(TlsMaterial {
        cert_pem: cert.pem().into_bytes(),
        key_pem: key.serialize_pem().into_bytes(),
        ca_pem: Some(fs::read_to_string(&ca_cert_path)?),
    })
}

fn cidr(ip: [u8; 4], prefix: u8) -> rcgen::CidrSubnet {
    rcgen::CidrSubnet::from_v4_prefix(ip, prefix)
}

pub fn write_private(path: &std::path::Path, data: &[u8]) -> Result<()> {
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(data)?;
    Ok(())
}

fn local_hostname() -> Option<String> {
    let out = std::process::Command::new("scutil")
        .args(["--get", "LocalHostName"])
        .output()
        .ok()?;
    let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// The IP of the interface used for the default route. Connecting a UDP socket
/// sends no packets; it only makes the OS pick a source address.
pub fn primary_lan_ip() -> Option<IpAddr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    Some(s.local_addr().ok()?.ip())
}
