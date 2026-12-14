//! Optional JSON config file (`<data dir>/config.json`). CLI flags override it.
//!
//! ```json
//! { "port": 8443, "pin_ttl": 300, "token_ttl": 1800 }
//! ```

use std::path::Path;

use anyhow::Context;
use serde::Deserialize;

#[derive(Deserialize, Default, Debug)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub port: Option<u16>,
    pub pin_ttl: Option<u64>,
    pub token_ttl: Option<u64>,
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
