//! DNS provider abstraction for ACME DNS-01. deSEC is the first implementation; others plug in here.

use std::{future::Future, pin::Pin};

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send + 'a>>;

pub trait DnsProvider: Send + Sync {
    /// Create or replace the TXT record `name` (a full name such as `_acme-challenge.pc.example.org`).
    fn set_txt<'a>(&'a self, name: &'a str, value: &'a str) -> BoxFut<'a, ()>;
    /// Remove the TXT record `name`. Removing a record that does not exist is not an error.
    fn delete_txt<'a>(&'a self, name: &'a str) -> BoxFut<'a, ()>;
    /// Authoritative nameserver host names to poll for the record before asking the CA to validate.
    /// Empty means "unknown": the caller just waits the full propagation time.
    fn nameservers(&self) -> Vec<String> {
        Vec::new()
    }
}

// ---- minimal DNS TXT query over UDP, used to see the record appear on the authoritative servers ----

/// Build a DNS query packet for TXT `name`.
pub fn build_txt_query(id: u16, name: &str) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0]); // flags: no recursion; QDCOUNT 1
    for label in name.trim_end_matches('.').split('.') {
        p.push(label.len() as u8);
        p.extend_from_slice(label.as_bytes());
    }
    p.push(0);
    p.extend_from_slice(&[0x00, 0x10, 0x00, 0x01]); // TXT, IN
    p
}

/// True if `resp` is a successful answer to query `id` whose bytes contain `value`.
/// (TXT data is stored uncompressed in the answer, so a byte search is enough here.)
pub fn response_has_txt(resp: &[u8], id: u16, value: &str) -> bool {
    resp.len() >= 12
        && resp[0..2] == id.to_be_bytes()
        && resp[2] & 0x80 != 0 // is a response
        && resp[3] & 0x0f == 0 // NOERROR
        && u16::from_be_bytes([resp[6], resp[7]]) > 0 // at least one answer
        && resp.windows(value.len()).any(|w| w == value.as_bytes())
}

/// Ask one nameserver directly whether TXT `name` currently has `value`.
pub async fn txt_visible(ns_host: &str, name: &str, value: &str) -> bool {
    use tokio::net::{UdpSocket, lookup_host};
    let Ok(mut addrs) = lookup_host((ns_host, 53)).await else { return false };
    let Some(addr) = addrs.next() else { return false };
    let Ok(sock) = UdpSocket::bind(if addr.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).await else { return false };
    let id: u16 = rand::random();
    if sock.send_to(&build_txt_query(id, name), addr).await.is_err() {
        return false;
    }
    let mut buf = [0u8; 4096];
    match tokio::time::timeout(std::time::Duration::from_secs(3), sock.recv_from(&mut buf)).await {
        Ok(Ok((n, from))) if from == addr => response_has_txt(&buf[..n], id, value),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_layout() {
        let q = build_txt_query(0x1234, "_acme-challenge.a.example.org.");
        assert_eq!(&q[0..2], &[0x12, 0x34]);
        assert_eq!(q[12], 15); // "_acme-challenge"
        assert_eq!(&q[q.len() - 4..], &[0, 16, 0, 1]);
        assert_eq!(*q.get(q.len() - 5).unwrap(), 0);
    }

    #[test]
    fn response_matching() {
        let mut r = vec![0x12, 0x34, 0x84, 0x00, 0, 1, 0, 1, 0, 0, 0, 0];
        r.extend_from_slice(b"\x2bABCDEF");
        assert!(response_has_txt(&r, 0x1234, "ABCDEF"));
        assert!(!response_has_txt(&r, 0x1234, "XYZ"));
        assert!(!response_has_txt(&r, 0x9999, "ABCDEF")); // wrong id
        r[3] = 0x03; // NXDOMAIN
        assert!(!response_has_txt(&r, 0x1234, "ABCDEF"));
    }
}
