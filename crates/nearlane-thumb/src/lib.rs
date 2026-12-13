//! Isolated Pure-Rust Preview Thumbnail Codec & Subprocess Sandbox (§4.1, §6.6).
//!
//! - Sender generates a JPEG <= 256×256 and <= 32 KiB attached to `SessionOffer.preview`.
//! - Receiver accepts ONLY JPEG, validates dimensions & memory bounds BEFORE decoding,
//!   and on desktop spawns the short-lived `nearlane-thumb` subprocess with strict timeout
//!   so malformed attacker JPEGs can never crash or compromise `nearlaned` (Threat A4).

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use jpeg_decoder::{Decoder, PixelFormat};
use jpeg_encoder::{ColorType, Encoder};
use nearlane_proto::MAX_PREVIEW_JPEG_BYTES;
use thiserror::Error;

pub const MAX_THUMB_DIMENSION: u16 = 256;
pub const MAX_DECODED_BYTES: usize = (MAX_THUMB_DIMENSION as usize) * (MAX_THUMB_DIMENSION as usize) * 4;

#[derive(Debug, Error)]
pub enum ThumbError {
    #[error("input exceeds 32 KiB thumbnail limit ({0} bytes)")]
    InputTooLarge(usize),
    #[error("input is not a valid JPEG (bad SOI magic)")]
    NotJpeg,
    #[error("thumbnail dimensions {width}x{height} exceed 256x256 limit")]
    DimensionsTooLarge { width: u16, height: u16 },
    #[error("JPEG decode error: {0}")]
    Decode(String),
    #[error("JPEG encode error: {0}")]
    Encode(String),
    #[error("isolated subprocess failed or timed out: {0}")]
    Subprocess(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedThumbRgba {
    pub width: u16,
    pub height: u16,
    pub rgba: Vec<u8>,
}

/// Sender-side helper: downscale raw RGB pixels to fit within 256×256 and encode as JPEG <= 32 KiB (§6.6).
pub fn encode_rgb_thumbnail(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>, ThumbError> {
    if width == 0 || height == 0 || rgb.len() != (width as usize) * (height as usize) * 3 {
        return Err(ThumbError::Encode("invalid RGB dimensions or buffer length".into()));
    }
    let scale = (MAX_THUMB_DIMENSION as f64 / width.max(height) as f64).min(1.0);
    let out_w = ((width as f64 * scale).round() as u32).clamp(1, MAX_THUMB_DIMENSION as u32);
    let out_h = ((height as f64 * scale).round() as u32).clamp(1, MAX_THUMB_DIMENSION as u32);

    // Simple deterministic box/nearest resize (pure Rust, zero unsafe)
    let mut resized = vec![0u8; (out_w as usize) * (out_h as usize) * 3];
    for y in 0..out_h {
        let sy = (y * height) / out_h;
        for x in 0..out_w {
            let sx = (x * width) / out_w;
            let src_i = ((sy * width + sx) as usize) * 3;
            let dst_i = ((y * out_w + x) as usize) * 3;
            resized[dst_i..dst_i + 3].copy_from_slice(&rgb[src_i..src_i + 3]);
        }
    }

    // Try progressive quality reduction so output strictly fits under 32 KiB
    for quality in [78u8, 65, 50, 35, 25] {
        let mut out = Vec::new();
        let encoder = Encoder::new(&mut out, quality);
        encoder
            .encode(&resized, out_w as u16, out_h as u16, ColorType::Rgb)
            .map_err(|e| ThumbError::Encode(e.to_string()))?;
        if out.len() <= MAX_PREVIEW_JPEG_BYTES {
            return Ok(out);
        }
    }
    Err(ThumbError::InputTooLarge(MAX_PREVIEW_JPEG_BYTES + 1))
}

/// Receiver-side pure-Rust bounded JPEG decoder (§6.6).
/// Reads metadata FIRST to reject oversized dimensions before allocating any pixel buffer!
pub fn decode_jpeg_bounded(jpeg_bytes: &[u8]) -> Result<DecodedThumbRgba, ThumbError> {
    if jpeg_bytes.len() > MAX_PREVIEW_JPEG_BYTES {
        return Err(ThumbError::InputTooLarge(jpeg_bytes.len()));
    }
    if jpeg_bytes.len() < 4 || jpeg_bytes[0] != 0xFF || jpeg_bytes[1] != 0xD8 {
        return Err(ThumbError::NotJpeg);
    }

    let mut decoder = Decoder::new(jpeg_bytes);
    decoder
        .read_info()
        .map_err(|e| ThumbError::Decode(e.to_string()))?;
    let info = decoder
        .info()
        .ok_or_else(|| ThumbError::Decode("missing JPEG header info".into()))?;
    if info.width == 0
        || info.height == 0
        || info.width > MAX_THUMB_DIMENSION
        || info.height > MAX_THUMB_DIMENSION
    {
        return Err(ThumbError::DimensionsTooLarge {
            width: info.width,
            height: info.height,
        });
    }

    let pixels = decoder
        .decode()
        .map_err(|e| ThumbError::Decode(e.to_string()))?;
    let pixel_count = (info.width as usize) * (info.height as usize);
    let mut rgba = Vec::with_capacity(pixel_count * 4);
    match info.pixel_format {
        PixelFormat::RGB24 => {
            for chunk in pixels.chunks_exact(3) {
                rgba.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
        }
        PixelFormat::L8 => {
            for &g in &pixels {
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
        }
        PixelFormat::CMYK32 => {
            for c in pixels.chunks_exact(4) {
                let k = c[3] as u16;
                let r = ((c[0] as u16 * k) / 255) as u8;
                let g = ((c[1] as u16 * k) / 255) as u8;
                let b = ((c[2] as u16 * k) / 255) as u8;
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        other => {
            return Err(ThumbError::Decode(format!(
                "unsupported JPEG pixel format {other:?}"
            )));
        }
    }

    if rgba.len() > MAX_DECODED_BYTES {
        return Err(ThumbError::DimensionsTooLarge {
            width: info.width,
            height: info.height,
        });
    }

    Ok(DecodedThumbRgba {
        width: info.width,
        height: info.height,
        rgba,
    })
}

/// Desktop subprocess wrapper: spawns `nearlane-thumb` helper, pipes JPEG on stdin,
/// reads `width:u16 | height:u16 | rgba` on stdout, kills subprocess on timeout (§4.1, §6.6).
pub fn decode_jpeg_in_isolated_subprocess(
    helper_binary: &Path,
    jpeg_bytes: &[u8],
    timeout: Duration,
) -> Result<DecodedThumbRgba, ThumbError> {
    if jpeg_bytes.len() > MAX_PREVIEW_JPEG_BYTES {
        return Err(ThumbError::InputTooLarge(jpeg_bytes.len()));
    }
    let mut child = Command::new(helper_binary)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| ThumbError::Subprocess(e.to_string()))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(jpeg_bytes)?;
    }

    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                return Err(ThumbError::Subprocess(format!("helper exited with {status}")));
            }
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ThumbError::Subprocess("thumbnail decode timed out".into()));
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    let mut out = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        stdout.take((4 + MAX_DECODED_BYTES) as u64).read_to_end(&mut out)?;
    }
    if out.len() < 4 {
        return Err(ThumbError::Subprocess("truncated output from helper".into()));
    }
    let width = u16::from_le_bytes([out[0], out[1]]);
    let height = u16::from_le_bytes([out[2], out[3]]);
    let expected = (width as usize) * (height as usize) * 4;
    if width > MAX_THUMB_DIMENSION || height > MAX_THUMB_DIMENSION || out.len() != 4 + expected {
        return Err(ThumbError::Subprocess("invalid dimensions from helper".into()));
    }
    Ok(DecodedThumbRgba {
        width,
        height,
        rgba: out[4..].to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_encode_and_bounded_decode() {
        let w = 400u32;
        let h = 200u32;
        let mut rgb = vec![0u8; (w * h * 3) as usize];
        for i in (0..rgb.len()).step_by(3) {
            rgb[i] = 40;
            rgb[i + 1] = 120;
            rgb[i + 2] = 220;
        }
        let jpeg = encode_rgb_thumbnail(w, h, &rgb).unwrap();
        assert!(jpeg.len() <= MAX_PREVIEW_JPEG_BYTES);

        let decoded = decode_jpeg_bounded(&jpeg).unwrap();
        assert_eq!(decoded.width, 256);
        assert_eq!(decoded.height, 128);
        assert_eq!(decoded.rgba.len(), 256 * 128 * 4);
    }

    #[test]
    fn rejects_non_jpeg_and_oversized() {
        assert!(matches!(decode_jpeg_bounded(b"PNG not jpeg"), Err(ThumbError::NotJpeg)));
        let big = vec![0xFFu8; MAX_PREVIEW_JPEG_BYTES + 1];
        assert!(matches!(decode_jpeg_bounded(&big), Err(ThumbError::InputTooLarge(_))));
    }
}
