//! Minimal deSEC.io REST client (https://desec.io/api/v1/), just enough for ACME TXT records.
//! The API token is never logged; `Debug` is deliberately not derived.

use anyhow::{Context, bail};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{Method, Request};
use hyper_rustls::HttpsConnector;
use hyper_util::{client::legacy::{Client, connect::HttpConnector}, rt::TokioExecutor};

use crate::dns::{BoxFut, DnsProvider};

const BASE: &str = "https://desec.io/api/v1";
const KEYCHAIN_SERVICE: &str = "de.osnadigit.lanview";
const KEYCHAIN_ACCOUNT: &str = "desec-token";

pub struct Desec {
    token: String,
    client: Client<HttpsConnector<HttpConnector>, Full<Bytes>>,
}

/// Token lookup: `LANVIEW_DESEC_TOKEN`, then the macOS Keychain.
pub fn load_token() -> anyhow::Result<String> {
    if let Ok(t) = std::env::var("LANVIEW_DESEC_TOKEN") {
        let t = t.trim().to_owned();
        if !t.is_empty() {
            return Ok(t);
        }
    }
    let raw = security_framework::passwords::get_generic_password(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT)
        .map_err(|_| anyhow::anyhow!("no deSEC token: set LANVIEW_DESEC_TOKEN or run `lanview --desec-save-token`"))?;
    Ok(String::from_utf8(raw).context("stored token is not text")?.trim().to_owned())
}

/// Store the token (read from stdin by the caller) in the Keychain.
pub fn save_token(token: &str) -> anyhow::Result<()> {
    security_framework::passwords::set_generic_password(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT, token.trim().as_bytes())
        .map_err(|e| anyhow::anyhow!("keychain: {e}"))
}

/// Split a fully qualified name into (subname, zone) given the zone.
pub fn subname(fqdn: &str, zone: &str) -> Option<String> {
    let f = fqdn.trim_end_matches('.');
    if f == zone {
        return Some(String::new());
    }
    f.strip_suffix(zone)?.strip_suffix('.').map(str::to_owned)
}

/// Body for the bulk rrsets PATCH; an empty `value` deletes the record set.
pub fn rrset_body(sub: &str, value: Option<&str>) -> String {
    let records: Vec<String> = value.map(|v| format!("\"{v}\"")).into_iter().collect();
    serde_json::json!([{ "subname": sub, "type": "TXT", "ttl": 3600, "records": records }]).to_string()
}

impl Desec {
    pub fn new(token: String) -> anyhow::Result<Self> {
        let https = hyper_rustls::HttpsConnectorBuilder::new()
            .with_platform_verifier()
            .https_only()
            .enable_http1()
            .build();
        Ok(Self { token, client: Client::builder(TokioExecutor::new()).build(https) })
    }

    async fn call(&self, method: Method, path: &str, body: Option<String>) -> anyhow::Result<(u16, Vec<u8>)> {
        let req = Request::builder()
            .method(method)
            .uri(format!("{BASE}{path}"))
            .header("Authorization", format!("Token {}", self.token))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .body(Full::new(Bytes::from(body.unwrap_or_default())))?;
        let resp = self.client.request(req).await.context("contacting desec.io")?;
        let status = resp.status().as_u16();
        let bytes = resp.into_body().collect().await?.to_bytes();
        Ok((status, bytes.to_vec()))
    }

    /// The deSEC zone that contains `fqdn` (the longest zone owned by this account).
    async fn zone_of(&self, fqdn: &str) -> anyhow::Result<String> {
        let (st, body) = self.call(Method::GET, &format!("/domains/?owns_qname={}", fqdn.trim_end_matches('.')), None).await?;
        if st == 401 || st == 403 {
            bail!("deSEC rejected the API token (HTTP {st})");
        }
        if st != 200 {
            bail!("deSEC zone lookup failed (HTTP {st})");
        }
        let v: serde_json::Value = serde_json::from_slice(&body)?;
        v.as_array()
            .and_then(|a| a.first())
            .and_then(|d| d["name"].as_str())
            .map(str::to_owned)
            .ok_or_else(|| anyhow::anyhow!("no deSEC zone in this account covers {fqdn}"))
    }

    async fn patch(&self, name: &str, value: Option<&str>) -> anyhow::Result<()> {
        let zone = self.zone_of(name).await?;
        let sub = subname(name, &zone).context("name is outside the zone")?;
        let (st, body) = self.call(Method::PATCH, &format!("/domains/{zone}/rrsets/"), Some(rrset_body(&sub, value))).await?;
        if !(200..300).contains(&st) {
            bail!("deSEC record update failed (HTTP {st}): {}", String::from_utf8_lossy(&body).chars().take(300).collect::<String>());
        }
        Ok(())
    }
}

impl DnsProvider for Desec {
    fn set_txt<'a>(&'a self, name: &'a str, value: &'a str) -> BoxFut<'a, ()> {
        Box::pin(self.patch(name, Some(value)))
    }
    fn delete_txt<'a>(&'a self, name: &'a str) -> BoxFut<'a, ()> {
        Box::pin(self.patch(name, None))
    }
    fn nameservers(&self) -> Vec<String> {
        vec!["ns1.desec.io".into(), "ns2.desec.org".into()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_subname() {
        assert_eq!(subname("_acme-challenge.pc.example.org", "example.org").as_deref(), Some("_acme-challenge.pc"));
        assert_eq!(subname("example.org.", "example.org").as_deref(), Some(""));
        assert_eq!(subname("evilexample.org", "example.org"), None);
    }

    #[test]
    fn bodies() {
        assert_eq!(rrset_body("a", Some("x")), r#"[{"records":["\"x\""],"subname":"a","ttl":3600,"type":"TXT"}]"#);
        assert!(rrset_body("a", None).contains(r#""records":[]"#));
    }
}
