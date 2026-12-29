use std::io::Cursor;

use matroska_demuxer::{Frame, MatroskaFile, TrackType as Kind};
use mkv_element::{io::blocking_impl::*, prelude::*};
use volumetric_core::{Fps, MAGIC, Packet, VERSION, check_sequence};

use crate::{Context, Error, Result, vp9};

const VIDEO_TRACK: u64 = 1;
const GEOMETRY_TRACK: u64 = 3;
/// FFmpeg skips metadata tracks unless the codec ID starts with D or S.
const GEOMETRY_CODEC: &str = "D_VOLUMETRIC/GEOMETRY";
const VIDEO_CODEC: &str = "V_VP9";
const APP: &str = "volumetric-player";

#[derive(Clone, Debug, PartialEq)]
pub struct VideoPacket {
    pub key: bool,
    pub data: Vec<u8>,
}

/// A clip read from a `.mkv` file. Entry `n` of both lists belongs to frame `n`.
#[derive(Debug)]
pub struct Clip {
    pub fps: Fps,
    pub width: u32,
    pub height: u32,
    pub video: Vec<VideoPacket>,
    pub geometry: Vec<Packet>,
}

/// The video of a WebM or Matroska file, ready to be packed.
pub struct SourceVideo {
    pub width: u32,
    pub height: u32,
    pub has_audio: bool,
    packets: Vec<(u64, VideoPacket)>,
    track: TrackEntry,
}

impl SourceVideo {
    pub fn frame_count(&self) -> usize {
        self.packets.len()
    }
}

/// Some writers end text fields with zero bytes, which is legal padding.
fn trimmed(text: &str) -> &str {
    text.trim_end_matches('\0')
}

fn size_of(track: &matroska_demuxer::TrackEntry) -> Result<(u32, u32)> {
    let v = track
        .video()
        .ok_or_else(|| Error::new("the video track has no picture size"))?;
    let side = |n: std::num::NonZeroU64| u32::try_from(n.get()).ok().filter(|n| *n <= 16_384);
    side(v.pixel_width())
        .zip(side(v.pixel_height()))
        .ok_or_else(|| Error::new("the video picture is too large"))
}

pub fn read_source_video(bytes: &[u8]) -> Result<SourceVideo> {
    let mut mkv = MatroskaFile::open(Cursor::new(bytes)).context("cannot read the video file")?;
    let videos: Vec<_> = mkv.tracks().iter().filter(|t| t.track_type() == Kind::Video).collect();
    let [video] = videos[..] else {
        return Err(Error::new(format!("expected one video track, found {}", videos.len())));
    };
    if trimmed(video.codec_id()) != VIDEO_CODEC {
        return Err(Error::new(format!(
            "the video must be VP9, not {}",
            trimmed(video.codec_id())
        )));
    }
    let number = video.track_number().get();
    let (width, height) = size_of(video)?;
    let has_audio = mkv.tracks().iter().any(|t| t.track_type() == Kind::Audio);

    let (mut frame, mut packets) = (Frame::default(), vec![]);
    while mkv.next_frame(&mut frame).context("cannot read the video file")? {
        if frame.track == number {
            let key = frame.is_keyframe == Some(true);
            packets.push((
                frame.timestamp,
                VideoPacket {
                    key,
                    data: std::mem::take(&mut frame.data),
                },
            ));
        }
    }
    if packets.first().and_then(|(_, p)| vp9::profile(&p.data)) != Some(0) {
        return Err(Error::new("the video must be 8-bit 4:2:0 (VP9 profile 0)"));
    }

    // Copy the source's own description of the track, which keeps its colour settings.
    let track = read_tracks(bytes)?
        .track_entry
        .into_iter()
        .find(|t| *t.track_number == number);
    let track = track.ok_or_else(|| Error::new("the video track has no description"))?;
    Ok(SourceVideo {
        width,
        height,
        has_audio,
        packets,
        track,
    })
}

/// Finds the track list. It skips the media, so files of unknown length (streamed ones) work too.
fn read_tracks(bytes: &[u8]) -> Result<Tracks> {
    let mut cur = Cursor::new(bytes);
    let what = "cannot read the video file";
    let ebml = Header::read_from(&mut cur).context(what)?;
    Ebml::read_element(&ebml, &mut cur).context(what)?;
    Header::read_from(&mut cur).context(what)?; // the segment, which holds everything else
    loop {
        let header = Header::read_from(&mut cur).context(what)?;
        if header.id == Tracks::ID {
            return Tracks::read_element(&header, &mut cur).context(what);
        }
        cur.set_position(cur.position().saturating_add(*header.size));
    }
}

/// Joins video and geometry. Fails unless both have exactly the same frames.
pub fn write_clip(fps: Fps, video: &SourceVideo, geometry: &[Packet]) -> Result<Vec<u8>> {
    check_sequence(geometry).context("bad geometry")?;
    if video.packets.len() != geometry.len() {
        let (v, g) = (video.packets.len(), geometry.len());
        return Err(Error::new(format!("the video has {v} frames but there are {g} meshes")));
    }
    if !video.packets[0].1.key {
        return Err(Error::new("the video does not start with a keyframe"));
    }
    for (n, (ms, _)) in video.packets.iter().enumerate() {
        if fps.ms_to_frame(*ms) != Some(n as u32) {
            let rate = fps.as_f64();
            return Err(Error::new(format!(
                "video frame {n} is at {ms} ms, which does not fit a constant {rate} fps"
            )));
        }
    }

    let mut picture = video.track.clone();
    picture.track_number = TrackNumber(VIDEO_TRACK);
    picture.track_uid = TrackUid(VIDEO_TRACK);
    let duration = 1_000_000_000 * fps.den() as u64 / fps.num() as u64;
    let mesh = TrackEntry {
        track_number: TrackNumber(GEOMETRY_TRACK),
        track_uid: TrackUid(GEOMETRY_TRACK),
        track_type: TrackType(33),
        codec_id: CodecId(GEOMETRY_CODEC.into()),
        codec_private: Some(CodecPrivate(private_data(fps).into())),
        name: Some(Name("Geometry".into())),
        flag_lacing: FlagLacing(0),
        default_duration: Some(DefaultDuration(duration)),
        ..Default::default()
    };
    let tracks = Tracks {
        track_entry: vec![picture, mesh],
        ..Default::default()
    };
    let info = Info {
        duration: Some(Duration(fps.frame_to_ms(geometry.len() as u32) as f64)),
        muxing_app: MuxingApp(APP.into()),
        writing_app: WritingApp(APP.into()),
        ..Default::default()
    };

    // One cluster per video keyframe, with the two packets of a frame side by side.
    let mut clusters: Vec<(u64, Vec<u8>)> = vec![];
    for (n, ((_, v), g)) in video.packets.iter().zip(geometry).enumerate() {
        let ms = fps.frame_to_ms(n as u32);
        let full = clusters.last().is_some_and(|(start, _)| ms - start > i16::MAX as u64);
        if v.key || full {
            clusters.push((ms, encoded(&Timestamp(ms))?));
        }
        let (start, body) = clusters.last_mut().expect("the first frame is a keyframe");
        body.extend(block(VIDEO_TRACK, ms - *start, v.key, &v.data)?);
        let packet = g.encode().context("bad geometry")?;
        body.extend(block(GEOMETRY_TRACK, ms - *start, g.is_keyframe(), &packet)?);
    }
    let clusters: Vec<_> = clusters
        .into_iter()
        .map(|(ms, body)| (ms, element(&[0x1F, 0x43, 0xB6, 0x75], &body)))
        .collect();

    // The index goes first, so a web player gets it early. Its own size moves the
    // clusters it points at, so repeat until the positions settle.
    let head = [encoded(&info)?, encoded(&tracks)?].concat();
    let mut cues = vec![];
    loop {
        let mut position = (head.len() + cues.len()) as u64;
        let mut points = vec![];
        for (ms, cluster) in &clusters {
            points.push(CuePoint {
                cue_time: CueTime(*ms),
                cue_track_positions: vec![CueTrackPositions {
                    cue_track: CueTrack(VIDEO_TRACK),
                    cue_cluster_position: CueClusterPosition(position),
                    ..Default::default()
                }],
                ..Default::default()
            });
            position += cluster.len() as u64;
        }
        // Larger positions never encode shorter, so the size only grows and this ends.
        let next = encoded(&Cues {
            cue_point: points,
            ..Default::default()
        })?;
        let settled = next == cues;
        cues = next;
        if settled {
            break;
        }
    }

    let ebml = Ebml {
        ebml_max_id_length: EbmlMaxIdLength(4),
        ebml_max_size_length: EbmlMaxSizeLength(8),
        doc_type: Some(DocType("matroska".into())),
        doc_type_version: Some(DocTypeVersion(4)),
        doc_type_read_version: Some(DocTypeReadVersion(2)),
        ..Default::default()
    };
    let mut body = [head, cues].concat();
    for (_, cluster) in clusters {
        body.extend(cluster);
    }
    Ok([encoded(&ebml)?, element(&[0x18, 0x53, 0x80, 0x67], &body)].concat())
}

fn encoded(e: &impl WriteTo) -> Result<Vec<u8>> {
    let mut out = vec![];
    e.write_to(&mut out).context("cannot write the clip")?;
    Ok(out)
}

/// One EBML element with an eight-byte size.
fn element(id: &[u8], body: &[u8]) -> Vec<u8> {
    [id, &(body.len() as u64 | 1 << 56).to_be_bytes(), body].concat()
}

fn block(track: u64, offset_ms: u64, key: bool, data: &[u8]) -> Result<Vec<u8>> {
    let offset = i16::try_from(offset_ms).context("the video keyframes are too far apart")?;
    let mut b = vec![0x80 | track as u8];
    b.extend(offset.to_be_bytes());
    b.push(if key { 0x80 } else { 0 });
    b.extend(data);
    encoded(&SimpleBlock(b.into()))
}

fn private_data(fps: Fps) -> Vec<u8> {
    [
        &MAGIC[..],
        &VERSION.to_le_bytes(),
        &[0, 0],
        &fps.num().to_le_bytes(),
        &fps.den().to_le_bytes(),
    ]
    .concat()
}

fn read_private_data(bytes: &[u8]) -> Result<Fps> {
    let word = |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    if bytes.len() != 16 || bytes[..4] != MAGIC {
        return Err(Error::new("the geometry track has no valid description"));
    }
    if word(4) != VERSION as u32 {
        return Err(Error::new("the geometry track uses an unsupported version"));
    }
    Fps::new(word(8), word(12)).ok_or_else(|| Error::new("the clip has an invalid frame rate"))
}

/// Reads an untrusted clip, and checks every rule in the format notes.
pub fn read_clip(bytes: &[u8]) -> Result<Clip> {
    let mut mkv = MatroskaFile::open(Cursor::new(bytes)).context("cannot read the clip")?;
    let find = |kind: Kind, codec: &str| {
        let mut found = mkv
            .tracks()
            .iter()
            .filter(|t| t.track_type() == kind && trimmed(t.codec_id()) == codec);
        match (found.next(), found.next()) {
            (Some(t), None) => Ok(t),
            _ => Err(Error::new(format!("the clip needs exactly one {codec} track"))),
        }
    };
    let video_track = find(Kind::Video, VIDEO_CODEC)?;
    let geometry_track = find(Kind::Metadata, GEOMETRY_CODEC)?;
    let (width, height) = size_of(video_track)?;
    let fps = read_private_data(geometry_track.codec_private().unwrap_or_default())?;
    let duration = mkv.info().duration();
    let (video_id, geometry_id) = (video_track.track_number().get(), geometry_track.track_number().get());

    let (mut frame, mut video, mut geometry) = (Frame::default(), vec![], vec![]);
    while mkv.next_frame(&mut frame).context("cannot read the clip")? {
        let next = if frame.track == video_id {
            video.len()
        } else if frame.track == geometry_id {
            geometry.len()
        } else {
            continue;
        };
        if fps.ms_to_frame(frame.timestamp) != Some(next as u32) {
            return Err(Error::new(format!(
                "track {} has a gap before {} ms",
                frame.track, frame.timestamp
            )));
        }
        let key = frame.is_keyframe == Some(true);
        if frame.track == video_id {
            video.push(VideoPacket {
                key,
                data: std::mem::take(&mut frame.data),
            });
        } else {
            let p = Packet::decode(&frame.data).context(&format!("geometry at {} ms", frame.timestamp))?;
            if p.is_keyframe() != key {
                return Err(Error::new(format!("frame {next} is marked wrongly as a keyframe")));
            }
            geometry.push(p);
        }
    }
    check_sequence(&geometry).context("bad geometry")?;
    if video.len() != geometry.len() {
        return Err(Error::new(format!(
            "the clip has {} pictures but {} meshes",
            video.len(),
            geometry.len()
        )));
    }
    // Without this, a download that stopped between two clusters would look like a shorter clip.
    if duration != Some(fps.frame_to_ms(video.len() as u32) as f64) {
        return Err(Error::new(
            "the clip is incomplete: its length does not match its stated duration",
        ));
    }
    if !video[0].key || vp9::profile(&video[0].data) != Some(0) {
        return Err(Error::new("the video does not start with an 8-bit 4:2:0 keyframe"));
    }
    Ok(Clip {
        fps,
        width,
        height,
        video,
        geometry,
    })
}
