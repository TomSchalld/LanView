//! EXPERIMENTAL: certificates from an ACME CA (Let's Encrypt by default) using the DNS-01 challenge.
//!
//! The server starts at once with the local-CA certificate; when the ACME certificate is ready it is
//! swapped in without dropping the listener. Renewal runs in the background.

use std::{path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, bail};
use instant_acme::{Account, AccountCredentials, AuthorizationStatus, ChallengeType, Identifier, LetsEncrypt, NewAccount, NewOrder, OrderStatus, RetryPolicy};

use crate::{dns::{self, DnsProvider}, server::Controller};

#[derive(Clone)]
pub struct AcmeConfig {
    pub domain: String,
    pub email: Option<String>,
    pub directory: String,
    /// Longest time to wait for the TXT record to propagate before asking the CA to validate.
    pub propagation_wait: Duration,
    pub dir: PathBuf,
}

pub const PRODUCTION: fn() -> String = || LetsEncrypt::Production.url().to_owned();

const RENEW_BEFORE_SECS: i64 = 30 * 86400;
const CHECK_EVERY: Duration = Duration::from_secs(12 * 3600);
const BACKOFF_START: Duration = Duration::from_secs(3600);
const BACKOFF_MAX: Duration = Duration::from_secs(24 * 3600);

fn cert_path(c: &AcmeConfig) -> PathBuf { c.dir.join("acme-cert.pem") }
fn key_path(c: &AcmeConfig) -> PathBuf { c.dir.join("acme-key.pem") }

/// Seconds until the first certificate in `pem` expires (negative if already expired).
pub fn seconds_left(pem: &str) -> anyhow::Result<i64> {
    let (_, p) = x509_parser::pem::parse_x509_pem(pem.as_bytes()).context("reading certificate PEM")?;
    let cert = p.parse_x509().context("parsing certificate")?;
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    Ok(cert.validity().not_after.timestamp() - now)
}

/// Account file name depends on the directory host so staging and production accounts never mix.
fn account_path(c: &AcmeConfig) -> PathBuf {
    let host: String = c.directory.split('/').nth(2).unwrap_or("custom").chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' }).collect();
    c.dir.join(format!("acme-account-{host}.json"))
}

async fn account(c: &AcmeConfig) -> anyhow::Result<Account> {
    let path = account_path(c);
    if let Ok(s) = std::fs::read_to_string(&path) {
        let creds: AccountCredentials = serde_json::from_str(&s).with_context(|| format!("parsing {}", path.display()))?;
        return Ok(Account::builder()?.from_credentials(creds).await?);
    }
    let contact: Vec<String> = c.email.iter().map(|e| format!("mailto:{e}")).collect();
    let contact_refs: Vec<&str> = contact.iter().map(String::as_str).collect();
    let (acc, creds) = Account::builder()?
        .create(&NewAccount { contact: &contact_refs, terms_of_service_agreed: true, only_return_existing: false }, c.directory.clone(), None)
        .await?;
    crate::tls::write_private(&path, serde_json::to_string(&creds)?.as_bytes())?;
    Ok(acc)
}

/// Run one full issuance. Returns (certificate chain PEM, private key PEM).
pub async fn issue(c: &AcmeConfig, dns: &dyn DnsProvider) -> anyhow::Result<(String, String)> {
    tracing::info!("ACME: requesting a certificate for {}", c.domain);
    let acc = account(c).await?;
    let mut order = acc.new_order(&NewOrder::new(&[Identifier::Dns(c.domain.clone())])).await?;
    let mut created: Vec<String> = Vec::new();
    let result = async {
        let mut authzs = order.authorizations();
        while let Some(a) = authzs.next().await {
            let mut authz = a?;
            match authz.status {
                AuthorizationStatus::Valid => continue,
                AuthorizationStatus::Pending => {}
                s => bail!("unexpected authorization status {s:?}"),
            }
            let mut ch = authz.challenge(ChallengeType::Dns01).context("CA offered no dns-01 challenge")?;
            let name = format!("_acme-challenge.{}", ch.identifier());
            let value = ch.key_authorization().dns_value();
            dns.set_txt(&name, &value).await.context("publishing the challenge record")?;
            created.push(name.clone());
            wait_for_propagation(dns, &name, &value, c.propagation_wait).await;
            ch.set_ready().await?;
        }
        drop(authzs);
        let policy = RetryPolicy::new().timeout(Duration::from_secs(180));
        let st = order.poll_ready(&policy).await?;
        if st != OrderStatus::Ready {
            bail!("order ended in state {st:?} (the CA could not validate the DNS record)");
        }
        let key = rcgen::KeyPair::generate()?;
        let csr = rcgen::CertificateParams::new(vec![c.domain.clone()])?.serialize_request(&key)?;
        order.finalize_csr(csr.der()).await?;
        let chain = order.poll_certificate(&policy).await?;
        Ok::<_, anyhow::Error>((chain, key.serialize_pem()))
    }
    .await;
    for name in created {
        if let Err(e) = dns.delete_txt(&name).await {
            tracing::warn!("ACME: could not remove {name}: {e:#}");
        }
    }
    result
}

async fn wait_for_propagation(dns: &dyn DnsProvider, name: &str, value: &str, max: Duration) {
    let ns = dns.nameservers();
    let deadline = tokio::time::Instant::now() + max;
    tracing::info!("ACME: waiting up to {}s for the TXT record to propagate", max.as_secs());
    loop {
        if !ns.is_empty() {
            let mut all = true;
            for h in &ns {
                all &= dns::txt_visible(h, name, value).await;
            }
            if all {
                tracing::info!("ACME: record visible on all nameservers, validating now");
                tokio::time::sleep(Duration::from_secs(5)).await; // small margin for the CA's resolvers
                return;
            }
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            tracing::info!("ACME: propagation wait over, validating");
            return;
        }
        tokio::time::sleep(Duration::from_secs(10).min(deadline - now)).await;
    }
}

fn load_stored(c: &AcmeConfig) -> Option<(String, String)> {
    let cert = std::fs::read_to_string(cert_path(c)).ok()?;
    let key = std::fs::read_to_string(key_path(c)).ok()?;
    Some((cert, key))
}

fn store(c: &AcmeConfig, cert: &str, key: &str) -> anyhow::Result<()> {
    crate::tls::write_private(&key_path(c), key.as_bytes())?;
    crate::tls::write_private(&cert_path(c), cert.as_bytes())
}

/// Background task: use a stored certificate if still good, otherwise issue; renew before expiry.
pub fn spawn(rt: &tokio::runtime::Handle, c: AcmeConfig, dns: Arc<dyn DnsProvider>, ctl: Arc<Controller>) {
    rt.spawn(async move {
        let mut backoff = BACKOFF_START;
        loop {
            let left = load_stored(&c).and_then(|(cert, _)| seconds_left(&cert).ok());
            let wait = match left {
                Some(l) if l > RENEW_BEFORE_SECS => {
                    if let Some((cert, key)) = load_stored(&c) {
                        if let Err(e) = ctl.reload_tls(cert, key).await {
                            tracing::warn!("ACME: stored certificate unusable: {e:#}");
                        } else {
                            tracing::info!("ACME: serving certificate for {} ({} days left)", c.domain, l / 86400);
                        }
                    }
                    backoff = BACKOFF_START;
                    CHECK_EVERY
                }
                _ => match issue(&c, dns.as_ref()).await {
                    Ok((cert, key)) => {
                        if let Err(e) = store(&c, &cert, &key) {
                            tracing::warn!("ACME: could not save the certificate: {e:#}");
                        }
                        match ctl.reload_tls(cert, key).await {
                            Ok(()) => tracing::info!("ACME: certificate for {} installed", c.domain),
                            Err(e) => tracing::error!("ACME: issued certificate rejected: {e:#}"),
                        }
                        backoff = BACKOFF_START;
                        CHECK_EVERY
                    }
                    Err(e) => {
                        tracing::error!("ACME: {e:#}; retrying in {} min (keeping the current certificate)", backoff.as_secs() / 60);
                        let w = backoff;
                        backoff = (backoff * 2).min(BACKOFF_MAX); // stay far below CA rate limits
                        w
                    }
                },
            };
            tokio::time::sleep(wait).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_of_fresh_cert() {
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec!["a.example.org".into()]).unwrap().self_signed(&key).unwrap();
        let left = seconds_left(&cert.pem()).unwrap();
        assert!(left > 300 * 86400, "{left}"); // rcgen default validity is long
        assert!(seconds_left("garbage").is_err());
    }
}
