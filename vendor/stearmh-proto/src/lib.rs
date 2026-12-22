//! Generated protobuf messages for the Steam network protocol.
//!
//! The `.proto` sources are vendored from the public-domain
//! [SteamDatabase/Protobufs](https://github.com/SteamDatabase/Protobufs) project.
//! Every message lives in the root module because Valve's files declare no package.

#![allow(clippy::all, clippy::pedantic, missing_docs, non_camel_case_types)]

include!(concat!(env!("OUT_DIR"), "/_.rs"));

pub use prost::Message;
