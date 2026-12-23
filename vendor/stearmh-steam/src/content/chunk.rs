//! Chunk decompression: Valve's VZip (LZMA), VZstd, and plain PKZip.

use std::io::{Cursor, Read};

use sha1::{Digest, Sha1};

use crate::Error;

/// Upper bound on a single decompressed chunk (Steam uses 1 MiB chunks).
pub const MAX_CHUNK: usize = 64 * 1024 * 1024;

/// Decompresses a decrypted chunk and verifies it against its SHA-1 id.
pub fn decode_chunk(data: &[u8], expected_len: usize, sha: &[u8]) -> Result<Vec<u8>, Error> {
    if expected_len > MAX_CHUNK {
        return Err(Error::Content("chunk too large".into()));
    }
    let out = decompress(data, expected_len)?;
    if out.len() != expected_len {
        return Err(Error::Content(format!(
            "chunk size mismatch: got {}, expected {expected_len}",
            out.len()
        )));
    }
    if !sha.is_empty() && Sha1::digest(&out).as_slice() != sha {
        return Err(Error::Content("chunk failed SHA-1 verification".into()));
    }
    Ok(out)
}

/// Detects the container format and decompresses.
pub fn decompress(data: &[u8], expected_len: usize) -> Result<Vec<u8>, Error> {
    if data.starts_with(b"VSZa") {
        vzstd(data, expected_len)
    } else if data.starts_with(b"VZa") {
        vzip(data, expected_len)
    } else if data.starts_with(b"PK\x03\x04") {
        pkzip_first(data, expected_len)
    } else {
        Err(Error::Content("unknown chunk compression".into()))
    }
}

/// `VZa` | u32 crc | 5 bytes LZMA props | data | u32 crc | u32 size | `zv`
fn vzip(data: &[u8], expected_len: usize) -> Result<Vec<u8>, Error> {
    const HEADER: usize = 3 + 4;
    const FOOTER: usize = 4 + 4 + 2;
    if data.len() < HEADER + 5 + FOOTER || !data.ends_with(b"zv") {
        return Err(Error::Content("malformed VZip chunk".into()));
    }
    let footer = &data[data.len() - FOOTER..];
    let crc = u32::from_le_bytes(footer[..4].try_into().expect("4"));
    let size = u32::from_le_bytes(footer[4..8].try_into().expect("4")) as usize;
    if size != expected_len {
        return Err(Error::Content("VZip size mismatch".into()));
    }
    let body = &data[HEADER..data.len() - FOOTER];
    let mut out = Vec::with_capacity(size);
    let opts = lzma_rs::decompress::Options {
        unpacked_size: lzma_rs::decompress::UnpackedSize::UseProvided(Some(size as u64)),
        memlimit: Some(MAX_CHUNK * 2),
        allow_incomplete: false,
    };
    lzma_rs::lzma_decompress_with_options(&mut Cursor::new(body), &mut out, &opts)
        .map_err(|e| Error::Content(format!("LZMA: {e}")))?;
    if crc32fast::hash(&out) != crc {
        return Err(Error::Content("VZip CRC mismatch".into()));
    }
    Ok(out)
}

/// `VSZa` | u32 crc | zstd frame | u32 crc | u32 size | u32 ? | `zsv`
fn vzstd(data: &[u8], expected_len: usize) -> Result<Vec<u8>, Error> {
    const HEADER: usize = 8;
    const FOOTER: usize = 15;
    if data.len() < HEADER + FOOTER || !data.ends_with(b"zsv") {
        return Err(Error::Content("malformed VZstd chunk".into()));
    }
    let footer = &data[data.len() - FOOTER..];
    let crc = u32::from_le_bytes(footer[..4].try_into().expect("4"));
    let size = u32::from_le_bytes(footer[4..8].try_into().expect("4")) as usize;
    if size != expected_len {
        return Err(Error::Content("VZstd size mismatch".into()));
    }
    let body = &data[HEADER..data.len() - FOOTER];
    let mut decoder = ruzstd::decoding::StreamingDecoder::new(body)
        .map_err(|e| Error::Content(format!("zstd: {e}")))?;
    let mut out = Vec::with_capacity(size);
    decoder
        .by_ref()
        .take(MAX_CHUNK as u64 + 1)
        .read_to_end(&mut out)?;
    if crc32fast::hash(&out) != crc {
        return Err(Error::Content("VZstd CRC mismatch".into()));
    }
    Ok(out)
}

/// Extracts the first entry of a zip archive.
pub fn pkzip_first(data: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(data)).map_err(|e| Error::Content(format!("zip: {e}")))?;
    let mut entry = archive
        .by_index(0)
        .map_err(|e| Error::Content(format!("zip: {e}")))?;
    let mut out = Vec::with_capacity(limit.min(MAX_CHUNK));
    entry
        .by_ref()
        .take(limit as u64 + 1)
        .read_to_end(&mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_roundtrip() {
        use std::io::Write;
        let payload = b"hello chunk".repeat(100);
        let mut buf = Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            w.start_file("z", zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(&payload).unwrap();
            w.finish().unwrap();
        }
        let sha = Sha1::digest(&payload);
        let out = decode_chunk(buf.get_ref(), payload.len(), &sha).unwrap();
        assert_eq!(out, payload);
        assert!(decode_chunk(buf.get_ref(), payload.len(), &[0u8; 20]).is_err());
    }

    #[test]
    fn vzip_roundtrip() {
        let payload = b"stearmh vzip test ".repeat(64);
        let mut lz = Vec::new();
        lzma_rs::lzma_compress(&mut Cursor::new(&payload), &mut lz).unwrap();
        // lzma_rs writes props(5) + size(8); VZip stores props only.
        let mut chunk = b"VZa".to_vec();
        chunk.extend_from_slice(&0u32.to_le_bytes());
        chunk.extend_from_slice(&lz[..5]);
        chunk.extend_from_slice(&lz[13..]);
        chunk.extend_from_slice(&crc32fast::hash(&payload).to_le_bytes());
        chunk.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        chunk.extend_from_slice(b"zv");
        let out = decode_chunk(&chunk, payload.len(), &Sha1::digest(&payload)).unwrap();
        assert_eq!(out, payload);
    }

    #[test]
    fn garbage_is_rejected() {
        assert!(decompress(b"nope", 4).is_err());
        assert!(decompress(b"VZa\0\0", 4).is_err());
        assert!(decompress(b"VSZa1234zsv", 4).is_err());
    }
}
