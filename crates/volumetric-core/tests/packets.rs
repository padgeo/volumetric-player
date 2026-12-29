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

fn decode(bytes: &[u8]) -> Result<Packet, PacketError> {
    Decoder::default().decode(bytes)
}

#[test]
fn packets_survive_a_round_trip() {
    for p in [
        packet(0, 0, 3),
        packet(7, 7, 100),
        packet(8, 7, 100),
        packet(u32::MAX, 0, 5),
    ] {
        assert_eq!(decode(&p.encode().unwrap()), Ok(p));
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
        decode(&b).unwrap_err()
    };
    let max = u32::MAX.to_le_bytes();
    assert_eq!(with(0, b"X"), PacketError::BadMagic);
    assert_eq!(with(4, &[2]), PacketError::UnsupportedVersion(2));
    assert_eq!(with(6, &[5]), PacketError::UnknownFlags(5));
    assert_eq!(with(50, &[1]), PacketError::ReservedNotZero);
    assert_eq!(with(12, &[1]), PacketError::BadKeyframeNumber { frame: 2, keyframe: 1 });
    assert_eq!(with(16, &max), PacketError::BadVertexCount(u32::MAX));
    assert_eq!(with(20, &max), PacketError::BadIndexCount(u32::MAX));
    assert_eq!(with(64, &[6]), PacketError::IndexOutOfRange { index: 6, vertices: 6 });
    assert_eq!(with(good.len() - 4, &f32::NAN.to_le_bytes()), PacketError::NotFinite);
    assert_eq!(with(24, &(-9.0f32).to_le_bytes()), PacketError::WrongBounds);
    assert!(matches!(with(16, &[5]), PacketError::WrongLength { .. }));
    assert!(matches!(with(20, &[3]), PacketError::WrongLength { .. }));
    assert_eq!(with(20, &[4]), PacketError::BadIndexCount(4));
    for n in 0..good.len() {
        assert!(decode(&good[..n]).is_err());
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
        if let Ok(p) = decode(&b) {
            assert_eq!(decode(&p.encode().unwrap()), Ok(p));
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

/// Three compressed frames of a bumpy sheet, and what they were made from.
fn compressed(bits: u32) -> (Vec<Packet>, Vec<Vec<u8>>) {
    let side = 9u32;
    let sheet = |frame: u32| {
        let points = (0..side * side).map(|i| [(i % side) as f32 / 8.0, (i / side) as f32 / 8.0]);
        let height = |x: f32, y: f32| ((x * 5.0 + frame as f32 * 0.3).sin() + y) * 0.4 - 7.0;
        let corners = (0..side - 1).flat_map(|r| (0..side - 1).map(move |c| r * side + c));
        Packet {
            frame,
            keyframe: 4,
            positions: points.clone().map(|[x, y]| [x, height(x, y), y]).collect(),
            // Every direction, including both poles and the folds between the octants.
            normals: points
                .clone()
                .map(|[x, y]| {
                    let (a, b) = (x * std::f32::consts::TAU, y * std::f32::consts::PI);
                    [a.cos() * b.sin(), a.sin() * b.sin(), b.cos()]
                })
                .collect(),
            topology: (frame == 4).then(|| Topology {
                indices: corners
                    .flat_map(|a| [a, a + side, a + 1, a + 1, a + side, a + side + 1])
                    .collect(),
                uvs: points.collect(),
            }),
        }
    };
    let packets: Vec<_> = (4..7).map(sheet).collect();
    let mut encoder = Encoder::new(Grid::fit(&packets, bits));
    let bytes = packets.iter().map(|p| encoder.encode(p).unwrap()).collect();
    (packets, bytes)
}

/// Each triangle, starting at its smallest index. That keeps its direction.
fn triangles(p: &Packet) -> Vec<[u32; 3]> {
    let turn = |t: &[u32; 3]| {
        let mut t = *t;
        while t[0] != t[0].min(t[1]).min(t[2]) {
            t.rotate_left(1);
        }
        t
    };
    let indices = &p.topology.as_ref().unwrap().indices;
    let mut all: Vec<_> = indices.as_chunks::<3>().0.iter().map(turn).collect();
    all.sort();
    all
}

#[test]
fn compressed_packets_stay_within_the_promised_error() {
    for bits in [10, 14, 16] {
        let (originals, bytes) = compressed(bits);
        let mut decoder = Decoder::default();
        for (p, b) in originals.iter().zip(&bytes) {
            let q = decoder.decode(b).unwrap();
            assert!(b.len() * 2 < p.encode().unwrap().len());
            assert_eq!((q.frame, q.keyframe, q.is_keyframe()), (p.frame, 4, p.frame == 4));
            // Half a step, plus the rounding of floats this far from zero. The clip's longest side is about 1.2.
            let limit = 0.6 / ((1 << bits) - 1) as f32 * 1.02 + 1e-6;
            for (a, b) in p.positions.as_flattened().iter().zip(q.positions.as_flattened()) {
                assert!((a - b).abs() <= limit, "{a} became {b} with {bits} bits");
            }
            for (a, b) in p.normals.iter().zip(&q.normals) {
                let cross = [0, 1, 2].map(|i| a[(i + 1) % 3] * b[(i + 2) % 3] - a[(i + 2) % 3] * b[(i + 1) % 3]);
                let sine = cross.iter().map(|c| c * c).sum::<f32>().sqrt();
                let same_side = (0..3).map(|i| a[i] * b[i]).sum::<f32>() > 0.0;
                assert!(same_side && sine < 0.3f32.to_radians(), "{a:?} became {b:?}");
            }
            if let (Some(a), Some(b)) = (&p.topology, &q.topology) {
                assert_eq!(triangles(p), triangles(&q));
                for (a, b) in a.uvs.as_flattened().iter().zip(b.uvs.as_flattened()) {
                    assert!((a - b).abs() <= 0.51 / 65535.0);
                }
            }
        }
        // Seeking: any frame can be read right after its keyframe.
        let mut fresh = Decoder::default();
        fresh.decode(&bytes[0]).unwrap();
        assert_eq!(fresh.decode(&bytes[2]), decoder.decode(&bytes[2]));
    }
}

#[test]
fn bad_compressed_packets_are_rejected() {
    let (originals, good) = compressed(14);
    let missing = PacketError::KeyframeNotDecoded { frame: 5, keyframe: 4 };
    assert_eq!(decode(&good[1]), Err(missing.clone()));
    let mut after_plain = Decoder::default();
    after_plain.decode(&originals[0].encode().unwrap()).unwrap();
    assert_eq!(after_plain.decode(&good[1]), Err(missing));

    let with = |at: usize, bytes: &[u8]| {
        let mut decoder = Decoder::default();
        decoder.decode(&good[0]).unwrap();
        let mut b = good[1].clone();
        b[at..at + bytes.len()].copy_from_slice(bytes);
        decoder.decode(&b).unwrap_err()
    };
    assert_eq!(with(60, &0f32.to_le_bytes()), PacketError::BadGrid);
    assert_eq!(with(60, &f32::NAN.to_le_bytes()), PacketError::BadGrid);
    assert_eq!(with(60, &1e35f32.to_le_bytes()), PacketError::BadGrid);
    assert_eq!(with(48, &0.5f32.to_le_bytes()), PacketError::BadGrid); // not its keyframe's grid
    assert_eq!(with(24, &(-9.0f32).to_le_bytes()), PacketError::WrongBounds);
    assert_eq!(with(64, &u32::MAX.to_le_bytes()), PacketError::Damaged);
    for packet in &good[..2] {
        for n in 0..packet.len() {
            let mut decoder = Decoder::default();
            decoder.decode(&good[0]).unwrap();
            assert!(decoder.decode(&packet[..n]).is_err());
        }
        assert_eq!(decode(&[&good[0][..], &[0]].concat()), Err(PacketError::Damaged));
    }

    let mut p = originals[0].clone();
    let grid = Grid::fit(&originals, 14);
    p.topology.as_mut().unwrap().uvs[3][1] = 1.5;
    assert_eq!(Encoder::new(grid).encode(&p), Err(PacketError::UvOutOfRange));
    p.positions[0][0] = -1.0;
    assert_eq!(Encoder::new(grid).encode(&p), Err(PacketError::OutsideGrid));
    assert_eq!(
        Encoder::new(grid).encode(&originals[1]),
        Err(PacketError::KeyframeNotDecoded { frame: 5, keyframe: 4 })
    );
}

#[test]
fn damaged_compressed_packets_never_panic() {
    let (_, good) = compressed(14);
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    let mut accepted = 0;
    for round in 0..100_000 {
        let mut decoder = Decoder::default();
        decoder.decode(&good[0]).unwrap();
        let mut b = good[round % 2].clone();
        for _ in 0..1 + random() % 3 {
            let limit = if random() % 4 == 0 { HEADER_LEN + 4 } else { b.len() };
            let at = random() % limit;
            b[at] = random() as u8;
        }
        if random() % 8 == 0 {
            b.truncate(random() % b.len());
        }
        if let Ok(p) = decoder.decode(&b) {
            assert!(p.encode().is_ok(), "accepted a packet that breaks the rules");
            accepted += 1;
        }
    }
    assert!(accepted > 0, "the test never reached a valid packet");
}

#[test]
fn reordering_keeps_the_surface() {
    let (mut packets, _) = compressed(16);
    // A vertex that no triangle uses must survive too.
    for p in &mut packets {
        p.positions.insert(0, [9.0, p.frame as f32, 9.0]);
        p.normals.insert(0, [0.0, 0.0, 1.0]);
        if let Some(t) = &mut p.topology {
            t.uvs.insert(0, [0.0, 1.0]);
            t.indices.iter_mut().for_each(|i| *i += 1);
        }
    }
    let before = packets.clone();
    reorder(&mut packets);
    assert_ne!(before, packets);
    /// Every triangle corner as the numbers that get drawn, in an order that does not depend on the indices.
    fn corners(key: &Packet, p: &Packet) -> Vec<String> {
        let t = key.topology.as_ref().unwrap();
        let corner = |i: u32| {
            format!(
                "{:?}",
                (p.positions[i as usize], p.normals[i as usize], t.uvs[i as usize])
            )
        };
        let mut all: Vec<_> = t
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                let mut c = t.map(corner);
                let first = (0..3).min_by_key(|i| c[*i].clone()).unwrap();
                c.rotate_left(first);
                c.join(" ")
            })
            .collect();
        all.sort();
        all
    }
    for (a, b) in before.iter().zip(&packets) {
        assert_eq!(corners(&before[0], a), corners(&packets[0], b));
        assert_eq!(b.positions.last(), Some(&[9.0, a.frame as f32, 9.0]));
    }
}
