use volumetric_core::*;

fn packet(frame: u32, keyframe: u32, vertices: usize) -> Packet {
    let at = |i: usize, k: f32| [i as f32 * k, frame as f32 - i as f32, 0.5 * k];
    Packet {
        frame,
        keyframe,
        positions: (0..vertices).map(|i| at(i, 0.25)).collect(),
        normals: (0..vertices).map(|i| at(i, -1.0)).collect(),
        topology: (frame == keyframe).then(|| Topology {
            indices: (0..vertices as u32).chain([0, 1, 2]).take(vertices / 3 * 3).collect(),
            uvs: (0..vertices).map(|i| [i as f32 / vertices as f32, 0.75]).collect(),
        }),
    }
}

#[test]
fn packets_survive_a_round_trip() {
    for p in [
        packet(0, 0, 3),
        packet(7, 7, 100),
        packet(8, 7, 100),
        packet(u32::MAX, 0, 5),
    ] {
        assert_eq!(Packet::decode(&p.encode().unwrap()), Ok(p));
    }
}

#[test]
fn layout_matches_the_format_notes() {
    let key = packet(4, 4, 6).encode().unwrap();
    assert_eq!(key.len(), 64 + 6 * 4 + 6 * (8 + 12 + 12));
    assert_eq!(&key[..8], b"VGEO\x01\x00\x01\x00");
    assert_eq!(&key[8..24], [4, 0, 0, 0, 4, 0, 0, 0, 6, 0, 0, 0, 6, 0, 0, 0]);
    assert_eq!(&key[64..72], [0, 0, 0, 0, 1, 0, 0, 0]);
    let next = packet(5, 4, 6).encode().unwrap();
    assert_eq!(next.len(), 64 + 6 * 24);
    assert_eq!(next[6..8], [0, 0]);
}

#[test]
fn bad_headers_are_rejected() {
    let good = packet(2, 2, 6).encode().unwrap();
    let with = |at: usize, bytes: &[u8]| {
        let mut b = good.clone();
        b[at..at + bytes.len()].copy_from_slice(bytes);
        Packet::decode(&b).unwrap_err()
    };
    let max = u32::MAX.to_le_bytes();
    assert_eq!(with(0, b"X"), PacketError::BadMagic);
    assert_eq!(with(4, &[2]), PacketError::UnsupportedVersion(2));
    assert_eq!(with(6, &[3]), PacketError::UnknownFlags(3));
    assert_eq!(with(50, &[1]), PacketError::ReservedNotZero);
    assert_eq!(with(12, &[1]), PacketError::BadKeyframeNumber { frame: 2, keyframe: 1 });
    assert_eq!(with(16, &max), PacketError::BadVertexCount(u32::MAX));
    assert_eq!(with(20, &max), PacketError::BadIndexCount(u32::MAX));
    assert_eq!(with(64, &[6]), PacketError::IndexOutOfRange { index: 6, vertices: 6 });
    assert_eq!(with(good.len() - 4, &f32::NAN.to_le_bytes()), PacketError::NotFinite);
    assert_eq!(with(24, &(-9.0f32).to_le_bytes()), PacketError::WrongBounds);
    assert!(matches!(with(16, &[5]), PacketError::WrongLength { .. }));
    assert!(matches!(with(20, &[4]), PacketError::WrongLength { .. }));
    for n in 0..good.len() {
        assert!(Packet::decode(&good[..n]).is_err());
    }
}

/// Random damage must give an error or a packet that obeys every rule. It must never panic.
#[test]
fn damaged_packets_never_panic() {
    let originals = [packet(2, 2, 9).encode().unwrap(), packet(3, 2, 9).encode().unwrap()];
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    let mut accepted = 0;
    for round in 0..200_000 {
        let mut b = originals[round % 2].clone();
        for _ in 0..1 + random() % 4 {
            let limit = if random() % 2 == 0 { HEADER_LEN } else { b.len() };
            let at = random() % limit;
            b[at] = random() as u8;
        }
        if random() % 8 == 0 {
            b.truncate(random() % b.len());
        }
        if let Ok(p) = Packet::decode(&b) {
            assert_eq!(Packet::decode(&p.encode().unwrap()), Ok(p));
            accepted += 1;
        }
    }
    assert!(accepted > 0, "the test never reached a valid packet");
}

#[test]
fn sequences_must_be_complete_and_consistent() {
    let good = vec![
        packet(0, 0, 6),
        packet(1, 0, 6),
        packet(2, 2, 9),
        packet(3, 3, 6),
        packet(4, 3, 6),
    ];
    assert_eq!(check_sequence(&good), Ok(()));
    let with = |at: usize, p: Packet| {
        let mut s = good.clone();
        s[at] = p;
        check_sequence(&s).unwrap_err()
    };
    assert_eq!(check_sequence(&[]), Err(TopologyError::Empty));
    assert_eq!(
        with(1, packet(2, 0, 6)),
        TopologyError::WrongFrame { expected: 1, found: 2 }
    );
    assert_eq!(
        with(4, packet(4, 2, 9)),
        TopologyError::WrongKeyframe {
            frame: 4,
            expected: 3,
            found: 2
        }
    );
    assert_eq!(
        with(1, packet(1, 0, 5)),
        TopologyError::VertexCountChanged {
            frame: 1,
            keyframe: 6,
            found: 5
        }
    );
}
