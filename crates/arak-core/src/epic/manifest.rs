//! Epic's build manifests: which files a build has and which chunks they are
//! made of. Both the binary format and the older JSON one.

use std::collections::HashMap;
use std::io::Read as _;

use anyhow::{Context as _, bail, ensure};
use serde::Deserialize;
use sha1::Digest as _;

pub type Guid = [u32; 4];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Manifest {
    pub app_name: String,
    pub version: String,
    /// The program to start, inside the build.
    pub executable: String,
    pub launch_arguments: String,
    pub feature_level: u32,
    pub files: Vec<File>,
    pub chunks: HashMap<Guid, Chunk>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct File {
    pub name: String,
    pub sha1: [u8; 20],
    pub parts: Vec<Part>,
}

/// A slice of a chunk; a file is its parts one after another.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Part {
    pub chunk: Guid,
    pub offset: u32,
    pub size: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chunk {
    pub hash: u64,
    pub sha1: [u8; 20],
    /// Bytes to download.
    pub download_size: u64,
}

impl File {
    pub fn size(&self) -> u64 {
        self.parts.iter().map(|p| u64::from(p.size)).sum()
    }
}

const MAGIC: u32 = 0x44BE_C00C;
const CHUNK_MAGIC: u32 = 0xB1FE_3AA2;
/// Larger than any real manifest or chunk; bounds what a bad one can take.
const MAX_MANIFEST: u64 = 1 << 30;
const MAX_CHUNK: u64 = 64 << 20;

fn inflate(data: &[u8], limit: u64) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data)
        .take(limit)
        .read_to_end(&mut out)?;
    Ok(out)
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> anyhow::Result<&'a [u8]> {
        let end = self.at.checked_add(n).context("manifest is cut short")?;
        let out = self
            .data
            .get(self.at..end)
            .context("manifest is cut short")?;
        self.at = end;
        Ok(out)
    }
    fn array<const N: usize>(&mut self) -> anyhow::Result<[u8; N]> {
        Ok(self.take(N)?.try_into()?)
    }
    fn u8(&mut self) -> anyhow::Result<u8> {
        Ok(self.array::<1>()?[0])
    }
    fn u32(&mut self) -> anyhow::Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }
    fn u64(&mut self) -> anyhow::Result<u64> {
        Ok(u64::from_le_bytes(self.array()?))
    }
    fn guid(&mut self) -> anyhow::Result<Guid> {
        Ok([self.u32()?, self.u32()?, self.u32()?, self.u32()?])
    }
    /// A count of things at least `each` bytes long, checked against what is
    /// left so a damaged one cannot ask for the memory.
    fn count(&mut self, each: usize) -> anyhow::Result<usize> {
        let n = self.u32()? as usize;
        ensure!(
            n.saturating_mul(each) <= self.data.len() - self.at,
            "manifest is damaged"
        );
        Ok(n)
    }
    /// Length-prefixed text; a negative length means UTF-16.
    fn string(&mut self) -> anyhow::Result<String> {
        let length = i32::from_le_bytes(self.array()?);
        if length < 0 {
            let bytes = self.take((length.unsigned_abs() as usize).saturating_mul(2))?;
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            Ok(String::from_utf16_lossy(&units)
                .trim_end_matches('\0')
                .to_owned())
        } else {
            let bytes = self.take(length as usize)?;
            Ok(String::from_utf8_lossy(bytes)
                .trim_end_matches('\0')
                .to_owned())
        }
    }
    fn skip_strings(&mut self) -> anyhow::Result<()> {
        for _ in 0..self.count(4)? {
            self.string()?;
        }
        Ok(())
    }
}

impl Manifest {
    pub fn parse(data: &[u8]) -> anyhow::Result<Self> {
        let manifest = if data.starts_with(&MAGIC.to_le_bytes()) {
            Self::parse_binary(data)?
        } else {
            Self::parse_json(data)?
        };
        for file in &manifest.files {
            for part in &file.parts {
                ensure!(
                    manifest.chunks.contains_key(&part.chunk),
                    "{} uses a chunk the manifest does not list",
                    file.name
                );
            }
        }
        Ok(manifest)
    }

    fn parse_binary(data: &[u8]) -> anyhow::Result<Self> {
        let mut r = Reader { data, at: 4 };
        let header_size = r.u32()? as usize;
        let _size = r.u32()?;
        let _packed = r.u32()?;
        let sha: [u8; 20] = r.array()?;
        let stored_as = r.u8()?;
        let body = data.get(header_size..).context("manifest is cut short")?;
        let body = if stored_as & 1 != 0 {
            let body = inflate(body, MAX_MANIFEST)?;
            ensure!(
                sha1::Sha1::digest(&body)[..] == sha,
                "the manifest failed its checksum"
            );
            body
        } else {
            body.to_vec()
        };
        let mut r = Reader { data: &body, at: 0 };
        let mut m = Self::default();

        // Every section starts with its size, so newer fields can be skipped.
        let start = r.at;
        let size = r.u32()? as usize;
        let _version = r.u8()?;
        m.feature_level = r.u32()?;
        let _is_file_data = r.u8()?;
        let _app_id = r.u32()?;
        m.app_name = r.string()?;
        m.version = r.string()?;
        m.executable = r.string()?;
        m.launch_arguments = r.string()?;
        r.at = start + size;

        let start = r.at;
        let size = r.u32()? as usize;
        let _version = r.u8()?;
        let count = r.count(16)?;
        let mut guids = Vec::with_capacity(count);
        for _ in 0..count {
            guids.push(r.guid()?);
        }
        let mut chunks = vec![Chunk::default(); count];
        for c in &mut chunks {
            c.hash = r.u64()?;
        }
        for c in &mut chunks {
            c.sha1 = r.array()?;
        }
        r.take(count)?; // folder numbers, which follow from the ids
        r.take(count.saturating_mul(4))?; // unpacked sizes
        for c in &mut chunks {
            c.download_size = r.u64()?;
        }
        m.chunks = guids.into_iter().zip(chunks).collect();
        r.at = start + size;

        let _size = r.u32()?;
        let _version = r.u8()?;
        let count = r.count(4)?;
        m.files = vec![File::default(); count];
        for f in &mut m.files {
            f.name = r.string()?;
        }
        for _ in 0..count {
            // Symlink targets, which Windows builds do not have.
            r.string()?;
        }
        for f in &mut m.files {
            f.sha1 = r.array()?;
        }
        r.take(count)?; // flags
        for _ in 0..count {
            r.skip_strings()?; // install tags
        }
        for f in &mut m.files {
            for _ in 0..r.count(28)? {
                let start = r.at;
                let size = r.u32()? as usize;
                f.parts.push(Part {
                    chunk: r.guid()?,
                    offset: r.u32()?,
                    size: r.u32()?,
                });
                r.at = start + size;
            }
        }
        Ok(m)
    }

    fn parse_json(data: &[u8]) -> anyhow::Result<Self> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Json {
            #[serde(default)]
            manifest_file_version: String,
            #[serde(default)]
            app_name_string: String,
            #[serde(default)]
            build_version_string: String,
            #[serde(default)]
            launch_exe_string: String,
            #[serde(default)]
            launch_command: String,
            file_manifest_list: Vec<JsonFile>,
            chunk_hash_list: HashMap<String, String>,
            #[serde(default)]
            chunk_sha_list: HashMap<String, String>,
            #[serde(default)]
            chunk_filesize_list: HashMap<String, String>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct JsonFile {
            filename: String,
            file_hash: String,
            file_chunk_parts: Vec<JsonPart>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct JsonPart {
            guid: String,
            offset: String,
            size: String,
        }

        let json: Json = serde_json::from_slice(data).context("not a manifest")?;
        let mut m = Self {
            app_name: json.app_name_string,
            version: json.build_version_string,
            executable: json.launch_exe_string,
            launch_arguments: json.launch_command,
            feature_level: if json.manifest_file_version.is_empty() {
                13
            } else {
                number(&json.manifest_file_version)? as u32
            },
            ..Self::default()
        };
        for (guid, hash) in &json.chunk_hash_list {
            let text = |map: &HashMap<String, String>| map.get(guid).cloned().unwrap_or_default();
            let sha = text(&json.chunk_sha_list);
            m.chunks.insert(
                parse_guid(guid)?,
                Chunk {
                    hash: number(hash)?,
                    sha1: if sha.is_empty() {
                        [0; 20]
                    } else {
                        hex::FromHex::from_hex(&sha)?
                    },
                    download_size: number(&text(&json.chunk_filesize_list))?,
                },
            );
        }
        for f in json.file_manifest_list {
            m.files.push(File {
                sha1: blob(&f.file_hash)?
                    .try_into()
                    .map_err(|_| anyhow::anyhow!("bad hash for {}", f.filename))?,
                name: f.filename,
                parts: f
                    .file_chunk_parts
                    .iter()
                    .map(|p| {
                        Ok(Part {
                            chunk: parse_guid(&p.guid)?,
                            offset: number(&p.offset)? as u32,
                            size: number(&p.size)? as u32,
                        })
                    })
                    .collect::<anyhow::Result<_>>()?,
            });
        }
        Ok(m)
    }

    /// Where a chunk is, under the build's base URL.
    pub fn chunk_path(&self, guid: &Guid) -> Option<String> {
        let chunk = self.chunks.get(guid)?;
        let folder = match self.feature_level {
            15.. => "ChunksV4",
            6.. => "ChunksV3",
            3.. => "ChunksV2",
            _ => "Chunks",
        };
        // Chunks are spread over a hundred folders by their id's checksum.
        let bytes: Vec<u8> = guid.iter().flat_map(|g| g.to_le_bytes()).collect();
        let group = crc32fast::hash(&bytes) % 100;
        let id: String = guid.iter().map(|g| format!("{g:08X}")).collect();
        Some(format!(
            "{folder}/{:02}/{:016X}_{id}.chunk",
            group, chunk.hash
        ))
    }

    pub fn install_size(&self) -> u64 {
        self.files.iter().map(File::size).sum()
    }
}

/// Old manifests write bytes as three decimal digits each.
fn blob(text: &str) -> anyhow::Result<Vec<u8>> {
    ensure!(
        text.is_ascii() && text.len().is_multiple_of(3),
        "bad number"
    );
    (0..text.len())
        .step_by(3)
        .map(|i| Ok(text[i..i + 3].parse()?))
        .collect()
}

fn number(text: &str) -> anyhow::Result<u64> {
    let bytes = blob(text)?;
    ensure!(bytes.len() <= 8, "number is too large");
    Ok(bytes.iter().rev().fold(0, |n, b| (n << 8) | u64::from(*b)))
}

fn parse_guid(text: &str) -> anyhow::Result<Guid> {
    let bytes: [u8; 16] = hex::FromHex::from_hex(text)?;
    let word = |i: usize| u32::from_be_bytes(bytes[i..i + 4].try_into().expect("four bytes"));
    Ok([word(0), word(4), word(8), word(12)])
}

/// Unpacks a downloaded chunk and checks it against the manifest.
pub fn decode_chunk(data: &[u8], expected: &Chunk) -> anyhow::Result<Vec<u8>> {
    let mut r = Reader { data, at: 0 };
    ensure!(r.u32()? == CHUNK_MAGIC, "not a chunk");
    let _version = r.u32()?;
    let header_size = r.u32()? as usize;
    let _packed = r.u32()?;
    let _guid = r.guid()?;
    let _hash = r.u64()?;
    let stored_as = r.u8()?;
    let body = data.get(header_size..).context("chunk is cut short")?;
    let out = match stored_as {
        0 => body.to_vec(),
        1 => inflate(body, MAX_CHUNK)?,
        _ => bail!("the chunk is encrypted"),
    };
    if expected.sha1 != [0; 20] {
        ensure!(
            sha1::Sha1::digest(&out)[..] == expected.sha1,
            "a chunk failed its checksum"
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Written by Legendary, so this checks against another implementation.
    const BINARY: &[u8] = include_bytes!("../../tests/data/sample.manifest");
    const JSON: &[u8] = include_bytes!("../../tests/data/sample-manifest.json");
    const CHUNK: &[u8] = include_bytes!("../../tests/data/sample.chunk");

    #[test]
    fn reads_what_legendary_writes() {
        let m = Manifest::parse(BINARY).unwrap();
        assert_eq!(m.app_name, "Sample");
        assert_eq!(m.version, "1.0-ünï");
        assert_eq!(m.executable, "Bin/Game.exe");
        assert_eq!(m.launch_arguments, "-windowed");
        assert_eq!(m.files.len(), 2);
        assert_eq!(m.files[0].name, "Bin/Game.exe");
        assert_eq!(m.files[1].name, "Data/Straße.pak");
        assert_eq!(m.files[1].size(), 1500);
        let guid = m.files[0].parts[0].chunk;
        assert_eq!(
            m.chunk_path(&guid).unwrap(),
            "ChunksV4/91/0123456789ABCDEF_00000001000000020000000300000004.chunk"
        );
        let data = decode_chunk(CHUNK, &m.chunks[&guid]).unwrap();
        assert_eq!(data.len(), 1 << 20);
        assert_eq!(&data[..5], b"hello");
        let mut wrong = m.chunks[&guid].clone();
        wrong.sha1[0] ^= 1;
        assert!(decode_chunk(CHUNK, &wrong).is_err());
    }

    #[test]
    fn reads_json() {
        let m = Manifest::parse(JSON).unwrap();
        assert_eq!(m.feature_level, 13);
        assert_eq!(m.files[0].size(), 1000);
        assert_eq!(m.files[0].sha1[0], 1);
        let guid = m.files[0].parts[0].chunk;
        assert_eq!(guid, [1, 2, 3, 4]);
        assert_eq!(
            m.chunk_path(&guid).unwrap(),
            "ChunksV3/91/0000000000000102_00000001000000020000000300000004.chunk"
        );
    }

    #[test]
    fn damage_is_an_error() {
        for cut in [3, 10, 41, 60, BINARY.len() - 1] {
            assert!(Manifest::parse(&BINARY[..cut]).is_err(), "{cut}");
        }
        let mut flipped = BINARY.to_vec();
        *flipped.last_mut().unwrap() ^= 0xff;
        assert!(Manifest::parse(&flipped).is_err());
        assert!(Manifest::parse(b"{}").is_err());
    }
}
