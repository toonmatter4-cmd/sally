//! Integration tests using a fake scrcpy v5.2 phone server over a local TCP socket.
//! Covers split/partial reads, rotation (session meta mid-stream), bad packets,
//! reconnect backoff, and duplicate-loop prevention.

use sally::session::{backoff_secs, SessionManager};
use sally::video::{
    parse_header, read_exact_stoppable, read_stream_preamble, StreamHeader, CODEC_H264,
    DEVICE_NAME_LEN, PACKET_FLAG_CONFIG, PACKET_FLAG_KEY_FRAME,
};
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::AtomicBool;
use std::thread;

fn push_session(out: &mut Vec<u8>, width: u32, height: u32) {
    out.extend_from_slice(&0x8000_0000u32.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
}

fn push_frame(out: &mut Vec<u8>, pts_us: u64, config: bool, key: bool, payload: &[u8]) {
    let mut flags = pts_us;
    if config {
        flags = PACKET_FLAG_CONFIG;
    } else if key {
        flags |= PACKET_FLAG_KEY_FRAME;
    }
    out.extend_from_slice(&flags.to_be_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
}

fn build_v52_fixture() -> Vec<u8> {
    let mut stream = Vec::new();
    // 1. Dummy byte (forward tunnel)
    stream.push(0);
    // 2. 64-byte device name
    let mut name = [0u8; DEVICE_NAME_LEN];
    let src = b"FakeV2502";
    name[..src.len()].copy_from_slice(src);
    stream.extend_from_slice(&name);
    // 3. 4-byte codec ID ("h264")
    stream.extend_from_slice(&CODEC_H264.to_be_bytes());
    // 4. Portrait session meta
    push_session(&mut stream, 720, 1600);
    // 5. SPS/PPS config packet
    push_frame(&mut stream, 0, true, false, &[0, 0, 0, 1, 0x67, 0x42, 0xE0]);
    // 6. Key frame
    push_frame(
        &mut stream,
        16_666,
        false,
        true,
        &[0, 0, 0, 1, 0x65, 0x88, 0x01, 0x02],
    );
    // 7. Delta frame
    push_frame(&mut stream, 33_333, false, false, &[0, 0, 0, 1, 0x41, 0x9A]);
    // 8. Rotation to landscape (session meta mid-stream)
    push_session(&mut stream, 1600, 720);
    // 9. Key frame after rotation
    push_frame(
        &mut stream,
        50_000,
        false,
        true,
        &[0, 0, 0, 1, 0x65, 0x77, 0x03],
    );
    stream
}

/// Reader wrapper that delivers at most `max_chunk` bytes per `read()` call
/// to simulate heavily fragmented TCP/adb reads.
struct FragmentedReader<R> {
    inner: R,
    max_chunk: usize,
}

impl<R: Read> Read for FragmentedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let cap = buf.len().min(self.max_chunk);
        self.inner.read(&mut buf[..cap])
    }
}

#[test]
fn fake_phone_server_replays_v52_with_1byte_reads_and_rotation() {
    let fixture = build_v52_fixture();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let server = thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        // Send in awkward chunks to stress partial reads.
        for chunk in fixture.chunks(7) {
            sock.write_all(chunk).unwrap();
            let _ = sock.flush();
        }
    });

    let tcp = TcpStream::connect(addr).unwrap();
    let mut reader = FragmentedReader {
        inner: tcp,
        max_chunk: 1,
    };
    let stop = AtomicBool::new(false);

    // Dummy byte
    let mut dummy = [0u8; 1];
    assert!(read_exact_stoppable(&mut reader, &mut dummy, &stop).unwrap());
    assert_eq!(dummy[0], 0);

    // Preamble (64-byte name + codec ID)
    let name = read_stream_preamble(&mut reader, &stop).unwrap();
    assert_eq!(name, "FakeV2502");

    // Read all 6 headers in order.
    let mut hdr = [0u8; 12];
    let mut events = Vec::new();
    for _ in 0..6 {
        assert!(read_exact_stoppable(&mut reader, &mut hdr, &stop).unwrap());
        let h = parse_header(&hdr).unwrap();
        if let StreamHeader::Frame { size, .. } = h {
            let mut payload = vec![0u8; size as usize];
            assert!(read_exact_stoppable(&mut reader, &mut payload, &stop).unwrap());
        }
        events.push(h);
    }

    assert_eq!(
        events[0],
        StreamHeader::Session {
            width: 720,
            height: 1600,
            client_resize: false
        }
    );
    assert!(matches!(
        events[1],
        StreamHeader::Frame {
            config: true,
            size: 7,
            ..
        }
    ));
    assert!(matches!(
        events[2],
        StreamHeader::Frame {
            key_frame: true,
            pts_us: 16_666,
            ..
        }
    ));
    assert!(matches!(
        events[3],
        StreamHeader::Frame {
            key_frame: false,
            config: false,
            ..
        }
    ));
    assert_eq!(
        events[4],
        StreamHeader::Session {
            width: 1600,
            height: 720,
            client_resize: false
        }
    );
    assert!(matches!(
        events[5],
        StreamHeader::Frame {
            key_frame: true,
            pts_us: 50_000,
            ..
        }
    ));

    server.join().unwrap();
}

#[test]
fn rejects_wrong_codec_and_truncated_stream() {
    let mut bad_codec = Vec::new();
    bad_codec.extend_from_slice(&[0u8; DEVICE_NAME_LEN]);
    bad_codec.extend_from_slice(b"h265");
    let stop = AtomicBool::new(false);
    let mut cursor = io::Cursor::new(bad_codec);
    assert!(read_stream_preamble(&mut cursor, &stop).is_err());

    let mut truncated = io::Cursor::new(vec![1u8, 2, 3]);
    let mut hdr = [0u8; 12];
    assert!(read_exact_stoppable(&mut truncated, &mut hdr, &stop).is_err());
}

#[test]
fn reconnect_backoff_and_single_loop_guard() {
    let schedule: Vec<u64> = (0..6).map(backoff_secs).collect();
    assert_eq!(schedule, vec![1, 2, 4, 5, 5, 5]);

    let mgr = SessionManager::default();
    let g0 = mgr.active_generation();
    mgr.stop();
    let g1 = mgr.active_generation();
    assert!(g1 > g0);
}
