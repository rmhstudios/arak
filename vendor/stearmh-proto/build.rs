//! Compiles the vendored Steam protobuf definitions with a vendored `protoc`,
//! so contributors and CI need no system protobuf toolchain.
//!
//! Only the files the client uses are compiled; `protoc` pulls in their
//! imports. The other vendored files (cloud, store browse, achievements, ...)
//! are kept for upcoming features: add one to `ROOTS` when it is needed.
//! Compiling all of them makes this crate take about 60% longer to build.

use std::path::Path;

const PROTO_DIR: &str = "proto";

const ROOTS: &[&str] = &[
    "enums.proto",
    "enums_clientserver.proto",
    "steammessages_base.proto",
    "steammessages_clientserver.proto",
    "steammessages_clientserver_2.proto",
    "steammessages_clientserver_appinfo.proto",
    "steammessages_clientserver_friends.proto",
    "steammessages_clientserver_login.proto",
    "steammessages_auth.steamclient.proto",
    "steammessages_contentsystem.steamclient.proto",
    "steammessages_friendmessages.steamclient.proto",
    "steammessages_player.steamclient.proto",
    "steammessages_publishedfile.steamclient.proto",
    "content_manifest.proto",
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // A directory makes Cargo rerun when any file in it is added, removed or
    // changed, including imported files that are not roots.
    println!("cargo:rerun-if-changed={PROTO_DIR}");
    println!("cargo:rerun-if-changed=build.rs");

    let files: Vec<_> = ROOTS.iter().map(|f| Path::new(PROTO_DIR).join(f)).collect();
    for f in &files {
        if !f.exists() {
            return Err(format!("missing proto file {}", f.display()).into());
        }
    }

    let mut config = prost_build::Config::new();
    config.protoc_executable(protoc_bin_vendored::protoc_bin_path()?);
    // Steam's .proto files are proto2 with custom options; prost generates
    // the messages and enums and ignores the options.
    config.compile_protos(&files, &[PROTO_DIR])?;
    Ok(())
}
