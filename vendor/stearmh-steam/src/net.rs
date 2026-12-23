//! Shared TLS and HTTP plumbing.
//!
//! All TLS goes through rustls with the `aws-lc-rs` provider (hybrid post-quantum key exchange) and the operating system's
//! certificate verifier, so there is exactly one audited TLS stack in the binary
//! and trust decisions match the platform (including enterprise roots).

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rustls::ClientConfig;
use rustls_platform_verifier::BuilderVerifierExt;

use crate::Error;

/// The HTTP client type used throughout STEArMh.
pub use reqwest::Client as HttpClient;

/// User agent sent on every HTTP request.
pub const USER_AGENT: &str = concat!("STEArMh/", env!("CARGO_PKG_VERSION"));

fn base_config(alpn: &[&[u8]]) -> Result<ClientConfig, Error> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Tls(e.to_string()))?
        .with_platform_verifier()
        .map_err(|e| Error::Tls(e.to_string()))?
        .with_no_client_auth();
    cfg.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    Ok(cfg)
}

/// TLS configuration for WebSocket connections (HTTP/1.1 only).
pub fn websocket_tls() -> Result<Arc<ClientConfig>, Error> {
    static CFG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if let Some(c) = CFG.get() {
        return Ok(c.clone());
    }
    let cfg = Arc::new(base_config(&[b"http/1.1"])?);
    Ok(CFG.get_or_init(|| cfg).clone())
}

/// Builds the shared HTTP client. Clone the returned value freely; it is reference counted.
pub fn http_client() -> Result<reqwest::Client, Error> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(c) = CLIENT.get() {
        return Ok(c.clone());
    }
    let client = reqwest::Client::builder()
        .tls_backend_preconfigured(base_config(&[b"h2", b"http/1.1"])?)
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(60))
        .https_only(true)
        .build()?;
    Ok(CLIENT.get_or_init(|| client).clone())
}

/// Returns the HTTPS proxy configured in the environment for `host`, honouring `NO_PROXY`.
pub fn proxy_for(host: &str) -> Option<url::Url> {
    let raw = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))?;
    let no_proxy = std::env::var("NO_PROXY")
        .or_else(|_| std::env::var("no_proxy"))
        .unwrap_or_default();
    let host_lc = host.to_ascii_lowercase();
    for entry in no_proxy.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        if entry == "*" {
            return None;
        }
        let entry = entry
            .trim_start_matches("*.")
            .trim_start_matches('.')
            .to_ascii_lowercase();
        if host_lc == entry || host_lc.ends_with(&format!(".{entry}")) {
            return None;
        }
    }
    url::Url::parse(&raw).ok().filter(|u| u.scheme() == "http")
}
