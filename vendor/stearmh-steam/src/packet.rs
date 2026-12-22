//! Wire framing for CM messages.
//!
//! Every frame starts with a little-endian `u32` EMsg. When the high bit
//! ([`PROTO_MASK`]) is set the frame is a protobuf message:
//!
//! ```text
//! u32 emsg | PROTO_MASK
//! u32 header_length
//! [header_length] CMsgProtoBufHeader
//! [..]            body
//! ```
//!
//! Over WebSocket transports Valve no longer sends legacy (non-protobuf) messages
//! to clients, so those frames are surfaced as [`Packet::Legacy`] and ignored.

use bytes::{BufMut, Bytes, BytesMut};
use prost::Message;
use stearmh_proto::{CMsgProtoBufHeader, EMsg};

use crate::Error;

/// High bit flag marking protobuf-encoded messages.
pub const PROTO_MASK: u32 = 0x8000_0000;
/// Sentinel job id meaning "no job".
pub const JOB_ID_NONE: u64 = u64::MAX;
/// Hard ceiling on a single frame, to bound memory use from a hostile peer.
pub const MAX_FRAME: usize = 64 * 1024 * 1024;

/// A decoded CM frame.
#[derive(Debug, Clone)]
pub enum Packet {
    Proto(Box<ProtoPacket>),
    Legacy { emsg: u32, data: Bytes },
}

/// A protobuf frame: header plus still-encoded body.
#[derive(Debug, Clone)]
pub struct ProtoPacket {
    pub emsg: u32,
    pub header: CMsgProtoBufHeader,
    pub body: Bytes,
}

impl ProtoPacket {
    /// Builds an outgoing packet with an empty header.
    pub fn new<M: Message>(emsg: EMsg, body: &M) -> Self {
        Self {
            emsg: emsg as u32,
            header: CMsgProtoBufHeader::default(),
            body: body.encode_to_vec().into(),
        }
    }

    /// Typed EMsg, if known.
    pub fn kind(&self) -> Option<EMsg> {
        EMsg::try_from(self.emsg as i32).ok()
    }

    /// Decodes the body as `M`.
    pub fn decode<M: Message + Default>(&self) -> Result<M, Error> {
        M::decode(self.body.clone()).map_err(Error::from)
    }

    /// Result code carried in the header (`eresult`), defaulting to `Fail` like Steam.
    pub fn eresult(&self) -> crate::EResult {
        crate::EResult::from(self.header.eresult.unwrap_or(2))
    }

    /// Serializes to wire bytes.
    pub fn encode(&self) -> Bytes {
        let header = self.header.encode_to_vec();
        let mut out = BytesMut::with_capacity(8 + header.len() + self.body.len());
        out.put_u32_le(self.emsg | PROTO_MASK);
        out.put_u32_le(header.len() as u32);
        out.put_slice(&header);
        out.put_slice(&self.body);
        out.freeze()
    }
}

/// Decodes one frame.
pub fn decode(frame: Bytes) -> Result<Packet, Error> {
    if frame.len() > MAX_FRAME {
        return Err(Error::Protocol("frame too large".into()));
    }
    if frame.len() < 4 {
        return Err(Error::Protocol("frame shorter than EMsg".into()));
    }
    let raw = u32::from_le_bytes(frame[..4].try_into().expect("length checked"));
    if raw & PROTO_MASK == 0 {
        return Ok(Packet::Legacy {
            emsg: raw,
            data: frame.slice(4..),
        });
    }
    if frame.len() < 8 {
        return Err(Error::Protocol(
            "protobuf frame missing header length".into(),
        ));
    }
    let header_len = u32::from_le_bytes(frame[4..8].try_into().expect("length checked")) as usize;
    let header_end = 8usize
        .checked_add(header_len)
        .filter(|&e| e <= frame.len())
        .ok_or_else(|| Error::Protocol("header length exceeds frame".into()))?;
    let header = CMsgProtoBufHeader::decode(&frame[8..header_end])?;
    Ok(Packet::Proto(Box::new(ProtoPacket {
        emsg: raw & !PROTO_MASK,
        header,
        body: frame.slice(header_end..),
    })))
}

/// Unpacks a `CMsgMulti` container into its inner frames.
pub fn unpack_multi(body: &stearmh_proto::CMsgMulti) -> Result<Vec<Bytes>, Error> {
    use std::io::Read;

    let payload = body.message_body.as_deref().unwrap_or_default();
    let data: Vec<u8> = match body.size_unzipped {
        Some(size) if size > 0 => {
            let size = size as usize;
            if size > MAX_FRAME {
                return Err(Error::Protocol("multi payload too large".into()));
            }
            let mut out = Vec::with_capacity(size);
            flate2::read::GzDecoder::new(payload)
                .take(size as u64 + 1)
                .read_to_end(&mut out)?;
            if out.len() != size {
                return Err(Error::Protocol("multi payload size mismatch".into()));
            }
            out
        }
        _ => payload.to_vec(),
    };

    let data = Bytes::from(data);
    let mut frames = Vec::new();
    let mut pos = 0usize;
    while pos < data.len() {
        let len_bytes = data
            .get(pos..pos + 4)
            .ok_or_else(|| Error::Protocol("truncated multi length".into()))?;
        let len = u32::from_le_bytes(len_bytes.try_into().expect("4 bytes")) as usize;
        pos += 4;
        let end = pos
            .checked_add(len)
            .filter(|&e| e <= data.len())
            .ok_or_else(|| Error::Protocol("truncated multi frame".into()))?;
        frames.push(data.slice(pos..end));
        pos = end;
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    use stearmh_proto::{CMsgClientHello, CMsgMulti};

    #[test]
    fn roundtrip() {
        let mut pkt = ProtoPacket::new(
            EMsg::KEMsgClientHello,
            &CMsgClientHello {
                protocol_version: Some(65580),
            },
        );
        pkt.header.steamid = Some(42);
        pkt.header.jobid_source = Some(7);
        let decoded = match decode(pkt.encode()).unwrap() {
            Packet::Proto(p) => p,
            Packet::Legacy { .. } => panic!("expected proto"),
        };
        assert_eq!(decoded.kind(), Some(EMsg::KEMsgClientHello));
        assert_eq!(decoded.header.steamid, Some(42));
        assert_eq!(decoded.header.jobid_source, Some(7));
        let body: CMsgClientHello = decoded.decode().unwrap();
        assert_eq!(body.protocol_version, Some(65580));
    }

    #[test]
    fn rejects_bad_header_length() {
        let mut raw = vec![];
        raw.extend_from_slice(&(PROTO_MASK | 1).to_le_bytes());
        raw.extend_from_slice(&1000u32.to_le_bytes());
        assert!(decode(Bytes::from(raw)).is_err());
        assert!(decode(Bytes::from_static(&[1, 2])).is_err());
    }

    #[test]
    fn multi_gzip() {
        use std::io::Write;
        let inner = ProtoPacket::new(
            EMsg::KEMsgClientHello,
            &CMsgClientHello {
                protocol_version: Some(1),
            },
        )
        .encode();
        let mut plain = Vec::new();
        for _ in 0..3 {
            plain.extend_from_slice(&(inner.len() as u32).to_le_bytes());
            plain.extend_from_slice(&inner);
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&plain).unwrap();
        let multi = CMsgMulti {
            size_unzipped: Some(plain.len() as u32),
            message_body: Some(gz.finish().unwrap()),
        };
        let frames = unpack_multi(&multi).unwrap();
        assert_eq!(frames.len(), 3);
        assert!(frames.iter().all(|f| f == &inner));
    }
}
