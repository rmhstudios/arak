//! A native, asynchronous implementation of the Steam client protocol.
//!
//! * [`SteamClient`] — connection to a Steam CM over TLS WebSockets, logon,
//!   heartbeats, job routing and unified-service calls.
//! * [`auth`] — password + Steam Guard and QR-code sign-in producing refresh tokens.
//! * [`apps`] — owned games, PICS product info, depot keys, playing status.
//! * [`friends`] — presence and one-to-one chat.
//! * [`store`] — store front, search and app pages.
//! * [`content`] — SteamPipe depot downloads (manifests, chunk decryption, decompression).
//! * [`workshop`] — Workshop search, subscriptions and downloads.
//!
//! The crate contains no `unsafe` code and never logs secrets.

pub mod apps;
pub mod auth;
pub mod client;
pub mod content;
pub mod directory;
pub mod enums;
pub mod friends;
pub mod net;
pub mod packet;
pub mod steamid;
pub mod store;
mod transport;
pub mod workshop;

pub use client::{Event, License, LogonCredentials, Persona, Session, SteamClient};
pub use enums::{EChatEntryType, EFriendRelationship, EPersonaState, EResult};
pub use steamid::SteamId;

/// Everything that can go wrong talking to Steam.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("network error: {0}")]
    Io(#[from] std::io::Error),
    #[error("TLS error: {0}")]
    Tls(String),
    #[error("WebSocket error: {0}")]
    WebSocket(#[from] tokio_tungstenite::tungstenite::Error),
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("malformed message: {0}")]
    Decode(#[from] prost::DecodeError),
    #[error("malformed KeyValues: {0}")]
    Vdf(#[from] stearmh_vdf::Error),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("timed out waiting for Steam")]
    Timeout,
    #[error("not connected to Steam")]
    Disconnected,
    #[error("{method} failed: {result}{}", if message.is_empty() { String::new() } else { format!(" ({message})") })]
    Service {
        method: String,
        result: EResult,
        message: String,
    },
    #[error("logon failed: {0}")]
    Logon(EResult),
    #[error("{0}")]
    Auth(String),
    #[error("content error: {0}")]
    Content(String),
}
