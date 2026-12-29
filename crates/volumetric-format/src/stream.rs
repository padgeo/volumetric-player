//! Reads a clip while it downloads.
//!
//! This understands only the part of Matroska that the format notes allow. In return it needs no seeking,
//! and hands over each frame as soon as its last byte has arrived.

use volumetric_core::{Decoder, Fps, Packet, SequenceCheck};

use crate::{
    AudioHeader, AudioPacket, Clip, ClipSummary, Context, Error, Extent, Result, VideoPacket,
    matroska::{AUDIO_CODEC, GEOMETRY_CODEC, VIDEO_CODEC, check_side, read_private_data, trimmed},
    opus, vp9,
};

/// Most memory that a clip's geometry may take once decompressed. A small file could otherwise ask for any amount.
const MAX_GEOMETRY: usize = 1 << 30;
/// Larger than any packet that the format allows. Bigger elements are refused, not waited for.
const MAX_ELEMENT: u64 = 1 << 26;

const EBML: u32 = 0x1A45_DFA3;
const SEGMENT: u32 = 0x1853_8067;
const INFO: u32 = 0x1549_A966;
const TRACKS: u32 = 0x1654_AE6B;
const CLUSTER: u32 = 0x1F43_B675;
const TIMESTAMP: u32 = 0xE7;
const SIMPLE_BLOCK: u32 = 0xA3;
const BLOCK_GROUP: u32 = 0xA0;

/// What the start of the file says about the clip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipHeader {
    pub fps: Fps,
    pub frames: usize,
    pub width: u32,
    pub height: u32,
    pub audio: Option<AudioHeader>,
    /// Size of the whole file.
    pub bytes: u64,
}

#[derive(Clone, Copy)]
struct Track {
    number: u64,
    size: Option<(u32, u32)>,
    fps: Option<Fps>,
    audio: Option<AudioHeader>,
}

/// Takes an untrusted `.mkv` file in pieces of any size, and checks every rule in the format notes on the way.
/// After an error, the reader must not be used any more.
#[derive(Default)]
pub struct ClipReader {
    /// Bytes that have arrived but were not used yet.
    buffer: Vec<u8>,
    /// Position in the file of the first byte in `buffer`.
    position: u64,
    /// Bytes to ignore, from an element we do not need.
    skip: u64,
    started: bool,
    segment_end: Option<u64>,
    cluster_end: Option<u64>,
    cluster_ms: Option<u64>,
    duration: Option<f64>,
    video_track: Option<Track>,
    geometry_track: Option<Track>,
    audio_track: Option<Track>,
    header: Option<ClipHeader>,
    expected: Option<Extent>,

    decoder: Decoder,
    check: SequenceCheck,
    video: Vec<VideoPacket>,
    geometry: Vec<Packet>,
    audio: Vec<AudioPacket>,
    geometry_bytes: usize,
    memory: usize,
}

impl ClipReader {
    /// A reader that also refuses clips that do not match what their glTF file says.
    pub fn expecting(extent: Extent) -> Self {
        Self {
            expected: Some(extent),
            ..Self::default()
        }
    }

    /// Known once the start of the file has arrived.
    pub fn header(&self) -> Option<&ClipHeader> {
        self.header.as_ref()
    }

    /// Pictures so far. Entry `n` belongs to frame `n`.
    pub fn video(&self) -> &[VideoPacket] {
        &self.video
    }

    /// Meshes so far. Entry `n` belongs to frame `n`.
    pub fn geometry(&self) -> &[Packet] {
        &self.geometry
    }

    /// Sound so far. When a frame is ready, so is the sound that starts before the next one.
    pub fn audio(&self) -> &[AudioPacket] {
        &self.audio
    }

    /// Frames that have both their picture and their mesh.
    pub fn frames_ready(&self) -> usize {
        self.video.len().min(self.geometry.len())
    }

    pub fn bytes_received(&self) -> u64 {
        self.position + self.buffer.len() as u64
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<()> {
        self.buffer.extend_from_slice(bytes);
        let buffer = std::mem::take(&mut self.buffer);
        let mut rest = &buffer[..];
        while self.step(&mut rest)? {}
        self.buffer = rest.to_vec();
        Ok(())
    }

    /// Checks that nothing is missing. Call this after the last piece.
    pub fn finish(&self) -> Result<()> {
        let complete = self.segment_end == Some(self.position)
            && self
                .header
                .is_some_and(|h| h.frames == self.video.len() && h.frames == self.geometry.len());
        if complete {
            Ok(())
        } else {
            Err(Error::new("the clip is incomplete"))
        }
    }

    pub fn into_clip(self) -> Result<Clip> {
        self.finish()?;
        let header = self.header.ok_or_else(|| Error::new("the clip is incomplete"))?;
        Ok(Clip {
            fps: header.fps,
            width: header.width,
            height: header.height,
            video: self.video,
            geometry: self.geometry,
            audio_header: header.audio,
            audio: self.audio,
            geometry_bytes: self.geometry_bytes,
        })
    }

    /// Uses up one element, or its start. Returns false if that needs more bytes.
    fn step(&mut self, rest: &mut &[u8]) -> Result<bool> {
        if self.skip > 0 {
            let n = self.skip.min(rest.len() as u64);
            self.advance(rest, n);
            self.skip -= n;
            return Ok(n > 0);
        }
        if self.cluster_end == Some(self.position) {
            self.cluster_end = None;
        }
        if self.segment_end == Some(self.position) && !rest.is_empty() {
            return Err(Error::new("the clip has extra data at its end"));
        }
        let Some((id, size, head)) = element(rest)? else {
            return Ok(false);
        };
        let start = self.position + head as u64;
        let end = start
            .checked_add(size)
            .ok_or_else(|| Error::new("the clip is damaged"))?;
        if self.cluster_end.or(self.segment_end).is_some_and(|parent| end > parent) {
            return Err(Error::new("the clip is damaged: its parts overlap"));
        }
        if !self.started && id != EBML {
            return Err(Error::new("this is not a Matroska file"));
        }
        match (id, self.segment_end, self.cluster_end) {
            (EBML, None, _) if !self.started => self.started = true,
            (SEGMENT, None, _) => {
                self.segment_end = Some(end);
                self.advance(rest, head as u64);
                return Ok(true);
            }
            (CLUSTER, Some(_), None) => {
                self.start_media()?;
                (self.cluster_end, self.cluster_ms) = (Some(end), None);
                self.advance(rest, head as u64);
                return Ok(true);
            }
            (INFO | TRACKS, Some(_), None) | (TIMESTAMP | SIMPLE_BLOCK, _, Some(_)) => {
                if size > MAX_ELEMENT {
                    return Err(Error::new("a part of the clip is too large"));
                }
                let Some(body) = rest.get(head..head + size as usize) else {
                    return Ok(false);
                };
                match id {
                    INFO if self.header.is_none() => self.info(body)?,
                    TRACKS if self.header.is_none() => self.tracks(body)?,
                    INFO | TRACKS => {} // repeated copies are legal, and say the same
                    TIMESTAMP => self.cluster_ms = Some(uint(body)?),
                    _ => self.block(body)?,
                }
                self.advance(rest, head as u64 + size);
                return Ok(true);
            }
            (BLOCK_GROUP, _, Some(_)) => {
                return Err(Error::new("the clip uses block groups, which are not supported"));
            }
            _ => {} // not needed, such as the index
        }
        self.advance(rest, head as u64);
        self.skip = size;
        Ok(true)
    }

    fn advance(&mut self, rest: &mut &[u8], n: u64) {
        *rest = &rest[n as usize..];
        self.position += n;
    }

    fn info(&mut self, mut body: &[u8]) -> Result<()> {
        while let Some((id, data)) = child(&mut body)? {
            match id {
                0x2A_D7B1 if uint(data)? != 1_000_000 => {
                    return Err(Error::new("the clip's times are not in milliseconds"));
                }
                0x4489 => {
                    self.duration = match *data {
                        [a, b, c, d] => Some(f32::from_be_bytes([a, b, c, d]) as f64),
                        [a, b, c, d, e, f, g, h] => Some(f64::from_be_bytes([a, b, c, d, e, f, g, h])),
                        _ => return Err(Error::new("the clip has an invalid duration")),
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn tracks(&mut self, mut body: &[u8]) -> Result<()> {
        while let Some((id, mut entry)) = child(&mut body)? {
            if id != 0xAE {
                continue;
            }
            let (mut number, mut kind, mut codec, mut private, mut size, mut encoded) =
                (0, 0, "", &[][..], None, false);
            while let Some((id, data)) = child(&mut entry)? {
                match id {
                    0xD7 => number = uint(data)?,
                    0x83 => kind = uint(data)?,
                    0x86 => codec = trimmed(std::str::from_utf8(data).context("a track has an invalid codec")?),
                    0x63A2 => private = data,
                    0x6D80 => encoded = true,
                    0xE0 => size = Some(picture_size(data)?),
                    _ => {}
                }
            }
            let (slot, fps, audio) = match (kind, codec) {
                (1, VIDEO_CODEC) => (&mut self.video_track, None, None),
                (2, AUDIO_CODEC) => (&mut self.audio_track, None, Some(opus::read_head(private)?)),
                (33, GEOMETRY_CODEC) => (&mut self.geometry_track, Some(read_private_data(private)?), None),
                _ => continue,
            };
            if encoded {
                return Err(Error::new(
                    "the clip's tracks use Matroska compression, which is not supported",
                ));
            }
            if slot
                .replace(Track {
                    number,
                    size,
                    fps,
                    audio,
                })
                .is_some()
            {
                return Err(only_one(codec));
            }
        }
        Ok(())
    }

    /// Everything about the clip must be known before its first frame.
    fn start_media(&mut self) -> Result<()> {
        if self.header.is_some() {
            return Ok(());
        }
        let video = self.video_track.ok_or_else(|| only_one(VIDEO_CODEC))?;
        let geometry = self.geometry_track.ok_or_else(|| only_one(GEOMETRY_CODEC))?;
        let audio = self.audio_track.map(|t| t.number);
        if video.number == geometry.number || audio == Some(video.number) || audio == Some(geometry.number) {
            return Err(Error::new("two tracks have the same number"));
        }
        let (width, height) = video
            .size
            .ok_or_else(|| Error::new("the video track has no picture size"))?;
        let fps = geometry.fps.ok_or_else(|| only_one(GEOMETRY_CODEC))?;
        // The duration tells how many frames to expect, so that a cut-off file is noticed.
        let frames = self
            .duration
            .filter(|ms| *ms > 0.0)
            .and_then(|ms| fps.ms_to_frame(ms as u64).filter(|n| fps.frame_to_ms(*n) as f64 == ms));
        let frames = frames.ok_or_else(|| Error::new("the clip's duration is not a whole number of frames"))?;
        if self.expected.is_some_and(|e| (e.width, e.height) != (width, height)) {
            return Err(mismatch());
        }
        self.header = Some(ClipHeader {
            fps,
            frames: frames as usize,
            width,
            height,
            audio: self.audio_track.and_then(|t| t.audio),
            bytes: self.segment_end.unwrap_or(0),
        });
        Ok(())
    }

    fn block(&mut self, body: &[u8]) -> Result<()> {
        let damaged = || Error::new("the clip has a damaged block");
        let (track, n) = vint(body, false)?.ok_or_else(damaged)?;
        let (&[a, b, flags], data) = body[n..].split_first_chunk().ok_or_else(damaged)?;
        let (Some(header), Some(video), Some(geometry)) = (self.header, self.video_track, self.geometry_track) else {
            return Err(damaged());
        };
        let is_sound = self.audio_track.is_some_and(|t| t.number == track);
        let next = if is_sound {
            0 // sound has no frames
        } else if track == video.number {
            self.video.len()
        } else if track == geometry.number {
            self.geometry.len()
        } else {
            return Ok(());
        };
        if flags & 0x06 != 0 {
            return Err(Error::new("the clip uses lacing, which is not supported"));
        }
        let ms = self
            .cluster_ms
            .and_then(|start| start.checked_add_signed(i16::from_be_bytes([a, b]) as i64));
        let ms = ms.ok_or_else(damaged)?;
        if is_sound {
            let p = AudioPacket::new(self.audio.last().map_or(0, AudioPacket::end), data.to_vec())?;
            if ms != p.ms() {
                return Err(Error::new(format!("the sound has a gap before {ms} ms")));
            }
            self.audio.push(p);
            return Ok(());
        }
        if next >= header.frames {
            return Err(Error::new("the clip has more frames than its duration allows"));
        }
        if header.fps.ms_to_frame(ms) != Some(next as u32) {
            return Err(Error::new(format!("track {track} has a gap before {ms} ms")));
        }
        let key = flags & 0x80 != 0;
        if track == video.number {
            if next == 0 && !(key && vp9::profile(data) == Some(0)) {
                return Err(Error::new("the video does not start with an 8-bit 4:2:0 keyframe"));
            }
            self.video.push(VideoPacket {
                key,
                data: data.to_vec(),
            });
            return Ok(());
        }
        let p = self.decoder.decode(data).context(&format!("geometry at {ms} ms"))?;
        if p.is_keyframe() != key {
            return Err(Error::new(format!("frame {next} is marked wrongly as a keyframe")));
        }
        self.check.next(&p).context("bad geometry")?;
        if self.expected.is_some_and(|e| !e.holds(&p)) {
            return Err(mismatch());
        }
        self.geometry_bytes += data.len();
        self.memory += p.plain_len();
        if self.memory > MAX_GEOMETRY {
            return Err(Error::new("the clip's geometry is too large to hold in memory"));
        }
        self.geometry.push(p);
        Ok(())
    }
}

fn only_one(codec: &str) -> Error {
    Error::new(format!("the clip needs exactly one {codec} track"))
}

fn mismatch() -> Error {
    Error::new("the clip does not match its glTF file")
}

/// Reads an untrusted clip that is already complete.
pub fn read_clip(bytes: &[u8]) -> Result<Clip> {
    let mut reader = ClipReader::default();
    reader.push(bytes)?;
    reader.into_clip()
}

/// Reads an untrusted clip, and checks it against the glTF file's facts about it.
pub fn read_described_clip(bytes: &[u8], extent: Extent) -> Result<(Clip, ClipSummary)> {
    let mut reader = ClipReader::expecting(extent);
    reader.push(bytes)?;
    let clip = reader.into_clip()?;
    let summary = ClipSummary::new(&clip);
    Ok((clip, summary))
}

/// A number of variable length, and how many bytes it took. `None` if some of them are missing.
fn vint(bytes: &[u8], keep_marker: bool) -> Result<Option<(u64, usize)>> {
    let Some(first) = bytes.first() else {
        return Ok(None);
    };
    let len = first.leading_zeros() as usize + 1;
    if len > 8 {
        return Err(Error::new("the clip is damaged: it has an invalid number"));
    }
    let Some(bytes) = bytes.get(..len) else {
        return Ok(None);
    };
    let value = bytes.iter().fold(0, |n, b| n << 8 | *b as u64);
    let value = if keep_marker {
        value
    } else {
        value & ((1 << (7 * len)) - 1)
    };
    Ok(Some((value, len)))
}

/// The ID and body size of the next element, and the length of those two. `None` if some of it is missing.
fn element(bytes: &[u8]) -> Result<Option<(u32, u64, usize)>> {
    let Some((id, a)) = vint(bytes, true)? else {
        return Ok(None);
    };
    let id = u32::try_from(id).context("the clip is damaged: it has an invalid part")?;
    let Some((size, b)) = vint(&bytes[a..], false)? else {
        return Ok(None);
    };
    if size == (1 << (7 * b)) - 1 {
        return Err(Error::new(
            "the clip has a part of unknown length, which is not supported",
        ));
    }
    Ok(Some((id, size, a + b)))
}

/// Splits the first element off a complete list of them.
fn child<'a>(rest: &mut &'a [u8]) -> Result<Option<(u32, &'a [u8])>> {
    if rest.is_empty() {
        return Ok(None);
    }
    let short = || Error::new("the clip is damaged: its description is cut off");
    let (id, size, head) = element(rest)?.ok_or_else(short)?;
    let (body, tail) = usize::try_from(size)
        .ok()
        .and_then(|size| rest[head..].split_at_checked(size))
        .ok_or_else(short)?;
    *rest = tail;
    Ok(Some((id, body)))
}

fn uint(bytes: &[u8]) -> Result<u64> {
    if bytes.len() > 8 {
        return Err(Error::new("the clip is damaged: it has an invalid number"));
    }
    Ok(bytes.iter().fold(0, |n, b| n << 8 | *b as u64))
}

fn picture_size(mut body: &[u8]) -> Result<(u32, u32)> {
    let (mut width, mut height) = (0, 0);
    while let Some((id, data)) = child(&mut body)? {
        match id {
            0xB0 => width = uint(data)?,
            0xBA => height = uint(data)?,
            _ => {}
        }
    }
    check_side(width)
        .zip(check_side(height))
        .ok_or_else(|| Error::new("the video picture has an unusable size"))
}
