//! Compressed packets: whole numbers instead of floats, stored as differences and packed by meshopt.

use crate::{
    Packet, PacketError, Topology,
    packet::{COMPRESSED, Header},
};

/// Largest value of a stored normal's two parts.
const NORMAL_MAX: f32 = 511.0;
/// Position on the grid, an unused zero, and the two parts of the normal.
type Vertex = [u16; 6];

/// Where compressed positions may lie: `origin + n * step`, with `n` from 0 to 65,535 on each axis.
/// One grid serves a whole clip, so that still surfaces do not shimmer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    origin: [f32; 3],
    step: f32,
}

impl Grid {
    /// The grid with 2^`bits` positions along the clip's longest side. `bits` can be 1 to 16.
    pub fn fit(packets: &[Packet], bits: u32) -> Self {
        assert!((1..=16).contains(&bits), "a grid needs 1 to 16 bits");
        let (mut min, mut max) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for p in packets {
            let (lo, hi) = p.bounds();
            min = std::array::from_fn(|i| min[i].min(lo[i]));
            max = std::array::from_fn(|i| max[i].max(hi[i]));
        }
        let size = (0..3).map(|i| max[i] - min[i]).fold(0.0, f32::max);
        let step = size / ((1u32 << bits) - 1) as f32;
        Self {
            origin: min,
            step: if step > 0.0 { step } else { 1.0 }, // a single point has no size
        }
    }

    fn check(self) -> Result<Self, PacketError> {
        // If the far corner is finite, every position on the grid is.
        let far = self.point([u16::MAX; 3]);
        if self.step > 0.0 && self.origin.iter().chain(&far).all(|x| x.is_finite()) {
            Ok(self)
        } else {
            Err(PacketError::BadGrid)
        }
    }

    fn point(self, n: [u16; 3]) -> [f32; 3] {
        std::array::from_fn(|i| self.origin[i] + n[i] as f32 * self.step)
    }

    fn nearest(self, p: [f32; 3]) -> Result<[u16; 3], PacketError> {
        let n: [f32; 3] = std::array::from_fn(|i| ((p[i] - self.origin[i]) / self.step).round());
        if n.iter().all(|n| (0.0..=65535.0).contains(n)) {
            Ok(n.map(|n| n as u16))
        } else {
            Err(PacketError::OutsideGrid)
        }
    }
}

/// The last compressed keyframe. Later packets hold differences from it.
struct Key {
    frame: u32,
    grid: Grid,
    vertices: Vec<Vertex>,
}

/// The keyframe that a packet builds on.
fn find(key: &Option<Key>, frame: u32, keyframe: u32, grid: Grid, vertices: usize) -> Result<&Key, PacketError> {
    let key = key.as_ref().filter(|k| k.frame == keyframe);
    let key = key.ok_or(PacketError::KeyframeNotDecoded { frame, keyframe })?;
    if key.grid != grid {
        Err(PacketError::BadGrid)
    } else if key.vertices.len() != vertices {
        Err(PacketError::BadVertexCount(vertices as u32))
    } else {
        Ok(key)
    }
}

/// Compresses packets. Give it a clip's packets in order.
pub struct Encoder {
    grid: Grid,
    key: Option<Key>,
}

impl Encoder {
    pub fn new(grid: Grid) -> Self {
        Self { grid, key: None }
    }

    /// Positions move to the grid, normals get length 1, and triangles may start at another of their corners.
    pub fn encode(&mut self, p: &Packet) -> Result<Vec<u8>, PacketError> {
        p.validate()?;
        let grid = self.grid.check()?;
        let mut vertices = vec![];
        for (position, normal) in p.positions.iter().zip(&p.normals) {
            let ([x, y, z], [a, b]) = (grid.nearest(*position)?, flatten(*normal));
            vertices.push([x, y, z, 0, a, b]);
        }
        let mut streams = vec![];
        let stored = if let Some(t) = &p.topology {
            if !t.uvs.as_flattened().iter().all(|x| (0.0..=1.0).contains(x)) {
                return Err(PacketError::UvOutOfRange);
            }
            let uvs: Vec<_> = t
                .uvs
                .iter()
                .map(|uv| uv.map(|x| (x * 65535.0).round() as u16))
                .collect();
            streams.push(meshopt::encode_index_buffer(&t.indices, vertices.len()));
            streams.push(meshopt::encode_vertex_buffer(&uvs));
            let key = Key {
                frame: p.frame,
                grid,
                vertices,
            };
            &self.key.insert(key).vertices
        } else {
            let key = find(&self.key, p.frame, p.keyframe, grid, vertices.len())?;
            for (v, k) in vertices.iter_mut().zip(&key.vertices) {
                *v = std::array::from_fn(|i| v[i].wrapping_sub(k[i]));
            }
            &vertices
        };
        streams.push(meshopt::encode_vertex_buffer(stored));

        // The stored box is that of the positions a reader gets, not the original ones.
        let (min, max) = p.bounds();
        let corner = |c| grid.nearest(c).map(|n| grid.point(n));
        let ([x, y, z], step) = (grid.origin, grid.step);
        let mut out = p.header(COMPRESSED, [x, y, z, step]);
        let bounds = [corner(min)?, corner(max)?];
        out.splice(24..48, bounds.as_flattened().iter().flat_map(|x| x.to_le_bytes()));
        for s in streams {
            let s = s.map_err(|_| PacketError::Damaged)?;
            out.extend((s.len() as u32).to_le_bytes());
            out.extend(s);
        }
        Ok(out)
    }
}

/// Reads untrusted packets, compressed or not. A compressed packet can be read once its keyframe has been.
#[derive(Default)]
pub struct Decoder {
    key: Option<Key>,
}

impl Decoder {
    pub fn decode(&mut self, bytes: &[u8]) -> Result<Packet, PacketError> {
        let (header, body) = Header::read(bytes)?;
        let Some([x, y, z, step]) = header.grid else {
            let packet = Packet::read_plain(&header, body)?;
            packet.check_against(&header)?;
            return Ok(packet);
        };
        let origin = [x, y, z];
        let grid = Grid { origin, step }.check()?;
        let mut rest = body;
        // The counts are within limits, and meshopt's decoders are made for untrusted data.
        let topology = if header.key {
            let indices = meshopt::decode_index_buffer(stream(&mut rest)?, header.indices);
            let uvs = meshopt::decode_vertex_buffer(stream(&mut rest)?, header.vertices);
            let uvs: Vec<[u16; 2]> = uvs.map_err(|_| PacketError::Damaged)?;
            Some(Topology {
                indices: indices.map_err(|_| PacketError::Damaged)?,
                uvs: uvs.into_iter().map(|uv| uv.map(|x| x as f32 / 65535.0)).collect(),
            })
        } else {
            None
        };
        let vertices = meshopt::decode_vertex_buffer(stream(&mut rest)?, header.vertices);
        let mut vertices: Vec<Vertex> = vertices.map_err(|_| PacketError::Damaged)?;
        if !rest.is_empty() {
            return Err(PacketError::Damaged);
        }
        if !header.key {
            let key = find(&self.key, header.frame, header.keyframe, grid, vertices.len())?;
            for (v, k) in vertices.iter_mut().zip(&key.vertices) {
                *v = std::array::from_fn(|i| v[i].wrapping_add(k[i]));
            }
        }
        let (mut positions, mut normals) = (vec![], vec![]);
        positions.reserve_exact(vertices.len());
        normals.reserve_exact(vertices.len());
        for [x, y, z, unused, a, b] in &vertices {
            if *unused != 0 {
                return Err(PacketError::ReservedNotZero);
            }
            positions.push(grid.point([*x, *y, *z]));
            normals.push(unflatten([*a, *b])?);
        }
        let packet = Packet {
            frame: header.frame,
            keyframe: header.keyframe,
            positions,
            normals,
            topology,
        };
        packet.check_against(&header)?;
        if header.key {
            self.key = Some(Key {
                frame: header.frame,
                grid,
                vertices,
            });
        }
        Ok(packet)
    }
}

/// Splits one array off the front: its length in bytes, then its data.
fn stream<'a>(rest: &mut &'a [u8]) -> Result<&'a [u8], PacketError> {
    let (len, tail) = rest.split_first_chunk::<4>().ok_or(PacketError::Damaged)?;
    let (data, tail) = tail
        .split_at_checked(u32::from_le_bytes(*len) as usize)
        .ok_or(PacketError::Damaged)?;
    *rest = tail;
    Ok(data)
}

/// Squashes a direction onto an octahedron and unfolds that into a square, which leaves two numbers.
/// The results are signed. A normal without a direction becomes +z.
fn flatten(n: [f32; 3]) -> [u16; 2] {
    let sum = n.iter().map(|c| c.abs()).sum::<f32>().max(f32::MIN_POSITIVE);
    let [x, y, z] = n.map(|c| c / sum);
    let square = if z < 0.0 { fold(x, y) } else { [x, y] };
    square.map(|c| (c * NORMAL_MAX).round() as i16 as u16)
}

fn unflatten(stored: [u16; 2]) -> Result<[f32; 3], PacketError> {
    let [x, y] = stored.map(|c| c as i16 as f32 / NORMAL_MAX);
    if x.abs() > 1.0 || y.abs() > 1.0 {
        return Err(PacketError::Damaged);
    }
    let z = 1.0 - x.abs() - y.abs();
    let [x, y] = if z < 0.0 { fold(x, y) } else { [x, y] };
    let length = (x * x + y * y + z * z).sqrt();
    Ok([x / length, y / length, z / length])
}

/// Swaps the square's middle, the upper half of the octahedron, with its corners, the lower half.
fn fold(x: f32, y: f32) -> [f32; 2] {
    [(1.0 - y.abs()).copysign(x), (1.0 - x.abs()).copysign(y)]
}
