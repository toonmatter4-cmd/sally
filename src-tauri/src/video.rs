//! scrcpy v5.2 video stream framing & reader (verified from `Streamer.java` at tag `v5.2`).
//!
//! After the optional forward-tunnel dummy byte and 64-byte UTF-8 device name:
//! - 4-byte codec ID (big-endian): `"h264"` = `0x6832_3634`.
//! - Repeated 12-byte headers:
//!   - If bit 63 (`PACKET_FLAG_SESSION`, `header[0] & 0x80 != 0`) is set:
//!     session metadata (NO payload follows): `[0..4]` flags, `[4..8]` width, `[8..12]` height.
//!   - Else: frame header followed by `size` payload bytes:
//!     `[0..8]` `pts_and_flags` (bit 62 = config SPS/PPS, bit 61 = key frame), `[8..12]` size.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};

pub const CODEC_H264: u32 = 0x6832_3634;
pub const PACKET_FLAG_SESSION: u64 = 1 << 63;
pub const PACKET_FLAG_CONFIG: u64 = 1 << 62;
pub const PACKET_FLAG_KEY_FRAME: u64 = 1 << 61;
pub const PTS_MASK: u64 = !(PACKET_FLAG_SESSION | PACKET_FLAG_CONFIG | PACKET_FLAG_KEY_FRAME);
pub const MAX_PACKET_SIZE: u32 = 32 * 1024 * 1024;
pub const DEVICE_NAME_LEN: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamHeader {
    Session {
        width: u32,
        height: u32,
        client_resize: bool,
    },
    Frame {
        pts_us: u64,
        config: bool,
        key_frame: bool,
        size: u32,
    },
}

/// Parses one 12-byte scrcpy v5.2 video stream header.
pub fn parse_header(buf: &[u8; 12]) -> Result<StreamHeader, String> {
    let flags_hi = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
    if (flags_hi & 0x8000_0000) != 0 {
        let width = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
        let height = u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]);
        if width == 0 || height == 0 || width > 16_384 || height > 16_384 {
            return Err(format!("invalid session dimensions: {width}x{height}"));
        }
        Ok(StreamHeader::Session {
            width,
            height,
            client_resize: (flags_hi & 1) != 0,
        })
    } else {
        let pts_and_flags = u64::from_be_bytes([
            buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7],
        ]);
        let size = u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]);
        if size == 0 || size > MAX_PACKET_SIZE {
            return Err(format!("invalid packet size: {size}"));
        }
        Ok(StreamHeader::Frame {
            pts_us: pts_and_flags & PTS_MASK,
            config: (pts_and_flags & PACKET_FLAG_CONFIG) != 0,
            key_frame: (pts_and_flags & PACKET_FLAG_KEY_FRAME) != 0,
            size,
        })
    }
}

/// Reads exactly `buf.len()` bytes while handling partial reads, timeouts, and stop signals.
/// Returns `Ok(false)` if stopped cleanly before completing the read.
pub fn read_exact_stoppable<R: Read>(
    reader: &mut R,
    buf: &mut [u8],
    stop: &AtomicBool,
) -> Result<bool, String> {
    let mut offset = 0usize;
    while offset < buf.len() {
        if stop.load(Ordering::SeqCst) {
            return Ok(false);
        }
        match reader.read(&mut buf[offset..]) {
            Ok(0) => return Err("Stream closed by phone".to_string()),
            Ok(n) => offset += n,
            Err(e)
                if e.kind() == std::io::ErrorKind::TimedOut
                    || e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::Interrupted =>
            {
                continue;
            }
            Err(e) => return Err(format!("stream read error: {e}")),
        }
    }
    Ok(true)
}

/// Reads the 64-byte device name and 4-byte codec ID (must be `"h264"`).
pub fn read_stream_preamble<R: Read>(reader: &mut R, stop: &AtomicBool) -> Result<String, String> {
    let mut name_buf = [0u8; DEVICE_NAME_LEN];
    if !read_exact_stoppable(reader, &mut name_buf, stop)? {
        return Err("stopped".to_string());
    }
    let name = String::from_utf8_lossy(&name_buf)
        .trim_end_matches('\0')
        .to_string();

    let mut codec_buf = [0u8; 4];
    if !read_exact_stoppable(reader, &mut codec_buf, stop)? {
        return Err("stopped".to_string());
    }
    let codec_id = u32::from_be_bytes(codec_buf);
    if codec_id != CODEC_H264 {
        return Err(format!("expected h264 stream, got 0x{codec_id:08x}"));
    }
    Ok(name)
}

/// Encodes a Session metadata event for the binary Tauri channel:
/// `[type=1 (u8)][width (u32 LE)][height (u32 LE)]`.
pub fn encode_session_msg(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(9);
    out.push(1);
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out
}

/// Encodes a Frame packet event for the binary Tauri channel:
/// `[type=2 (u8)][flags (u8)][pts_us (u64 LE)][rust_recv_ms (f64 LE)][payload]`.
pub fn encode_frame_msg(
    config: bool,
    key_frame: bool,
    pts_us: u64,
    rust_recv_ms: f64,
    payload: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(18 + payload.len());
    out.push(2);
    let mut flags = 0u8;
    if config {
        flags |= 1;
    }
    if key_frame {
        flags |= 2;
    }
    out.push(flags);
    out.extend_from_slice(&pts_us.to_le_bytes());
    out.extend_from_slice(&rust_recv_ms.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_session_config_key_and_delta() {
        let mut h = [0u8; 12];
        h[0..4].copy_from_slice(&0x8000_0001u32.to_be_bytes());
        h[4..8].copy_from_slice(&720u32.to_be_bytes());
        h[8..12].copy_from_slice(&1600u32.to_be_bytes());
        assert_eq!(
            parse_header(&h).unwrap(),
            StreamHeader::Session {
                width: 720,
                height: 1600,
                client_resize: true
            }
        );

        let mut cfg = [0u8; 12];
        cfg[0..8].copy_from_slice(&PACKET_FLAG_CONFIG.to_be_bytes());
        cfg[8..12].copy_from_slice(&28u32.to_be_bytes());
        assert_eq!(
            parse_header(&cfg).unwrap(),
            StreamHeader::Frame {
                pts_us: 0,
                config: true,
                key_frame: false,
                size: 28
            }
        );

        let mut key = [0u8; 12];
        key[0..8].copy_from_slice(&(5000u64 | PACKET_FLAG_KEY_FRAME).to_be_bytes());
        key[8..12].copy_from_slice(&1024u32.to_be_bytes());
        assert_eq!(
            parse_header(&key).unwrap(),
            StreamHeader::Frame {
                pts_us: 5000,
                config: false,
                key_frame: true,
                size: 1024
            }
        );
    }

    #[test]
    fn rejects_bad_session_and_frame_headers() {
        let mut bad_dim = [0u8; 12];
        bad_dim[0..4].copy_from_slice(&0x8000_0000u32.to_be_bytes());
        bad_dim[4..8].copy_from_slice(&0u32.to_be_bytes());
        bad_dim[8..12].copy_from_slice(&1600u32.to_be_bytes());
        assert!(parse_header(&bad_dim).is_err());

        let zero_size = [0u8; 12];
        assert!(parse_header(&zero_size).is_err());

        let mut huge = [0u8; 12];
        huge[8..12].copy_from_slice(&(MAX_PACKET_SIZE + 1).to_be_bytes());
        assert!(parse_header(&huge).is_err());
    }
}
