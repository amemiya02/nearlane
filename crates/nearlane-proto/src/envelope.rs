//! Bounded frame envelope encoder/decoder: `type: varint | length: varint | payload: postcard`.

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::frame_type;

#[derive(Debug, Error)]
pub enum ProtoError {
    #[error("unexpected EOF while reading frame")]
    UnexpectedEof,
    #[error("malformed varint encoding")]
    InvalidVarint,
    #[error("frame length {declared} exceeds limit {limit}")]
    FrameTooLarge { declared: usize, limit: usize },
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

/// Raw decoded envelope before typed payload decoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawEnvelope {
    pub frame_type: u64,
    pub payload: Vec<u8>,
}

/// Encode unsigned LEB128 varint into `out`.
pub fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let mut byte = (v & 0x7F) as u8;
        v >>= 7;
        if v != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if v == 0 {
            break;
        }
    }
}

/// Decode unsigned LEB128 varint from a byte slice, returning `(value, bytes_read)`.
pub fn decode_varint_slice(buf: &[u8]) -> Result<(u64, usize), ProtoError> {
    let mut val: u64 = 0;
    let mut shift: u32 = 0;
    for (i, &b) in buf.iter().enumerate() {
        if i >= 10 || (i == 9 && b > 1) {
            return Err(ProtoError::InvalidVarint);
        }
        val |= u64::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            // Reject non-canonical trailing zeros (e.g., 0x80 0x00)
            if i > 0 && b == 0 {
                return Err(ProtoError::InvalidVarint);
            }
            return Ok((val, i + 1));
        }
        shift += 7;
    }
    Err(ProtoError::UnexpectedEof)
}

/// Read unsigned LEB128 varint synchronously.
pub fn read_varint_sync<R: Read>(reader: &mut R) -> Result<Option<u64>, ProtoError> {
    let mut val: u64 = 0;
    let mut shift: u32 = 0;
    let mut byte = [0u8; 1];
    for i in 0..10 {
        match reader.read(&mut byte) {
            Ok(0) => {
                if i == 0 {
                    return Ok(None);
                }
                return Err(ProtoError::UnexpectedEof);
            }
            Ok(_) => {}
            Err(e) => return Err(ProtoError::Io(e)),
        }
        let b = byte[0];
        if i == 9 && b > 1 {
            return Err(ProtoError::InvalidVarint);
        }
        val |= u64::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            if i > 0 && b == 0 {
                return Err(ProtoError::InvalidVarint);
            }
            return Ok(Some(val));
        }
        shift += 7;
    }
    Err(ProtoError::InvalidVarint)
}

/// Read unsigned LEB128 varint asynchronously.
pub async fn read_varint_async<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<u64>, ProtoError> {
    let mut val: u64 = 0;
    let mut shift: u32 = 0;
    let mut byte = [0u8; 1];
    for i in 0..10 {
        let n = reader.read(&mut byte).await?;
        if n == 0 {
            if i == 0 {
                return Ok(None);
            }
            return Err(ProtoError::UnexpectedEof);
        }
        let b = byte[0];
        if i == 9 && b > 1 {
            return Err(ProtoError::InvalidVarint);
        }
        val |= u64::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            if i > 0 && b == 0 {
                return Err(ProtoError::InvalidVarint);
            }
            return Ok(Some(val));
        }
        shift += 7;
    }
    Err(ProtoError::InvalidVarint)
}

/// Encode any serializable payload into a framed byte buffer, enforcing `max_len`.
pub fn encode_envelope<T: Serialize>(
    frame_ty: u64,
    value: &T,
    max_len: usize,
) -> Result<Vec<u8>, ProtoError> {
    let payload = postcard::to_allocvec(value).map_err(|e| ProtoError::Encode(e.to_string()))?;
    if payload.len() > max_len {
        return Err(ProtoError::FrameTooLarge {
            declared: payload.len(),
            limit: max_len,
        });
    }
    let mut buf = Vec::with_capacity(16 + payload.len());
    encode_varint(frame_ty, &mut buf);
    encode_varint(payload.len() as u64, &mut buf);
    buf.extend_from_slice(&payload);
    Ok(buf)
}

/// Encode raw payload bytes into a framed byte buffer.
pub fn encode_raw_envelope(
    frame_ty: u64,
    payload: &[u8],
    max_len: usize,
) -> Result<Vec<u8>, ProtoError> {
    if payload.len() > max_len {
        return Err(ProtoError::FrameTooLarge {
            declared: payload.len(),
            limit: max_len,
        });
    }
    let mut buf = Vec::with_capacity(16 + payload.len());
    encode_varint(frame_ty, &mut buf);
    encode_varint(payload.len() as u64, &mut buf);
    buf.extend_from_slice(payload);
    Ok(buf)
}

/// Decode a payload struct with forward-compatible trailing-byte tolerance (§5.7).
///
/// Uses `postcard::take_from_bytes` so fields appended at the end of a struct in newer
/// minor versions are silently ignored within the already-bounded frame payload.
pub fn decode_forward_compat<'a, T: Deserialize<'a>>(payload: &'a [u8]) -> Result<T, ProtoError> {
    let (val, _trailing) =
        postcard::take_from_bytes::<T>(payload).map_err(|e| ProtoError::Decode(e.to_string()))?;
    Ok(val)
}

/// Read a single bounded envelope synchronously. Never allocates before validating `length <= max_len`.
pub fn read_envelope_sync<R: Read>(
    reader: &mut R,
    max_len: usize,
) -> Result<Option<RawEnvelope>, ProtoError> {
    let Some(ft) = read_varint_sync(reader)? else {
        return Ok(None);
    };
    let len_u64 = read_varint_sync(reader)?.ok_or(ProtoError::UnexpectedEof)?;
    let len = usize::try_from(len_u64).map_err(|_| ProtoError::FrameTooLarge {
        declared: usize::MAX,
        limit: max_len,
    })?;
    if len > max_len {
        return Err(ProtoError::FrameTooLarge {
            declared: len,
            limit: max_len,
        });
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).map_err(|e| {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            ProtoError::UnexpectedEof
        } else {
            ProtoError::Io(e)
        }
    })?;
    Ok(Some(RawEnvelope {
        frame_type: ft,
        payload,
    }))
}

/// Read a single bounded envelope asynchronously. Never allocates before validating `length <= max_len`.
pub async fn read_envelope_async<R: AsyncRead + Unpin>(
    reader: &mut R,
    max_len: usize,
) -> Result<Option<RawEnvelope>, ProtoError> {
    let Some(ft) = read_varint_async(reader).await? else {
        return Ok(None);
    };
    let len_u64 = read_varint_async(reader)
        .await?
        .ok_or(ProtoError::UnexpectedEof)?;
    let len = usize::try_from(len_u64).map_err(|_| ProtoError::FrameTooLarge {
        declared: usize::MAX,
        limit: max_len,
    })?;
    if len > max_len {
        return Err(ProtoError::FrameTooLarge {
            declared: len,
            limit: max_len,
        });
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).await.map_err(|e| {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            ProtoError::UnexpectedEof
        } else {
            ProtoError::Io(e)
        }
    })?;
    Ok(Some(RawEnvelope {
        frame_type: ft,
        payload,
    }))
}

/// Write a framed payload synchronously.
pub fn write_envelope_sync<W: Write, T: Serialize>(
    writer: &mut W,
    frame_ty: u64,
    value: &T,
    max_len: usize,
) -> Result<(), ProtoError> {
    let bytes = encode_envelope(frame_ty, value, max_len)?;
    writer.write_all(&bytes)?;
    Ok(())
}

/// Write a framed payload asynchronously.
pub async fn write_envelope_async<W: AsyncWrite + Unpin, T: Serialize>(
    writer: &mut W,
    frame_ty: u64,
    value: &T,
    max_len: usize,
) -> Result<(), ProtoError> {
    let bytes = encode_envelope(frame_ty, value, max_len)?;
    writer.write_all(&bytes).await?;
    Ok(())
}

/// Handle an unknown frame type according to its critical bit (§5.4).
pub fn handle_unknown_frame(ft: u64) -> Result<(), ProtoError> {
    if frame_type::is_critical(ft) {
        Err(ProtoError::UnknownCriticalFrame(ft))
    } else {
        Ok(())
    }
}

/// Parse one raw envelope from an in-memory slice (useful for fuzzing and tests).
pub fn decode_envelope_slice(buf: &[u8], max_len: usize) -> Result<(RawEnvelope, usize), ProtoError> {
    let (ft, n1) = decode_varint_slice(buf)?;
    let (len_u64, n2) = decode_varint_slice(&buf[n1..])?;
    let len = usize::try_from(len_u64).map_err(|_| ProtoError::FrameTooLarge {
        declared: usize::MAX,
        limit: max_len,
    })?;
    if len > max_len {
        return Err(ProtoError::FrameTooLarge {
            declared: len,
            limit: max_len,
        });
    }
    let header_len = n1 + n2;
    let end = header_len
        .checked_add(len)
        .ok_or(ProtoError::UnexpectedEof)?;
    if buf.len() < end {
        return Err(ProtoError::UnexpectedEof);
    }
    Ok((
        RawEnvelope {
            frame_type: ft,
            payload: buf[header_len..end].to_vec(),
        },
        end,
    ))
}
