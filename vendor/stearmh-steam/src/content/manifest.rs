//! Depot manifests: the list of files and chunks that make up a depot version.

use std::path::{Component, Path, PathBuf};

use base64::Engine as _;
use prost::Message;
use stearmh_proto as pb;

use super::crypto::symmetric_decrypt;
use crate::Error;

const MAGIC_PAYLOAD: u32 = 0x71F6_17D0;
const MAGIC_METADATA: u32 = 0x1F48_12BE;
const MAGIC_SIGNATURE: u32 = 0x1B81_B817;
const MAGIC_END: u32 = 0x32C4_15AB;

/// `EDepotFileFlag` bits.
pub mod flags {
    pub const USER_CONFIG: u32 = 1;
    pub const VERSIONED_USER_CONFIG: u32 = 2;
    pub const ENCRYPTED: u32 = 4;
    pub const READ_ONLY: u32 = 8;
    pub const HIDDEN: u32 = 16;
    pub const EXECUTABLE: u32 = 32;
    pub const DIRECTORY: u32 = 64;
    pub const CUSTOM_EXECUTABLE: u32 = 128;
    pub const INSTALL_SCRIPT: u32 = 256;
    pub const SYMLINK: u32 = 512;
}

/// One chunk of a file.
#[derive(Debug, Clone)]
pub struct Chunk {
    /// SHA-1 of the uncompressed data; also the chunk's CDN id.
    pub sha: Vec<u8>,
    pub offset: u64,
    pub size: u32,
    pub compressed_size: u32,
}

impl Chunk {
    pub fn id_hex(&self) -> String {
        hex::encode(&self.sha)
    }
}

/// One file in a depot.
#[derive(Debug, Clone, Default)]
pub struct ManifestFile {
    /// Relative path, validated to stay inside the install directory.
    pub path: PathBuf,
    pub size: u64,
    pub flags: u32,
    pub sha: Vec<u8>,
    pub chunks: Vec<Chunk>,
    pub link_target: Option<String>,
}

impl ManifestFile {
    pub fn is_dir(&self) -> bool {
        self.flags & flags::DIRECTORY != 0
    }
    pub fn is_executable(&self) -> bool {
        self.flags & flags::EXECUTABLE != 0
    }
}

/// A decoded depot manifest.
#[derive(Debug, Clone, Default)]
pub struct Manifest {
    pub depot_id: u32,
    pub manifest_id: u64,
    pub creation_time: u32,
    pub total_size: u64,
    pub files: Vec<ManifestFile>,
}

/// Converts a manifest path into a safe relative path.
///
/// Rejects absolute paths, drive prefixes and any `..` component so a hostile
/// manifest can never write outside the install directory.
pub fn sanitize_path(raw: &str) -> Result<PathBuf, Error> {
    let normalized = raw.trim_end_matches('\0').replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(Error::Content(format!(
            "absolute path in manifest: {raw:?}"
        )));
    }
    let mut out = PathBuf::new();
    for part in normalized.split('/').filter(|p| !p.is_empty() && *p != ".") {
        let comp = Path::new(part).components().next();
        match comp {
            Some(Component::Normal(_)) if !part.contains(':') => out.push(part),
            _ => return Err(Error::Content(format!("unsafe path in manifest: {raw:?}"))),
        }
    }
    if out.as_os_str().is_empty() {
        return Err(Error::Content("empty path in manifest".into()));
    }
    Ok(out)
}

impl Manifest {
    /// Parses a manifest downloaded from the CDN (a zip containing the binary manifest).
    pub fn from_cdn(zipped: &[u8], depot_key: Option<&[u8; 32]>) -> Result<Self, Error> {
        let raw = if zipped.starts_with(b"PK\x03\x04") {
            super::chunk::pkzip_first(zipped, 512 * 1024 * 1024)?
        } else {
            zipped.to_vec()
        };
        Self::parse(&raw, depot_key)
    }

    /// Parses a raw binary manifest.
    pub fn parse(raw: &[u8], depot_key: Option<&[u8; 32]>) -> Result<Self, Error> {
        let mut payload = None;
        let mut metadata = None;
        let mut pos = 0usize;
        while pos + 4 <= raw.len() {
            let magic = u32::from_le_bytes(raw[pos..pos + 4].try_into().expect("4"));
            pos += 4;
            if magic == MAGIC_END {
                break;
            }
            let len_bytes = raw
                .get(pos..pos + 4)
                .ok_or_else(|| Error::Content("truncated manifest".into()))?;
            let len = u32::from_le_bytes(len_bytes.try_into().expect("4")) as usize;
            pos += 4;
            let section = raw
                .get(
                    pos..pos
                        .checked_add(len)
                        .ok_or_else(|| Error::Content("bad section".into()))?,
                )
                .ok_or_else(|| Error::Content("truncated manifest section".into()))?;
            pos += len;
            match magic {
                MAGIC_PAYLOAD => payload = Some(pb::ContentManifestPayload::decode(section)?),
                MAGIC_METADATA => metadata = Some(pb::ContentManifestMetadata::decode(section)?),
                MAGIC_SIGNATURE => {}
                other => {
                    return Err(Error::Content(format!(
                        "unknown manifest section 0x{other:08x}"
                    )));
                }
            }
        }
        let payload = payload.ok_or_else(|| Error::Content("manifest has no payload".into()))?;
        let metadata = metadata.ok_or_else(|| Error::Content("manifest has no metadata".into()))?;
        let encrypted = metadata.filenames_encrypted.unwrap_or(false);

        let mut files = Vec::with_capacity(payload.mappings.len());
        for m in payload.mappings {
            let raw_name = m.filename.unwrap_or_default();
            let name = if encrypted {
                let key = depot_key
                    .ok_or_else(|| Error::Content("manifest filenames are encrypted".into()))?;
                let cipher = base64::engine::general_purpose::STANDARD
                    .decode(raw_name.trim().replace(['\n', '\r'], ""))
                    .map_err(|_| Error::Content("bad encrypted filename".into()))?;
                let plain = symmetric_decrypt(&cipher, key)?;
                String::from_utf8(plain)
                    .map_err(|_| Error::Content("filename is not UTF-8".into()))?
            } else {
                raw_name
            };
            let mut chunks: Vec<Chunk> = m
                .chunks
                .into_iter()
                .map(|c| Chunk {
                    sha: c.sha.unwrap_or_default(),
                    offset: c.offset.unwrap_or_default(),
                    size: c.cb_original.unwrap_or_default(),
                    compressed_size: c.cb_compressed.unwrap_or_default(),
                })
                .collect();
            chunks.sort_by_key(|c| c.offset);
            files.push(ManifestFile {
                path: sanitize_path(&name)?,
                size: m.size.unwrap_or_default(),
                flags: m.flags.unwrap_or_default(),
                sha: m.sha_content.unwrap_or_default(),
                chunks,
                link_target: m.linktarget.filter(|t| !t.is_empty()),
            });
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Self {
            depot_id: metadata.depot_id.unwrap_or_default(),
            manifest_id: metadata.gid_manifest.unwrap_or_default(),
            creation_time: metadata.creation_time.unwrap_or_default(),
            total_size: metadata.cb_disk_original.unwrap_or_default(),
            files,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_sanitizing() {
        assert_eq!(
            sanitize_path("bin\\game.exe").unwrap(),
            PathBuf::from("bin").join("game.exe")
        );
        assert_eq!(
            sanitize_path("./a//b/").unwrap(),
            PathBuf::from("a").join("b")
        );
        for bad in [
            "../evil",
            "a/../../evil",
            "/etc/passwd",
            "C:\\Windows\\x",
            "",
            "a/..",
            "\\\\server\\share",
        ] {
            assert!(sanitize_path(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn parses_synthetic_manifest() {
        let key = [3u8; 32];
        let enc_name = super::super::crypto::symmetric_encrypt(b"game/data.bin\0", &key, [1u8; 16]);
        let payload = pb::ContentManifestPayload {
            mappings: vec![pb::content_manifest_payload::FileMapping {
                filename: Some(base64::engine::general_purpose::STANDARD.encode(enc_name)),
                size: Some(10),
                flags: Some(0),
                chunks: vec![pb::content_manifest_payload::file_mapping::ChunkData {
                    sha: Some(vec![0xAB; 20]),
                    offset: Some(0),
                    cb_original: Some(10),
                    cb_compressed: Some(8),
                    crc: Some(0),
                }],
                ..Default::default()
            }],
        };
        let meta = pb::ContentManifestMetadata {
            depot_id: Some(441),
            gid_manifest: Some(99),
            filenames_encrypted: Some(true),
            cb_disk_original: Some(10),
            ..Default::default()
        };
        let mut raw = Vec::new();
        for (magic, bytes) in [
            (MAGIC_PAYLOAD, payload.encode_to_vec()),
            (MAGIC_METADATA, meta.encode_to_vec()),
        ] {
            raw.extend_from_slice(&magic.to_le_bytes());
            raw.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            raw.extend_from_slice(&bytes);
        }
        raw.extend_from_slice(&MAGIC_END.to_le_bytes());

        let m = Manifest::parse(&raw, Some(&key)).unwrap();
        assert_eq!(m.depot_id, 441);
        assert_eq!(m.files[0].path, PathBuf::from("game").join("data.bin"));
        assert_eq!(m.files[0].chunks[0].id_hex(), "ab".repeat(20));
        assert!(Manifest::parse(&raw, None).is_err());
    }
}
