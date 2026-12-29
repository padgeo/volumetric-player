use std::fmt;

use crate::MAGIC;

pub const VERSION: u16 = 1;
pub const HEADER_LEN: usize = 64;
pub const MAX_VERTICES: usize = 1_000_000;
pub const MAX_INDICES: usize = 6_000_000;
pub(crate) const KEYFRAME: u16 = 1;
pub(crate) const COMPRESSED: u16 = 2;

/// Triangles and texture coordinates. Only keyframes carry them.
#[derive(Clone, Debug, PartialEq)]
pub struct Topology {
    pub indices: Vec<u32>,
    /// (0, 0) is the top left of the picture.
    pub uvs: Vec<[f32; 2]>,
}

/// The geometry of one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Packet {
    pub frame: u32,
    /// The keyframe whose topology this packet uses. Equals `frame` for a keyframe.
    pub keyframe: u32,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    /// Present exactly when this is a keyframe.
    pub topology: Option<Topology>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PacketError {
    BadMagic,
    UnsupportedVersion(u16),
    UnknownFlags(u16),
    ReservedNotZero,
    BadVertexCount(u32),
    BadIndexCount(u32),
    WrongLength { expected: usize, found: usize },
    IndexOutOfRange { index: u32, vertices: usize },
    NotFinite,
    WrongBounds,
    BadKeyframeNumber { frame: u32, keyframe: u32 },
    BadGrid,
    OutsideGrid,
    UvOutOfRange,
    Damaged,
    KeyframeNotDecoded { frame: u32, keyframe: u32 },
}

impl fmt::Display for PacketError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::BadMagic => write!(f, "not a geometry packet"),
            Self::UnsupportedVersion(v) => write!(f, "geometry version {v} is not supported"),
            Self::UnknownFlags(v) => write!(f, "geometry packet uses unknown flags {v:#06x}"),
            Self::ReservedNotZero => write!(f, "reserved bytes are not zero"),
            Self::BadVertexCount(n) => write!(f, "vertex count {n} is not allowed"),
            Self::BadIndexCount(n) => write!(f, "index count {n} is not allowed"),
            Self::WrongLength { expected, found } => write!(f, "packet is {found} bytes, expected {expected}"),
            Self::IndexOutOfRange { index, vertices } => {
                write!(f, "index {index} is past the last of {vertices} vertices")
            }
            Self::NotFinite => write!(f, "geometry contains NaN or infinity"),
            Self::WrongBounds => write!(f, "the stored bounding box does not match the geometry"),
            Self::BadKeyframeNumber { frame, keyframe } => {
                write!(f, "frame {frame} cannot depend on keyframe {keyframe}")
            }
            Self::BadGrid => write!(f, "the grid for compressed positions is not usable"),
            Self::OutsideGrid => write!(f, "a position lies outside the grid for compressed positions"),
            Self::UvOutOfRange => write!(f, "compressed geometry needs texture coordinates from 0 to 1"),
            Self::Damaged => write!(f, "the compressed geometry is damaged"),
            Self::KeyframeNotDecoded { frame, keyframe } => {
                write!(f, "frame {frame} needs compressed keyframe {keyframe} to be read first")
            }
        }
    }
}

impl std::error::Error for PacketError {}

impl Packet {
    pub fn is_keyframe(&self) -> bool {
        self.topology.is_some()
    }

    /// Smallest and largest corner of the frame.
    pub fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        let mut b = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for p in &self.positions {
            b.0 = std::array::from_fn(|i| b.0[i].min(p[i]));
            b.1 = std::array::from_fn(|i| b.1[i].max(p[i]));
        }
        b
    }

    /// Writes the packet without compression. See [`crate::Encoder`] for smaller packets.
    /// Applies the same rules as reading, so a written packet can always be read.
    pub fn encode(&self) -> Result<Vec<u8>, PacketError> {
        self.validate()?;
        let mut out = self.header(0, [0.0; 4]);
        if let Some(t) = &self.topology {
            out.extend(t.indices.iter().flat_map(|i| i.to_le_bytes()));
            put(&mut out, &t.uvs);
        }
        put(&mut out, &self.positions);
        put(&mut out, &self.normals);
        Ok(out)
    }

    /// The 64 bytes that start every packet. `grid` is only used by compressed ones.
    pub(crate) fn header(&self, flags: u16, grid: [f32; 4]) -> Vec<u8> {
        let indices = self.topology.as_ref().map_or(0, |t| t.indices.len());
        let size = if flags & COMPRESSED == 0 {
            self.plain_len()
        } else {
            HEADER_LEN
        };
        let flags = flags | if self.is_keyframe() { KEYFRAME } else { 0 };
        let mut out = Vec::with_capacity(size);
        out.extend(MAGIC);
        out.extend(VERSION.to_le_bytes());
        out.extend(flags.to_le_bytes());
        for n in [self.frame, self.keyframe, self.positions.len() as u32, indices as u32] {
            out.extend(n.to_le_bytes());
        }
        let (min, max) = self.bounds();
        put(&mut out, &[min, max]);
        put(&mut out, &[grid]);
        out
    }

    /// Reads the arrays of an uncompressed packet.
    pub(crate) fn read_plain(header: &Header, body: &[u8]) -> Result<Self, PacketError> {
        let (vertices, indices) = (header.vertices, header.indices);
        let expected = encoded_len(vertices, indices, header.key);
        if HEADER_LEN + body.len() != expected {
            return Err(PacketError::WrongLength {
                expected,
                found: HEADER_LEN + body.len(),
            });
        }
        let mut rest = body;
        let topology = header.key.then(|| Topology {
            indices: take(&mut rest, indices)
                .into_iter()
                .map(|[i]: [[u8; 4]; 1]| u32::from_le_bytes(i))
                .collect(),
            uvs: floats(&mut rest, vertices),
        });
        Ok(Self {
            frame: header.frame,
            keyframe: header.keyframe,
            topology,
            positions: floats(&mut rest, vertices),
            normals: floats(&mut rest, vertices),
        })
    }

    /// The checks that every packet must pass after its arrays were read.
    pub(crate) fn check_against(&self, header: &Header) -> Result<(), PacketError> {
        self.validate()?;
        // The stored box is used for the camera, so it must be the real one.
        if self.bounds() == (header.min, header.max) {
            Ok(())
        } else {
            Err(PacketError::WrongBounds)
        }
    }

    /// Size of the packet without compression, in bytes.
    pub fn plain_len(&self) -> usize {
        let indices = self.topology.as_ref().map_or(0, |t| t.indices.len());
        encoded_len(self.positions.len(), indices, self.is_keyframe())
    }

    pub(crate) fn validate(&self) -> Result<(), PacketError> {
        let vertices = self.positions.len();
        if vertices == 0 || vertices > MAX_VERTICES || self.normals.len() != vertices {
            return Err(PacketError::BadVertexCount(vertices as u32));
        }
        let key = self.is_keyframe();
        if (key && self.keyframe != self.frame) || (!key && self.keyframe >= self.frame) {
            return Err(PacketError::BadKeyframeNumber {
                frame: self.frame,
                keyframe: self.keyframe,
            });
        }
        if let Some(t) = &self.topology {
            if t.indices.is_empty() || t.indices.len() > MAX_INDICES || !t.indices.len().is_multiple_of(3) {
                return Err(PacketError::BadIndexCount(t.indices.len() as u32));
            }
            if t.uvs.len() != vertices {
                return Err(PacketError::BadVertexCount(t.uvs.len() as u32));
            }
            if let Some(&index) = t.indices.iter().find(|i| **i as usize >= vertices) {
                return Err(PacketError::IndexOutOfRange { index, vertices });
            }
            if !t.uvs.as_flattened().iter().all(|x| x.is_finite()) {
                return Err(PacketError::NotFinite);
            }
        }
        let finite = |v: &[[f32; 3]]| v.as_flattened().iter().all(|x| x.is_finite());
        if finite(&self.positions) && finite(&self.normals) {
            Ok(())
        } else {
            Err(PacketError::NotFinite)
        }
    }
}

/// The start of an untrusted packet. The counts are within limits.
pub(crate) struct Header {
    pub key: bool,
    pub frame: u32,
    pub keyframe: u32,
    pub vertices: usize,
    pub indices: usize,
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// Present exactly when the packet is compressed.
    pub grid: Option<[f32; 4]>,
}

impl Header {
    /// Splits a packet into its header and the rest.
    pub fn read(bytes: &[u8]) -> Result<(Self, &[u8]), PacketError> {
        let Some((header, body)) = bytes.split_at_checked(HEADER_LEN) else {
            return Err(PacketError::WrongLength {
                expected: HEADER_LEN,
                found: bytes.len(),
            });
        };
        let u16_at = |at: usize| u16::from_le_bytes([header[at], header[at + 1]]);
        let u32_at = |at: usize| u32::from_le_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]]);
        if header[..4] != MAGIC {
            return Err(PacketError::BadMagic);
        }
        if u16_at(4) != VERSION {
            return Err(PacketError::UnsupportedVersion(u16_at(4)));
        }
        let flags = u16_at(6);
        if flags & !(KEYFRAME | COMPRESSED) != 0 {
            return Err(PacketError::UnknownFlags(flags));
        }
        let (key, compressed) = (flags & KEYFRAME != 0, flags & COMPRESSED != 0);
        if !compressed && header[48..].iter().any(|b| *b != 0) {
            return Err(PacketError::ReservedNotZero);
        }
        let (vertices, indices) = (u32_at(16), u32_at(20));
        if vertices == 0 || vertices as usize > MAX_VERTICES {
            return Err(PacketError::BadVertexCount(vertices));
        }
        let indices_fit = if key {
            indices != 0 && indices as usize <= MAX_INDICES && indices.is_multiple_of(3)
        } else {
            indices == 0
        };
        if !indices_fit {
            return Err(PacketError::BadIndexCount(indices));
        }
        let float = |at: usize| f32::from_bits(u32_at(at));
        let point = |at: usize| [float(at), float(at + 4), float(at + 8)];
        let header = Self {
            key,
            frame: u32_at(8),
            keyframe: u32_at(12),
            vertices: vertices as usize,
            indices: indices as usize,
            min: point(24),
            max: point(36),
            grid: compressed.then(|| [float(48), float(52), float(56), float(60)]),
        };
        Ok((header, body))
    }
}

fn encoded_len(vertices: usize, indices: usize, key: bool) -> usize {
    HEADER_LEN + indices * 4 + vertices * if key { 32 } else { 24 }
}

fn put<const N: usize>(out: &mut Vec<u8>, values: &[[f32; N]]) {
    out.extend(values.as_flattened().iter().flat_map(|x| x.to_le_bytes()));
}

/// Splits `n` items of `N` four-byte words off the front. The caller has checked the length.
fn take<const N: usize>(rest: &mut &[u8], n: usize) -> Vec<[[u8; 4]; N]> {
    let (head, tail) = rest.split_at(n * N * 4);
    *rest = tail;
    let words = head.as_chunks::<4>().0;
    words.as_chunks::<N>().0.to_vec()
}

fn floats<const N: usize>(rest: &mut &[u8], n: usize) -> Vec<[f32; N]> {
    take::<N>(rest, n)
        .into_iter()
        .map(|v| v.map(f32::from_le_bytes))
        .collect()
}
