//! Hand-authored SMF 1. No dependency on the writer being tested.
pub fn demo() -> Vec<u8> {
    let mut bytes = b"MThd\0\0\0\x06\0\x01\0\x03\x07\x80".to_vec();
    let conductor: &[u8] = &[
        0, 0xff, 0x58, 4, 4, 2, 24, 8, 0, 0xff, 0x51, 3, 7, 0xa1, 0x20, // 500000
        0x8f, 0, 0xff, 0x51, 3, 0x0b, 0x71, 0xb0, // 1920: 750000
        0x8f, 0, 0xff, 0x58, 4, 3, 2, 24, 8, 0, 0xff, 0x51, 3, 6, 0x1a, 0x80, // 3840: 400000
        0x8f, 0, 0xff, 0x2f, 0,
    ];
    let keys: &[u8] = &[
        0, 0xc1, 8, 0, 0xb1, 64, 127, 0x83, 0x2c, 0x91, 60,
        88, // 428: chord with running status
        0, 64, 90, 0, 67, 92, 0x83, 0x60, 0x81, 60, 40, 0, 64, 44, 0, 67, 50, 0, 0xb1, 64, 0, 0,
        0xff, 0x70, 3, 1, 2, 3, 0, 0xf0, 4, 0x7d, 1, 2, 0xf7, 0x86, 0x22, 0x91, 72,
        100, // 1710
        0x83, 0x60, 72, 0, 0x81, 0x54, 0x91, 69, 77, // 2402
        0x83, 0, 0x81, 69, 12, 0x97, 0x1e, 0xff, 0x2f, 0,
    ];
    let drums: &[u8] = &[
        0, 0x99, 36, 110, 120, 36, 0, 0x8e, 8, 38, 95, 120, 38, 0, 0x8e, 8, 42, 90, 120, 42, 0,
        0x8e, 8, 0xff, 0x2f, 0,
    ];
    for track in [conductor, keys, drums] {
        bytes.extend(b"MTrk");
        bytes.extend((track.len() as u32).to_be_bytes());
        bytes.extend(track);
    }
    bytes
}
