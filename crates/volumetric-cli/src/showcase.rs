//! The showcase clip: drops of liquid that merge and split.
//!
//! It is built the way a real capture is. The mesh is tracked from frame to frame, so its triangles stay the
//! same for as long as they fit, and rebuilt when drops merge, split or stretch it too far. The colours are then
//! baked into a new picture for every frame.

use std::{
    collections::{HashMap, HashSet},
    f32::consts::TAU,
};

use volumetric_core::{Packet, Topology};

type V3 = [f32; 3];

pub const FRAMES: u32 = 240;
const DROPS: usize = 7;
/// Each drop has a square tile in the picture. The eighth tile stays empty.
const TILE: usize = 384;
pub const WIDTH: usize = TILE * 4;
pub const HEIGHT: usize = TILE * 2;
/// Room around each tile's map, so triangles that cross its border still fit.
const MARGIN: f32 = 0.3;
/// Size of the cells used to build a mesh, and so roughly the length of a triangle's side.
const CELL: f32 = 0.062;
const GRID: [usize; 3] = [50, 40, 50];
/// How sharply drops keep their own shape. Lower values merge sooner.
const SHARPNESS: f32 = 2.0;
const LONGEST_RUN: u32 = 45;

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: V3, s: f32) -> V3 {
    a.map(|x| x * s)
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn unit(a: V3) -> V3 {
    mul(a, 1.0 / dot(a, a).sqrt().max(1e-9))
}
fn mix(a: V3, b: V3, t: f32) -> V3 {
    add(a, mul(sub(b, a), t))
}

/// The liquid at one moment. Its surface is where the drops' strengths add up to 1.
struct Liquid {
    drops: [(V3, f32); DROPS],
}

impl Liquid {
    /// Every motion is a whole number of turns, so the clip loops smoothly.
    fn at(frame: u32) -> Self {
        let t = frame as f32 / FRAMES as f32 * TAU;
        let drops = std::array::from_fn(|i| {
            if i == 0 {
                return ([0.0, 0.1 * (t + 1.0).sin(), 0.0], 0.42 + 0.03 * (2.0 * t).sin());
            }
            let k = i as f32;
            let turn = if i % 2 == 0 { t } else { -t };
            let angle = k * TAU / 6.0 + turn;
            let away = 0.68 + 0.3 * (t + k * 2.4).sin();
            let height = 0.62 * (t + k * 1.9).sin();
            (
                [away * angle.cos(), height, away * angle.sin()],
                0.23 + 0.025 * (i % 4) as f32,
            )
        });
        Self { drops }
    }

    fn strengths(&self, p: V3) -> [f32; DROPS] {
        self.drops.map(|(c, r)| {
            let d = sub(p, c);
            (SHARPNESS * (1.0 - dot(d, d) / (r * r))).exp()
        })
    }

    fn inside(&self, p: V3) -> f32 {
        self.strengths(p).iter().sum::<f32>() - 1.0
    }

    /// Estimated distance to the surface, positive inside, and the outward direction.
    fn surface(&self, p: V3) -> (f32, V3) {
        let s = self.strengths(p);
        let sum = s.iter().sum::<f32>().max(1e-12);
        let mut out = [0.0; 3];
        for (s, (c, r)) in s.iter().zip(&self.drops) {
            out = add(out, mul(sub(p, *c), 2.0 * SHARPNESS * s / (r * r * sum)));
        }
        (sum.ln() / dot(out, out).sqrt().max(0.3), unit(out))
    }

    fn settle(&self, mut p: V3) -> V3 {
        for _ in 0..4 {
            let (distance, out) = self.surface(p);
            p = add(p, mul(out, distance.clamp(-CELL, CELL)));
        }
        p
    }

    /// How much each drop owns a point. Adds up to 1.
    fn shares(&self, p: V3) -> [f32; DROPS] {
        let s = self.strengths(p);
        let sum = s.iter().sum::<f32>().max(1e-12);
        s.map(|x| x / sum)
    }
}

/// A moment when two drops merge or split.
pub struct Event {
    pub frame: u32,
    pub merge: bool,
    /// The smaller drop, and how far to the right it is.
    pub drop: usize,
    pub side: f32,
}

/// Every merge and split of the loop.
pub fn events() -> Vec<Event> {
    let mut out = vec![];
    let joined = |l: &Liquid, a: usize, b: usize| {
        let ((p, r), (q, s)) = (l.drops[a], l.drops[b]);
        l.inside(mix(p, q, r / (r + s))) > 0.0
    };
    for frame in 0..FRAMES {
        let (before, now) = (Liquid::at((frame + FRAMES - 1) % FRAMES), Liquid::at(frame));
        for b in 1..DROPS {
            for a in 0..b {
                let merge = joined(&now, a, b);
                if merge != joined(&before, a, b) {
                    out.push(Event {
                        frame,
                        merge,
                        drop: b,
                        side: now.drops[b].0[0],
                    });
                }
            }
        }
    }
    out
}

/// A closed surface, before it is cut open for the picture.
struct Skin {
    points: Vec<V3>,
    triangles: Vec<[u32; 3]>,
}

impl Skin {
    /// Builds a mesh from scratch with the "surface nets" method: one point per cell that the surface crosses.
    fn build(liquid: &Liquid) -> Self {
        let [nx, ny, nz] = GRID;
        let corner =
            |x: usize, y: usize, z: usize| [(x, nx), (y, ny), (z, nz)].map(|(i, n)| (i as f32 - n as f32 / 2.0) * CELL);
        let at = |x: usize, y: usize, z: usize| x + (nx + 1) * (y + (ny + 1) * z);
        let mut value = vec![0.0; (nx + 1) * (ny + 1) * (nz + 1)];
        for z in 0..=nz {
            for y in 0..=ny {
                for x in 0..=nx {
                    value[at(x, y, z)] = liquid.inside(corner(x, y, z));
                }
            }
        }
        let mut points = vec![];
        let mut cell = vec![u32::MAX; value.len()];
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let v: [f32; 8] = std::array::from_fn(|i| value[at(x + (i & 1), y + (i >> 1 & 1), z + (i >> 2))]);
                    let (mut sum, mut n) = ([0.0; 3], 0.0);
                    for a in 0..8usize {
                        for axis in 0..3 {
                            let b = a | 1 << axis;
                            if b != a && (v[a] > 0.0) != (v[b] > 0.0) {
                                let mut p = [a & 1, a >> 1 & 1, a >> 2].map(|i| i as f32);
                                p[axis] = v[a] / (v[a] - v[b]);
                                sum = add(sum, p);
                                n += 1.0;
                            }
                        }
                    }
                    if n > 0.0 {
                        cell[at(x, y, z)] = points.len() as u32;
                        points.push(add(corner(x, y, z), mul(sum, CELL / n)));
                    }
                }
            }
        }
        // Each grid edge that crosses the surface joins the four cells around it.
        let mut triangles = vec![];
        for z in 1..nz {
            for y in 1..ny {
                for x in 1..nx {
                    let here = value[at(x, y, z)] > 0.0;
                    let next = [at(x + 1, y, z), at(x, y + 1, z), at(x, y, z + 1)];
                    let around = [
                        [at(x, y - 1, z - 1), at(x, y, z - 1), at(x, y, z), at(x, y - 1, z)],
                        [at(x - 1, y, z - 1), at(x - 1, y, z), at(x, y, z), at(x, y, z - 1)],
                        [at(x - 1, y - 1, z), at(x, y - 1, z), at(x, y, z), at(x - 1, y, z)],
                    ];
                    for (next, around) in next.into_iter().zip(around) {
                        if (value[next] > 0.0) != here {
                            let [a, b, c, d] = around.map(|i| cell[i]);
                            let [b, d] = if here { [b, d] } else { [d, b] };
                            triangles.extend([[a, b, c], [a, c, d]]);
                        }
                    }
                }
            }
        }
        let mut skin = Self { points, triangles };
        for _ in 0..6 {
            skin.relax(liquid, 0.5);
        }
        // Triangles come in pairs, one per square. Split each square along the diagonal that lies flatter.
        for pair in skin.triangles.as_chunks_mut::<2>().0 {
            let [[a, b, c], [_, _, d]] = *pair;
            let other = [[b, c, d], [b, d, a]];
            let worst =
                |[one, two]: &[[u32; 3]; 2]| facing(&skin.points, liquid, one).min(facing(&skin.points, liquid, two));
            if worst(&other) > worst(pair) {
                *pair = other;
            }
        }
        skin
    }

    /// Evens out the triangles by sliding points along the surface.
    fn relax(&mut self, liquid: &Liquid, amount: f32) {
        let mut sums = vec![([0.0; 3], 0.0); self.points.len()];
        for t in &self.triangles {
            for i in 0..3 {
                let (a, b) = (t[i] as usize, t[(i + 1) % 3]);
                sums[a] = (add(sums[a].0, self.points[b as usize]), sums[a].1 + 1.0);
            }
        }
        for (p, (sum, n)) in self.points.iter_mut().zip(sums) {
            let (_, out) = liquid.surface(*p);
            let step = sub(mul(sum, 1.0 / f32::max(n, 1.0)), *p);
            *p = liquid.settle(add(*p, mul(sub(step, mul(out, dot(step, out))), amount)));
        }
    }

    /// Follows the liquid to its next moment, keeping the same triangles.
    fn follow(&mut self, from: &Liquid, to: &Liquid) {
        for p in &mut self.points {
            for (share, (a, b)) in from.shares(*p).iter().zip(from.drops.iter().zip(&to.drops)) {
                *p = add(*p, mul(sub(b.0, a.0), *share));
            }
            *p = to.settle(*p);
        }
        self.relax(to, 0.25);
    }

    /// How many triangles are stretched too far, or do not lie along the surface.
    fn flaws(&self, liquid: &Liquid) -> usize {
        let flawed = |t: &&[u32; 3]| {
            let [a, b, c] = t.map(|i| self.points[i as usize]);
            let longest = [sub(b, a), sub(c, b), sub(a, c)]
                .map(|e| dot(e, e))
                .into_iter()
                .fold(0.0, f32::max);
            longest > (2.6 * CELL).powi(2) || facing(&self.points, liquid, t) < 0.5
        };
        self.triangles.iter().filter(flawed).count()
    }

    /// Number of separate pieces, and the Euler number, which drops by 2 for every hole through a piece.
    fn shape(&self) -> (usize, i64) {
        let mut parent: Vec<u32> = (0..self.points.len() as u32).collect();
        fn root(parent: &mut [u32], mut i: u32) -> u32 {
            while parent[i as usize] != i {
                parent[i as usize] = parent[parent[i as usize] as usize];
                i = parent[i as usize];
            }
            i
        }
        let mut edges = HashSet::new();
        for t in &self.triangles {
            for i in 0..3 {
                let (a, b) = (t[i], t[(i + 1) % 3]);
                edges.insert((a.min(b), a.max(b)));
                let (a, b) = (root(&mut parent, a), root(&mut parent, b));
                parent[a as usize] = b;
            }
        }
        let pieces = parent.iter().enumerate().filter(|(i, p)| *i as u32 == **p).count();
        (
            pieces,
            self.points.len() as i64 - edges.len() as i64 + self.triangles.len() as i64,
        )
    }
}

/// 1 if a triangle lies along the surface, 0 if it stands upright on it, -1 if it is inside out.
fn facing(points: &[V3], liquid: &Liquid, t: &[u32; 3]) -> f32 {
    let [a, b, c] = t.map(|i| points[i as usize]);
    let middle = mul(add(a, add(b, c)), 1.0 / 3.0);
    dot(unit(cross(sub(b, a), sub(c, a))), liquid.surface(middle).1)
}

/// Unfolds a direction onto a square from -1 to 1 (an octahedral map).
fn unfold(d: V3) -> [f32; 2] {
    let [x, y, z] = mul(d, 1.0 / (d[0].abs() + d[1].abs() + d[2].abs()).max(1e-9));
    if z >= 0.0 {
        [x, y]
    } else {
        [(1.0 - y.abs()).copysign(x), (1.0 - x.abs()).copysign(y)]
    }
}

/// The same direction as seen just outside the square, on the side nearest to `target`.
/// Each border of the square is joined to itself, mirrored.
fn nearest_copy(uv: [f32; 2], target: [f32; 2]) -> [f32; 2] {
    let over = |[x, y]: [f32; 2]| [[2.0 - x, -y], [-2.0 - x, -y], [-x, 2.0 - y], [-x, -2.0 - y]];
    let once = over(uv);
    let far = |p: &[f32; 2]| (p[0] - target[0]).powi(2) + (p[1] - target[1]).powi(2);
    let all = [uv].into_iter().chain(once).chain(once.into_iter().flat_map(over));
    all.min_by(|a, b| far(a).total_cmp(&far(b)))
        .expect("there is always the original")
}

/// Cuts the skin open: every triangle goes to the tile of the drop that owns most of it.
/// Returns the topology, and which skin point each of its vertices came from.
fn cut(skin: &Skin, liquid: &Liquid) -> (Topology, Vec<u32>) {
    let (mut uvs, mut source, mut indices) = (vec![], vec![], vec![]);
    let mut known = HashMap::new();
    for t in &skin.triangles {
        let corners = t.map(|i| skin.points[i as usize]);
        let middle = mul(corners.iter().fold([0.0; 3], |a, b| add(a, *b)), 1.0 / 3.0);
        let shares = liquid.shares(middle);
        let drop = (0..DROPS)
            .max_by(|a, b| shares[*a].total_cmp(&shares[*b]))
            .expect("there are drops");
        let centre = liquid.drops[drop].0;
        let target = unfold(sub(middle, centre));
        for (point, p) in t.iter().zip(corners) {
            let uv = nearest_copy(unfold(sub(p, centre)), target);
            let key = (*point, drop, uv.map(|x| (x * 1000.0).round() as i32));
            indices.push(*known.entry(key).or_insert_with(|| {
                let [x, y] = uv.map(|x| (x / (1.0 + MARGIN) + 1.0) / 2.0);
                uvs.push([((drop % 4) as f32 + x) / 4.0, ((drop / 4) as f32 + y) / 2.0]);
                source.push(*point);
                source.len() as u32 - 1
            }));
        }
    }
    (Topology { indices, uvs }, source)
}

/// A mesh that is being followed from its keyframe.
struct Tracked {
    skin: Skin,
    /// Which skin point each vertex came from.
    source: Vec<u32>,
    shape: (usize, i64),
    keyframe: u32,
}

/// The geometry of every frame.
pub fn meshes() -> Vec<Packet> {
    let mut packets: Vec<Packet> = vec![];
    let mut tracked: Option<Tracked> = None;
    let mut before = Liquid::at(0);
    for frame in 0..FRAMES {
        let now = Liquid::at(frame);
        let fresh = Skin::build(&now);
        let shape = fresh.shape();
        // Where drops pinch off, even a new mesh is not perfect, so rebuilding must be a real improvement.
        let allowed = fresh.flaws(&now).max(2);
        if let Some(t) = &mut tracked {
            t.skin.follow(&before, &now);
        }
        let kept = tracked
            .take()
            .filter(|t| t.shape == shape && frame - t.keyframe < LONGEST_RUN && t.skin.flaws(&now) <= allowed);
        let mut topology = None;
        let current = kept.unwrap_or_else(|| {
            let (new, source) = cut(&fresh, &now);
            topology = Some(new);
            Tracked {
                skin: fresh,
                source,
                shape,
                keyframe: frame,
            }
        });
        let positions: Vec<V3> = current
            .source
            .iter()
            .map(|i| current.skin.points[*i as usize])
            .collect();
        let normals = positions.iter().map(|p| now.surface(*p).1).collect();
        packets.push(Packet {
            frame,
            keyframe: current.keyframe,
            positions,
            normals,
            topology,
        });
        tracked = Some(current);
        before = now;
    }
    packets
}

fn noise(p: V3) -> f32 {
    let base = p.map(f32::floor);
    let f = sub(p, base).map(|x| x * x * x * (x * (x * 6.0 - 15.0) + 10.0));
    let mut sum = 0.0;
    for corner in 0..8 {
        let offset = [corner & 1, corner >> 1 & 1, corner >> 2];
        let mut h = 0x9E37_79B9u32;
        let mut weight = 1.0;
        for i in 0..3 {
            h = (h ^ (base[i] as i32 + offset[i]) as u32).wrapping_mul(0x85EB_CA6B);
            h ^= h >> 15;
            weight *= if offset[i] == 1 { f[i] } else { 1.0 - f[i] };
        }
        sum += weight * (h.wrapping_mul(0xC2B2_AE35) >> 8) as f32 / (1 << 24) as f32;
    }
    sum
}

fn smooth(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The liquid's colour at a point. It mixes where drops meet, and its swirls travel with them.
fn colour(liquid: &Liquid, p: V3, frame: u32) -> V3 {
    const INKS: [V3; DROPS] = [
        [240.0, 226.0, 200.0], // cream
        [236.0, 88.0, 58.0],   // coral
        [18.0, 128.0, 132.0],  // teal
        [246.0, 172.0, 52.0],  // saffron
        [28.0, 74.0, 112.0],   // ink blue
        [226.0, 122.0, 134.0], // rose
        [96.0, 168.0, 148.0],  // sage
    ];
    let t = frame as f32 / FRAMES as f32 * TAU;
    let shares = liquid.shares(p);
    let drift = [0.3 * t.cos(), 0.3 * t.sin(), 0.0];
    let (mut ink, mut bands) = ([0.0; 3], 0.0);
    for (i, share) in shares.iter().enumerate().filter(|(_, share)| **share > 0.004) {
        ink = add(ink, mul(INKS[i], *share));
        let own = add(sub(p, liquid.drops[i].0), [i as f32 * 3.7, 0.0, i as f32 * 1.3]);
        let q = add(mul(own, 1.9), drift);
        let warp = [noise(q), noise(add(q, [5.2, 1.3, 8.1])), noise(add(q, [9.7, 4.4, 2.8]))];
        bands += share * noise(add(mul(own, 1.9), mul(warp, 1.9)));
    }
    let wave = ((bands * 4.5).fract() - 0.5).abs() * 2.0;
    let shaded = mix(mul(ink, 0.6), mix(ink, [255.0; 3], 0.08), smooth(0.2, 0.5, wave));
    mix(shaded, [252.0, 244.0, 228.0], 0.85 * smooth(0.86, 0.95, wave))
}

/// Bakes the picture that goes with one frame, as rows of RGB bytes.
pub fn picture(packet: &Packet, topology: &Topology) -> Vec<u8> {
    let liquid = Liquid::at(packet.frame);
    let mut texels = vec![([0.0; 3], 0.0f32); WIDTH * HEIGHT];
    for t in topology.indices.as_chunks::<3>().0 {
        let at = t.map(|i| {
            let [u, v] = topology.uvs[i as usize];
            [u * WIDTH as f32, v * HEIGHT as f32]
        });
        let [a, b, c] = at;
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-6 {
            continue;
        }
        let range = |axis: usize, limit: usize| {
            let low = at.iter().map(|p| p[axis]).fold(f32::INFINITY, f32::min) - 1.5;
            let high = at.iter().map(|p| p[axis]).fold(0.0, f32::max) + 1.5;
            low.max(0.0) as usize..(high as usize + 1).min(limit)
        };
        for y in range(1, HEIGHT) {
            for x in range(0, WIDTH) {
                let p = [x as f32 + 0.5, y as f32 + 0.5];
                let part =
                    |a: [f32; 2], b: [f32; 2]| ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])) / area;
                let weights = [part(b, c), part(c, a), part(a, b)];
                // Also paint a thin edge, so blending at the border never picks up the background.
                let outside = weights.iter().fold(0.0f32, |m, w| m.max(-w)) * area.abs().sqrt();
                let quality = if outside <= 0.0 {
                    1.0
                } else if outside < 2.0 {
                    0.5
                } else {
                    continue;
                };
                let texel = &mut texels[y * WIDTH + x];
                if quality <= texel.1 {
                    continue;
                }
                let point = t
                    .iter()
                    .zip(weights)
                    .fold([0.0; 3], |sum, (i, w)| add(sum, mul(packet.positions[*i as usize], w)));
                *texel = (colour(&liquid, point, packet.frame), quality);
            }
        }
    }
    for texel in &mut texels {
        texel.1 = texel.1.ceil();
    }
    fill(&mut texels, WIDTH, HEIGHT);
    texels.iter().flat_map(|(c, _)| c.map(|x| x.round() as u8)).collect()
}

/// Spreads colours smoothly into unused parts, which keeps the video small.
fn fill(texels: &mut [(V3, f32)], width: usize, height: usize) {
    if width == 1 && height == 1 {
        return;
    }
    let (w, h) = (width.div_ceil(2), height.div_ceil(2));
    let mut half = vec![([0.0; 3], 0.0f32); w * h];
    for y in 0..height {
        for x in 0..width {
            let (c, weight) = texels[y * width + x];
            let to = &mut half[y / 2 * w + x / 2];
            *to = (add(to.0, mul(c, weight)), to.1 + weight);
        }
    }
    for (c, weight) in &mut half {
        if *weight > 0.0 {
            (*c, *weight) = (mul(*c, 1.0 / *weight), 1.0);
        }
    }
    fill(&mut half, w, h);
    for y in 0..height {
        for x in 0..width {
            let texel = &mut texels[y * width + x];
            if texel.1 == 0.0 {
                // Blend the four nearest, so no hard steps are left for the video to store.
                let near = |i: usize, n: usize| [i / 2, (i / 2 + (i & 1) * 2).saturating_sub(1).min(n - 1)];
                let ([x0, x1], [y0, y1]) = (near(x, w), near(y, h));
                let row = |y: usize| mix(half[y * w + x0].0, half[y * w + x1].0, 0.25);
                *texel = (mix(row(y0), row(y1), 0.25), 1.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_merge_and_split_in_a_sound_mesh() {
        let packets = meshes();
        volumetric_core::check_sequence(&packets).unwrap();
        let mut shapes = HashSet::new();
        let mut topology = None;
        for p in &packets {
            topology = p.topology.as_ref().or(topology);
            let t = topology.unwrap();
            let (mut whole, mut flipped) = (0.0, 0.0);
            for t in t.indices.as_chunks::<3>().0 {
                let [a, b, c] = t.map(|i| p.positions[i as usize]);
                let area = cross(sub(b, a), sub(c, a));
                whole += dot(area, area).sqrt();
                flipped += dot(area, p.normals[t[0] as usize]).min(0.0).abs();
            }
            assert!(
                flipped < 0.002 * whole,
                "{} of frame {} is inside out",
                flipped / whole,
                p.frame
            );
            if p.is_keyframe() {
                for t in t.indices.as_chunks::<3>().0 {
                    let tile = |i: u32| {
                        let [u, v] = t_uv(topology.unwrap(), i);
                        (u * 4.0).floor() as i32 + 4 * (v * 2.0).floor() as i32
                    };
                    assert!(
                        t.iter().all(|i| tile(*i) == tile(t[0])),
                        "frame {} leaves its tile",
                        p.frame
                    );
                }
                shapes.insert(Skin::build(&Liquid::at(p.frame)).shape());
            }
        }
        let keys = packets.iter().filter(|p| p.is_keyframe()).count();
        assert!(
            shapes.len() > 5,
            "drops should merge and split, but only {shapes:?} appear"
        );
        assert!((10..100).contains(&keys), "{keys} keyframes");
        // The last frame must lead smoothly into the first.
        let (last, first) = (Liquid::at(FRAMES), Liquid::at(0));
        for (a, b) in last.drops.iter().zip(&first.drops) {
            assert!(sub(a.0, b.0).iter().all(|d| d.abs() < 1e-4));
        }
    }

    fn t_uv(t: &Topology, i: u32) -> [f32; 2] {
        t.uvs[i as usize]
    }
}
