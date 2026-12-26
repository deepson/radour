//! Two independent tracks on the same channel, with overlapping C4s.
pub fn pedal_demo() -> Vec<u8> {
    let mut bytes = b"MThd\0\0\0\x06\0\x01\0\x02\x01\xe0".to_vec();
    #[rustfmt::skip]
    let keys: &[u8] = &[
        0,0xff,0x51,3,7,0xa1,0x20,
        0,0xb2,64,23,
        0,0xb3,64,99,
        0,0x92,60,55,
        10,60,65,
        0,67,75,
        0,0x93,60,88,
        10,0x82,60,30, // 20: first release precedes the original CC64
        0,0xb2,64,0,
        0,1,80,
        10,0x92,60,0,
        0,0x82,67,31,
        0,0x83,60,32,
        0,0xff,0x70,3,0x13,0x80,0xff,
        0,0xf0,4,0x7d,1,2,0xf7,
        10,0x92,60,90,
        10,0xb2,64,63,
        0,64,7,
        10,0x82,60,40,
        0,0xb2,7,100,
        20,0xb3,64,0,
        40,0xff,0x2f,0, // 120
    ];
    let other: &[u8] = &[
        0, 0xb2, 64, 100, 0, 0x92, 60, 10, 40, 60, 0, 60, 0xb2, 64, 0, 20, 255, 47, 0,
    ];
    for track in [keys, other] {
        bytes.extend(b"MTrk");
        bytes.extend((track.len() as u32).to_be_bytes());
        bytes.extend(track);
    }
    bytes
}
