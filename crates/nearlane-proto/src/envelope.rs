//! How frames travel: `type | length | payload`, with the numbers as LEB128 and the payload in postcard.

use std::io;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt};

#[derive(Debug, Error)]
pub enum ProtoError {
    #[error("unexpected EOF while reading frame")]
    UnexpectedEof,
    #[error("malformed varint encoding")]
    InvalidVarint,
    #[error("frame length {declared} exceeds limit {limit}")]
    FrameTooLarge { declared: u64, limit: usize },
    #[error("unknown critical frame type 0x{0:x}")]
    UnknownCriticalFrame(u64),
    #[error("postcard serialization error: {0}")]
    Encode(String),
    #[error("postcard deserialization error: {0}")]
    Decode(String),
    #[error("frame validation error: {0}")]
    Validation(String),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

/// A frame whose payload was not looked at yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawEnvelope {
    pub frame_type: u64,
    pub payload: Vec<u8>,
}

fn encode_varint(mut value: u64, out: &mut Vec<u8>) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// Returns `None` if the stream ends before the number. Each number has only one valid form.
async fn read_varint<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Option<u64>, ProtoError> {
    let (mut value, mut byte) = (0, [0]);
    for i in 0..10 {
        if reader.read(&mut byte).await? == 0 {
            return if i == 0 { Ok(None) } else { Err(ProtoError::UnexpectedEof) };
        }
        let [byte] = byte;
        if i == 9 && byte > 1 {
            break;
        }
        value |= u64::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return if i > 0 && byte == 0 { Err(ProtoError::InvalidVarint) } else { Ok(Some(value)) };
        }
    }
    Err(ProtoError::InvalidVarint)
}

pub(crate) fn encode_envelope<T: Serialize>(frame_type: u64, value: &T, limit: usize) -> Result<Vec<u8>, ProtoError> {
    let payload = postcard::to_allocvec(value).map_err(|err| ProtoError::Encode(err.to_string()))?;
    encode_raw_envelope(frame_type, &payload, limit)
}

pub fn encode_raw_envelope(frame_type: u64, payload: &[u8], limit: usize) -> Result<Vec<u8>, ProtoError> {
    if payload.len() > limit {
        return Err(ProtoError::FrameTooLarge { declared: payload.len() as u64, limit });
    }
    let mut bytes = Vec::with_capacity(16 + payload.len());
    encode_varint(frame_type, &mut bytes);
    encode_varint(payload.len() as u64, &mut bytes);
    bytes.extend_from_slice(payload);
    Ok(bytes)
}

/// Ignores fields at the end, which newer versions may add.
pub(crate) fn decode_forward_compat<'a, T: Deserialize<'a>>(payload: &'a [u8]) -> Result<T, ProtoError> {
    let (value, _newer) = postcard::take_from_bytes(payload).map_err(|err| ProtoError::Decode(err.to_string()))?;
    Ok(value)
}

/// Returns `None` at the end of the stream. Allocates nothing for frames longer than `limit`.
pub async fn read_envelope<R: AsyncRead + Unpin>(
    reader: &mut R,
    limit: usize,
) -> Result<Option<RawEnvelope>, ProtoError> {
    let Some(frame_type) = read_varint(reader).await? else { return Ok(None) };
    let declared = read_varint(reader).await?.ok_or(ProtoError::UnexpectedEof)?;
    let len = usize::try_from(declared).ok().filter(|len| *len <= limit);
    let mut payload = vec![0; len.ok_or(ProtoError::FrameTooLarge { declared, limit })?];
    reader.read_exact(&mut payload).await.map_err(|err| match err.kind() {
        io::ErrorKind::UnexpectedEof => ProtoError::UnexpectedEof,
        _ => ProtoError::Io(err),
    })?;
    Ok(Some(RawEnvelope { frame_type, payload }))
}
