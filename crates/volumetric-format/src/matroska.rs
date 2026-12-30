use std::io::Cursor;

use matroska_demuxer::{Frame, MatroskaFile, TrackType as Kind};
use mkv_element::{io::blocking_impl::*, prelude::*};
use volumetric_core::{Encoder, Fps, Grid, MAGIC, Packet, VERSION, check_sequence};

use crate::{AudioHeader, AudioPacket, Context, Error, Result, opus, vp9};

const VIDEO_TRACK: u64 = 1;
const AUDIO_TRACK: u64 = 2;
const GEOMETRY_TRACK: u64 = 3;
/// FFmpeg skips metadata tracks unless the codec ID starts with D or S.
pub(crate) const GEOMETRY_CODEC: &str = "D_VOLUMETRIC/GEOMETRY";
pub(crate) const AUDIO_CODEC: &str = "A_OPUS";
pub(crate) const VIDEO_CODEC: &str = "V_VP9";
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
    /// Present if the clip has sound. It may be shorter than the clip, but its packets have no gaps.
    pub audio_header: Option<AudioHeader>,
    pub audio: Vec<AudioPacket>,
    /// Size of all geometry packets in the file.
    pub geometry_bytes: usize,
}

/// The video of a WebM or Matroska file, ready to be packed.
pub struct SourceVideo {
    pub width: u32,
    pub height: u32,
    packets: Vec<(u64, VideoPacket)>,
    track: TrackEntry,
    audio: Option<SourceAudio>,
}

struct SourceAudio {
    head: AudioHeader,
    track: TrackEntry,
    packets: Vec<AudioPacket>,
}

impl SourceVideo {
    pub fn frame_count(&self) -> usize {
        self.packets.len()
    }
}

/// Some writers end text fields with zero bytes, which is legal padding.
pub(crate) fn trimmed(text: &str) -> &str {
    text.trim_end_matches('\0')
}

fn size_of(track: &matroska_demuxer::TrackEntry) -> Result<(u32, u32)> {
    let v = track
        .video()
        .ok_or_else(|| Error::new("the video track has no picture size"))?;
    check_side(v.pixel_width().get())
        .zip(check_side(v.pixel_height().get()))
        .ok_or_else(|| Error::new("the video picture has an unusable size"))
}

/// Accepts picture widths and heights that a player could handle.
pub(crate) fn check_side(pixels: u64) -> Option<u32> {
    u32::try_from(pixels).ok().filter(|n| (1..=16_384).contains(n))
}

/// Reads the video, and its sound if `sound` is set and there is any.
pub fn read_source_video(bytes: &[u8], sound: bool) -> Result<SourceVideo> {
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
    let sounds = mkv.tracks().iter().filter(|t| sound && t.track_type() == Kind::Audio);
    let sounds: Vec<_> = sounds.collect();
    if sounds.len() > 1 {
        return Err(Error::new(
            "the video has several sound tracks. Keep one, or use --no-sound",
        ));
    }
    let sound = match sounds.first() {
        Some(t) if trimmed(t.codec_id()) != AUDIO_CODEC => {
            let codec = trimmed(t.codec_id());
            return Err(Error::new(format!(
                "the sound must be Opus, not {codec}. Convert it, or use --no-sound"
            )));
        }
        Some(t) => {
            let head = opus::read_head(t.codec_private().unwrap_or_default())?;
            Some((t.track_number().get(), head))
        }
        None => None,
    };
    let mut blocks = vec![];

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
        } else if sound.is_some_and(|(number, _)| number == frame.track) {
            blocks.push((frame.timestamp, std::mem::take(&mut frame.data)));
        }
    }
    if packets.first().and_then(|(_, p)| vp9::profile(&p.data)) != Some(0) {
        return Err(Error::new("the video must be 8-bit 4:2:0 (VP9 profile 0)"));
    }

    // Copy the source's own description of the track, which keeps its colour settings.
    let mut tracks = read_tracks(bytes)?.track_entry;
    let mut describe = |number: u64| {
        let at = tracks.iter().position(|t| *t.track_number == number);
        at.map(|at| tracks.swap_remove(at))
            .ok_or_else(|| Error::new("a track of the video has no description"))
    };
    let track = describe(number)?;
    let audio = match sound {
        Some((number, head)) => Some(SourceAudio {
            head,
            track: describe(number)?,
            packets: continuous(packets[0].0, blocks)?,
        }),
        None => None,
    };
    Ok(SourceVideo {
        width,
        height,
        packets,
        track,
        audio,
    })
}

/// Frames between two keyframes of a still video. They only matter for jumping to a frame.
const STILL_KEY: usize = 60;

/// A video that shows one picture all the time. `key` is that picture as a VP9 keyframe with BT.709 colours.
pub fn still_video(mut key: Vec<u8>, width: u32, height: u32, frames: usize, fps: Fps) -> Result<SourceVideo> {
    vp9::name_colours(&mut key)?;
    let packet = |n: usize| {
        let key_here = n.is_multiple_of(STILL_KEY);
        let data = if key_here { key.clone() } else { vec![vp9::SHOW_AGAIN] };
        (fps.frame_to_ms(n as u32), VideoPacket { key: key_here, data })
    };
    let colour = Colour {
        matrix_coefficients: MatrixCoefficients(1),
        range: Range(1),
        transfer_characteristics: TransferCharacteristics(1),
        primaries: Primaries(1),
        ..Default::default()
    };
    Ok(SourceVideo {
        width,
        height,
        packets: (0..frames).map(packet).collect(),
        track: TrackEntry {
            track_type: TrackType(1),
            codec_id: CodecId(VIDEO_CODEC.into()),
            flag_lacing: FlagLacing(0),
            video: Some(Video {
                pixel_width: PixelWidth(width as u64),
                pixel_height: PixelHeight(height as u64),
                colour: Some(colour),
                ..Default::default()
            }),
            ..Default::default()
        },
        audio: None,
    })
}

/// Checks that sound starts together with the video and has no gaps, because players only count samples.
fn continuous(video_start: u64, blocks: Vec<(u64, Vec<u8>)>) -> Result<Vec<AudioPacket>> {
    let mut out: Vec<AudioPacket> = vec![];
    for (ms, data) in blocks {
        let p = AudioPacket::new(out.last().map_or(0, AudioPacket::end), data)?;
        if ms.abs_diff(video_start + p.ms()) > 10 {
            return Err(Error::new(format!(
                "the sound starts late or has a gap at {ms} ms. Fill it with FFmpeg's \
                 -af aresample=async=1:first_pts=0, or use --no-sound"
            )));
        }
        out.push(p);
    }
    Ok(out)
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
/// With a grid, the geometry is compressed.
pub fn write_clip(fps: Fps, video: &SourceVideo, geometry: &[Packet], grid: Option<Grid>) -> Result<Vec<u8>> {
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
    let mut entries = vec![picture];
    let mut sound = [].iter().peekable();
    let mut skipped_ms = 0;
    if let Some(audio) = &video.audio {
        let mut track = audio.track.clone();
        track.track_number = TrackNumber(AUDIO_TRACK);
        track.track_uid = TrackUid(AUDIO_TRACK);
        track.flag_lacing = FlagLacing(0);
        entries.push(track);
        sound = audio.packets.iter().peekable();
        // What is heard at a given moment is stored this much later.
        skipped_ms = (audio.head.pre_skip as u64).div_ceil(48);
    }
    entries.push(mesh);
    let tracks = Tracks {
        track_entry: entries,
        ..Default::default()
    };
    let info = Info {
        duration: Some(Duration(fps.frame_to_ms(geometry.len() as u32) as f64)),
        muxing_app: MuxingApp(APP.into()),
        writing_app: WritingApp(APP.into()),
        ..Default::default()
    };

    // One cluster per video keyframe, with the two packets of a frame side by side. The sound that starts
    // during a frame comes just before it, so whoever has a frame also has its sound.
    let mut encoder = grid.map(Encoder::new);
    let mut clusters: Vec<(u64, Vec<u8>)> = vec![];
    for (n, ((_, v), g)) in video.packets.iter().zip(geometry).enumerate() {
        let ms = fps.frame_to_ms(n as u32);
        let full = clusters.last().is_some_and(|(start, _)| ms - start > i16::MAX as u64);
        if v.key || full {
            clusters.push((ms, encoded(&Timestamp(ms))?));
        }
        let (start, body) = clusters.last_mut().expect("the first frame is a keyframe");
        while let Some(p) = sound.next_if(|p| p.ms() < fps.frame_to_ms(n as u32 + 1) + skipped_ms) {
            body.extend(block(AUDIO_TRACK, p.ms() - *start, true, &p.data)?);
        }
        body.extend(block(VIDEO_TRACK, ms - *start, v.key, &v.data)?);
        let packet = match &mut encoder {
            Some(e) => e.encode(g),
            None => g.encode(),
        };
        let packet = packet.context("bad geometry")?;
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

pub(crate) fn read_private_data(bytes: &[u8]) -> Result<Fps> {
    let word = |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    if bytes.len() != 16 || bytes[..4] != MAGIC {
        return Err(Error::new("the geometry track has no valid description"));
    }
    if word(4) != VERSION as u32 {
        return Err(Error::new("the geometry track uses an unsupported version"));
    }
    Fps::new(word(8), word(12)).ok_or_else(|| Error::new("the clip has an invalid frame rate"))
}
