//! Optional JSON config file (`<data dir>/config.json`). CLI flags override it.
//!
//! ```json
//! { "port": 8443, "pin_ttl": 300, "token_ttl": 1800 }
//! ```

use std::path::Path;

use anyhow::Context;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Default, Debug)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pin_ttl: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_ttl: Option<u64>,
    /// EXPERIMENTAL: ACME certificate settings (the API token is never stored here).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acme_domain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acme_email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acme_dns: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acme_propagation_wait: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acme_directory: Option<String>,
}

impl Config {
    /// A missing file is fine (defaults); a malformed one is an error naming the file.
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        let path = dir.join("config.json");
        match std::fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str(&s).with_context(|| format!("parsing {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }
}

impl Config {
    /// Store the port in config.json, keeping the other settings.
    pub fn save_port(dir: &Path, port: u16) -> anyhow::Result<()> {
        let mut cfg = Self::load(dir)?;
        cfg.port = Some(port);
        std::fs::create_dir_all(dir)?;
        let path = dir.join("config.json");
        std::fs::write(&path, serde_json::to_string_pretty(&cfg)? + "\n").with_context(|| format!("writing {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_rejects_unknown_keys() {
        let c: Config = serde_json::from_str(r#"{"port":443}"#).unwrap();
        assert_eq!(c.port, Some(443));
        assert!(serde_json::from_str::<Config>(r#"{"prot":443}"#).is_err());
    }
}
