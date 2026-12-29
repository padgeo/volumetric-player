//! Milestone 0, test 1: can a Matroska file carry our own geometry track?
//! Usage: track <source.webm> <out.mkv> <geometry.bin>
//! Takes VP9 + Opus from the source, adds a metadata track, then reads everything back.
use std::{error::Error, fs, io::Cursor};

use matroska_demuxer::{Frame, MatroskaFile};
use mkv_element::{ClusterBlock, io::blocking_impl::*, prelude::*};

const FPS: u64 = 30;
const GEOMETRY_TRACK: u64 = 3;
/// FFmpeg skips metadata tracks unless the codec ID starts with D or S.
const CODEC_ID: &str = "D_VOLUMETRIC/GEOMETRY";
const CODEC_PRIVATE: &[u8] = b"VGEO\x01";
/// Lengths of keyframe groups, including the awkward runs seen in the real capture.
const GROUPS: [u64; 8] = [1, 1, 2, 3, 1, 44, 7, 31];

#[derive(Clone, PartialEq)]
struct Packet { track: u64, ms: u64, key: bool, data: Vec<u8>, trim_ns: Option<i64> }

fn read(bytes: &[u8]) -> Result<Vec<Packet>, Box<dyn Error>> {
    let mut file = MatroskaFile::open(Cursor::new(bytes))?;
    let (mut frame, mut out) = (Frame::default(), vec![]);
    while file.next_frame(&mut frame)? {
        out.push(Packet { track: frame.track, ms: frame.timestamp, key: frame.is_keyframe == Some(true), data: std::mem::take(&mut frame.data), trim_ns: None });
    }
    Ok(out)
}

/// matroska-demuxer does not expose end trimming, so read it with mkv-element.
fn read_trims(source: &[u8], packets: &mut [Packet]) -> Result<(), Box<dyn Error>> {
    for cluster in segment(source)?.cluster {
        for b in &cluster.blocks {
            let ClusterBlock::Group(g) = b else { continue };
            let Some(trim) = &g.discard_padding else { continue };
            let track = (g.block[0] & 0x7F) as u64;
            let ms = (*cluster.timestamp as i64 + i16::from_be_bytes([g.block[1], g.block[2]]) as i64) as u64;
            let p = packets.iter_mut().find(|p| (p.track, p.ms) == (track, ms)).ok_or("trimmed packet not found")?;
            p.trim_ns = Some(**trim);
        }
    }
    Ok(())
}

fn segment(source: &[u8]) -> Result<Segment, Box<dyn Error>> {
    let mut cur = Cursor::new(source);
    let ebml = Header::read_from(&mut cur)?;
    Ebml::read_element(&ebml, &mut cur)?;
    let header = Header::read_from(&mut cur)?;
    Ok(Segment::read_element(&header, &mut cur)?)
}

fn geometry() -> Vec<Packet> {
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let (mut out, mut n) = (vec![], 0u64);
    for len in GROUPS {
        let keyframe = n;
        for _ in 0..len {
            let size = if n == keyframe { 149_000 } else { 89_000 } + (n * 37 % 900) as usize;
            let mut data = [n.to_le_bytes(), keyframe.to_le_bytes()].concat();
            while data.len() < size {
                seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17;
                data.extend(seed.to_le_bytes());
            }
            out.push(Packet { track: GEOMETRY_TRACK, ms: (n * 1000 + FPS / 2) / FPS, key: n == keyframe, data, trim_ns: None });
            n += 1;
        }
    }
    out
}

/// One EBML element with an eight-byte size.
fn element(id: &[u8], body: &[u8]) -> Vec<u8> {
    [id, &(body.len() as u64 | 1 << 56).to_be_bytes(), body].concat()
}

fn block(p: &Packet, cluster_ms: u64) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut b = vec![0x80 | p.track as u8];
    b.extend(i16::try_from(p.ms - cluster_ms)?.to_be_bytes());
    b.push(if p.key && p.trim_ns.is_none() { 0x80 } else { 0 });
    b.extend(&p.data);
    let Some(ns) = p.trim_ns else { return encoded(&SimpleBlock(b.into())) };
    // Only a BlockGroup can say "drop the last N ns", which Opus needs on its final packet.
    // Written by hand: mkv-element 0.4.0 drops the sign byte of positive signed values.
    let group = [element(&[0xA1], &b), element(&[0x75, 0xA2], &ns.to_be_bytes())].concat();
    Ok(element(&[0xA0], &group))
}

fn encoded(e: &impl WriteTo) -> Result<Vec<u8>, Box<dyn Error>> { let mut b = vec![]; e.write_to(&mut b)?; Ok(b) }

fn mux(source: &[u8], packets: &[Packet]) -> Result<Vec<u8>, Box<dyn Error>> {
    // Copy the source's own track descriptions, so codec settings survive untouched.
    let mut tracks = segment(source)?.tracks.ok_or("source has no tracks")?;
    tracks.void = None;
    tracks.crc32 = None;
    tracks.track_entry.push(TrackEntry {
        track_number: TrackNumber(GEOMETRY_TRACK), track_uid: TrackUid(GEOMETRY_TRACK),
        track_type: TrackType(33), codec_id: CodecId(CODEC_ID.into()),
        codec_private: Some(CodecPrivate(CODEC_PRIVATE.into())), name: Some(Name("Geometry".into())),
        flag_lacing: FlagLacing(0), default_duration: Some(DefaultDuration(1_000_000_000 / FPS)),
        ..Default::default()
    });

    let ebml = Ebml {
        ebml_max_id_length: EbmlMaxIdLength(4), ebml_max_size_length: EbmlMaxSizeLength(8),
        doc_type: Some(DocType("matroska".into())), doc_type_version: Some(DocTypeVersion(4)),
        doc_type_read_version: Some(DocTypeReadVersion(2)), ..Default::default()
    };
    let end = packets.iter().map(|p| p.ms).max().unwrap_or(0) + 1000 / FPS;
    let info = Info {
        duration: Some(Duration(end as f64)), muxing_app: MuxingApp("volumetric spike".into()),
        writing_app: WritingApp("volumetric spike".into()), ..Default::default()
    };

    // One cluster per video keyframe. Within a cluster, packets are in time order.
    let mut clusters: Vec<(u64, Vec<&Packet>)> = vec![];
    for p in packets {
        if clusters.is_empty() || (p.track == 1 && p.key) { clusters.push((p.ms, vec![])); }
        clusters.last_mut().unwrap().1.push(p);
    }
    let mut bodies = vec![];
    for (ms, ps) in &clusters {
        let mut body = encoded(&Timestamp(*ms))?;
        for p in ps { body.extend(block(p, *ms)?); }
        bodies.push(element(&[0x1F, 0x43, 0xB6, 0x75], &body));
    }

    // The index goes before the media, so a web player gets it in the first request.
    // Its own size moves the clusters, so repeat until the positions settle.
    let head = [encoded(&info)?, encoded(&tracks)?].concat();
    let mut cues = vec![];
    for _ in 0..10 {
        let mut pos = (head.len() + cues.len()) as u64;
        let points = clusters.iter().zip(&bodies).map(|((ms, _), body)| {
            let point = CuePoint { cue_time: CueTime(*ms), cue_track_positions: vec![CueTrackPositions {
                cue_track: CueTrack(1), cue_cluster_position: CueClusterPosition(pos), ..Default::default() }], ..Default::default() };
            pos += body.len() as u64;
            point
        }).collect();
        let next = encoded(&Cues { cue_point: points, ..Default::default() })?;
        let settled = next == cues;
        cues = next;
        if settled { break; }
    }
    let body = [vec![head, cues], bodies].concat().concat();
    Ok([encoded(&ebml)?, element(&[0x18, 0x53, 0x80, 0x67], &body)].concat())
}

/// The first packet of one track at or after a time.
fn first(mkv: &mut MatroskaFile<Cursor<&Vec<u8>>>, ms: u64, track: u64) -> Result<Frame, Box<dyn Error>> {
    mkv.seek(ms)?;
    let mut f = Frame::default();
    while mkv.next_frame(&mut f)? {
        if f.track == track { return Ok(f); }
    }
    Err(format!("no packet for track {track} after {ms} ms").into())
}

fn main() -> Result<(), Box<dyn Error>> {
    let a: Vec<String> = std::env::args().collect();
    let source = fs::read(&a[1])?;
    let mut input = read(&source)?;
    read_trims(&source, &mut input)?;
    let geo = geometry();
    fs::write(&a[3], geo.iter().flat_map(|p| p.data.clone()).collect::<Vec<u8>>())?;
    input.extend(geo);
    input.sort_by_key(|p| (p.ms, p.track)); // stable, so each track keeps its own order

    let file = mux(&source, &input)?;
    fs::write(&a[2], &file)?;

    // 1. Every packet comes back identical.
    let mut back = read(&file)?;
    read_trims(&file, &mut back)?;
    assert_eq!(back.len(), input.len(), "packet count changed");
    for (i, (a, b)) in input.iter().zip(&back).enumerate() {
        assert!(a == b, "packet {i} changed: {:?} -> {:?}", (a.track, a.ms, a.key, a.data.len(), a.trim_ns), (b.track, b.ms, b.key, b.data.len(), b.trim_ns));
    }
    // 2. Our track is described as intended.
    let mut mkv = MatroskaFile::open(Cursor::new(&file))?;
    let t = mkv.tracks().iter().find(|t| t.track_number().get() == GEOMETRY_TRACK).ok_or("no geometry track")?;
    assert_eq!((t.codec_id().trim_end_matches('\0'), t.codec_private()), (CODEC_ID, Some(CODEC_PRIVATE)));
    // 3. Rounding time to a frame number always gives the number stored in the packet.
    let mut n_geo = 0;
    for p in back.iter().filter(|p| p.track == GEOMETRY_TRACK) {
        assert_eq!((p.ms * FPS + 500) / 1000, u64::from_le_bytes(p.data[..8].try_into()?));
        n_geo += 1;
    }
    // 4. Seeking. The reader lands exactly on the requested time, not on a keyframe, so:
    //    read the target packet, learn its keyframe number, then seek again to that keyframe.
    //    Video uses the last video keyframe at or before the target.
    let ms = |n: u64| (n * 1000 + FPS / 2) / FPS;
    let video_keys: Vec<u64> = input.iter().filter(|p| p.track == 1 && p.key).map(|p| p.ms).collect();
    for n in 0..n_geo {
        let target = first(&mut mkv, ms(n), GEOMETRY_TRACK)?;
        let word = |at: usize| u64::from_le_bytes(target.data[at..at + 8].try_into().unwrap());
        assert_eq!(word(0), n);
        let key = first(&mut mkv, ms(word(8)), GEOMETRY_TRACK)?;
        assert!(key.is_keyframe == Some(true) && key.data[..8] == target.data[8..16], "wrong geometry keyframe for {n}");
        let video_at = *video_keys.iter().rfind(|t| **t <= ms(n)).unwrap();
        let video = first(&mut mkv, video_at, 1)?;
        assert!(video.is_keyframe == Some(true) && video.timestamp == video_at, "wrong video keyframe for {n}");
    }
    println!("PASS round trip: {} packets, {} geometry, {} bytes", back.len(), n_geo, file.len());
    println!("PASS seek: all {n_geo} targets found their geometry and video keyframes");
    Ok(())
}
