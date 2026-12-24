# Vendored crates

`stearmh-steam`, `stearmh-proto`, `stearmh-vdf` and `stearmh-library` come from
[rmhstudios/steam](https://github.com/rmhstudios/steam) (STEArMh), commit
`f784e7110f3ab7a5b26ebdf74c670ee167e8a4828e732edf086739f333881da3`, under
MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`).

They are copied rather than referenced because that repository uses SHA-256
object IDs, which Cargo's git dependencies cannot fetch yet. Once Cargo can,
replace these folders with a git dependency.

Changes from upstream: the device name shown in Steam's "authorised devices"
list and to its servers says Arak, and `Cargo.toml` metadata is spelled out
instead of inherited. For DLC: the licence list and the apps in it can be read,
an install plan knows which DLC each depot belongs to and takes in depots listed
under the DLC itself, files that a later depot replaces are downloaded once, and
app manifests keep disabled DLC and what Steam's client added. For mods:
`workshop.rs` and the message definitions it needs, from the same public-domain
[Protobufs](https://github.com/SteamDatabase/Protobufs) as the rest.
