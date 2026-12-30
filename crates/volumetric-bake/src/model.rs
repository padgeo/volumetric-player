//! Reads a GLB file and works out where all its vertices are at any moment of an animation.

use std::collections::BTreeSet;

use anyhow::{Context, Result, bail, ensure};
use glam::{Mat3, Mat4, Quat, Vec3, Vec4};
use gltf::{
    Document, Gltf, Node,
    animation::{Interpolation, util::ReadOutputs},
    mesh::Mode,
};

/// Position and size of a node, which animations change one by one.
#[derive(Clone)]
struct Pose {
    translation: Vec3,
    rotation: Quat,
    scale: Vec3,
    /// How far each of the mesh's other shapes is mixed in.
    weights: Vec<f32>,
}

struct Skin {
    /// Joint nodes, with the matrix from the mesh to each joint at rest.
    joints: Vec<(usize, Mat4)>,
}

/// Triangles with one material. They move with a node, or with the joints of a skin.
pub struct Part {
    node: usize,
    skin: Option<usize>,
    pub material: Option<usize>,
    positions: Vec<Vec3>,
    /// Empty if the file has none. Then every triangle is flat, and has three vertices of its own.
    normals: Vec<Vec3>,
    /// Other shapes: how far each vertex and normal moves.
    shapes: Vec<(Vec<Vec3>, Vec<Vec3>)>,
    /// Up to four joints per item, and how strongly they pull. Each set has one item per vertex.
    pulls: Vec<Vec<([u16; 4], [f32; 4])>>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

impl Part {
    pub fn vertices(&self) -> usize {
        self.positions.len()
    }

    /// Rebuilds the vertices from a list of old ones, which may repeat some or leave some out.
    pub fn select(&mut self, old: &[u32]) {
        fn pick<T: Copy>(values: &mut Vec<T>, old: &[u32]) {
            if !values.is_empty() {
                *values = old.iter().map(|i| values[*i as usize]).collect();
            }
        }
        pick(&mut self.positions, old);
        pick(&mut self.normals, old);
        pick(&mut self.uvs, old);
        for (positions, normals) in &mut self.shapes {
            pick(positions, old);
            pick(normals, old);
        }
        for set in &mut self.pulls {
            pick(set, old);
        }
    }
}

enum Values {
    Translation(Vec<Vec3>),
    Rotation(Vec<Quat>),
    Scale(Vec<Vec3>),
    /// One list per key, joined together.
    Weights(Vec<f32>),
}

struct Channel {
    node: usize,
    times: Vec<f32>,
    values: Values,
    interpolation: Interpolation,
}

/// Something that can be between two keys.
trait Blend: Copy {
    fn linear(a: Self, b: Self, t: f32) -> Self;
    /// `keys` holds an incoming tangent, a value and an outgoing tangent. The tangents are per second.
    fn cubic(from: [Self; 3], to: [Self; 3], t: f32, seconds: f32) -> Self;
}

/// How much the two values and the two tangents count, on a smooth curve through both keys.
fn hermite(t: f32, seconds: f32) -> [f32; 4] {
    let (t2, t3) = (t * t, t * t * t);
    [
        2.0 * t3 - 3.0 * t2 + 1.0,
        (t3 - 2.0 * t2 + t) * seconds,
        3.0 * t2 - 2.0 * t3,
        (t3 - t2) * seconds,
    ]
}

macro_rules! blend {
    ($type:ty, $linear:expr) => {
        impl Blend for $type {
            fn linear(a: Self, b: Self, t: f32) -> Self {
                $linear(a, b, t)
            }
            fn cubic([_, a, out]: [Self; 3], [into, b, _]: [Self; 3], t: f32, seconds: f32) -> Self {
                let [wa, wo, wb, wi] = hermite(t, seconds);
                a * wa + out * wo + b * wb + into * wi
            }
        }
    };
}
blend!(f32, |a, b, t| a + (b - a) * t);
blend!(Vec3, |a: Vec3, b, t| a.lerp(b, t));
blend!(Quat, |a: Quat, b, t| a.slerp(b, t));

/// The keys around a moment: two neighbours, how far it is from the first to the second, and the seconds between them.
fn around(times: &[f32], time: f32) -> (usize, usize, f32, f32) {
    let after = times.partition_point(|t| *t <= time);
    if after == 0 || after == times.len() {
        let at = after.saturating_sub(1);
        return (at, at, 0.0, 0.0);
    }
    let seconds = times[after] - times[after - 1];
    (after - 1, after, (time - times[after - 1]) / seconds, seconds)
}

impl Channel {
    /// Value number `item` of the `width` values that each key has.
    fn sample<T: Blend>(&self, values: &[T], width: usize, item: usize, time: f32) -> T {
        let (a, b, t, seconds) = around(&self.times, time);
        match self.interpolation {
            Interpolation::Step => values[a * width + item],
            Interpolation::Linear => T::linear(values[a * width + item], values[b * width + item], t),
            Interpolation::CubicSpline => {
                let key = |k: usize| std::array::from_fn(|part| values[(k * 3 + part) * width + item]);
                T::cubic(key(a), key(b), t, seconds)
            }
        }
    }

    fn apply(&self, pose: &mut Pose, time: f32) {
        match &self.values {
            Values::Translation(v) => pose.translation = self.sample(v, 1, 0, time),
            Values::Rotation(v) => pose.rotation = self.sample(v, 1, 0, time).normalize(),
            Values::Scale(v) => pose.scale = self.sample(v, 1, 0, time),
            Values::Weights(v) => {
                let width = pose.weights.len();
                for (i, w) in pose.weights.iter_mut().enumerate() {
                    *w = self.sample(v, width, i, time);
                }
            }
        }
    }
}

/// One animation, from its first key to its last.
pub struct Animation {
    pub name: String,
    pub start: f32,
    pub seconds: f32,
    channels: Vec<Channel>,
}

impl Animation {
    /// Leaves everything where it is.
    pub fn none() -> Self {
        Self {
            name: String::new(),
            start: 0.0,
            seconds: 0.0,
            channels: vec![],
        }
    }
}

/// Where all vertices are at one moment.
pub struct Shape {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
}

pub struct Model {
    pub document: Document,
    pub blob: Vec<u8>,
    pub parts: Vec<Part>,
    /// Things in the file that a clip cannot show.
    pub left_out: BTreeSet<&'static str>,
    rest: Vec<Pose>,
    /// Nodes of the scene with their parents, which always come first.
    order: Vec<(usize, Option<usize>)>,
    skins: Vec<Skin>,
}

/// Puts a node and everything below it into `order`. Fails if a node is there twice, which could go on forever.
fn collect(document: &Document, order: &mut Vec<(usize, Option<usize>)>) -> Result<()> {
    let scene = document.default_scene().or_else(|| document.scenes().next());
    let scene = scene.context("the file has no scene")?;
    let mut seen = vec![false; document.nodes().len()];
    let mut waiting: Vec<(Node, Option<usize>)> = scene.nodes().map(|n| (n, None)).collect();
    while let Some((node, parent)) = waiting.pop() {
        ensure!(
            !std::mem::replace(&mut seen[node.index()], true),
            "a node is in the scene twice"
        );
        order.push((node.index(), parent));
        waiting.extend(node.children().map(|c| (c, Some(node.index()))));
    }
    Ok(())
}

/// Turns strips and fans into separate triangles. Gives nothing for points and lines.
fn triangles(mode: Mode, list: Vec<u32>) -> Option<Vec<u32>> {
    Some(match mode {
        Mode::Triangles => list[..list.len() / 3 * 3].to_vec(),
        Mode::TriangleStrip => {
            let turn = |(i, t): (usize, &[u32])| {
                if i % 2 == 0 {
                    [t[0], t[1], t[2]]
                } else {
                    [t[1], t[0], t[2]]
                }
            };
            list.windows(3).enumerate().flat_map(turn).collect()
        }
        Mode::TriangleFan => {
            let first = *list.first()?;
            list[1..].windows(2).flat_map(|t| [first, t[0], t[1]]).collect()
        }
        _ => return None,
    })
}

impl Model {
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let Gltf { document, blob } = Gltf::from_slice(bytes).context("this is not a GLB file that can be used")?;
        let blob = blob.context("this file has no data inside. Save the model as a single .glb file")?;
        for a in document.accessors() {
            ensure!(a.count() > 0, "the file has an empty list of numbers");
        }
        let mut order = vec![];
        collect(&document, &mut order)?;
        let mut model = Self {
            rest: document.nodes().map(|n| Self::pose(&n)).collect(),
            skins: vec![],
            parts: vec![],
            left_out: BTreeSet::new(),
            order,
            document,
            blob,
        };
        let document = model.document.clone();
        for skin in document.skins() {
            let reader = skin.reader(|b| model.buffer(b));
            let joints: Vec<_> = skin.joints().map(|n| n.index()).collect();
            let matrices: Vec<_> = match skin.inverse_bind_matrices() {
                Some(_) => reader
                    .read_inverse_bind_matrices()
                    .context("a skeleton's data is damaged")?
                    .map(|m| Mat4::from_cols_array_2d(&m))
                    .collect(),
                None => vec![Mat4::IDENTITY; joints.len()],
            };
            ensure!(matrices.len() >= joints.len(), "a skeleton has too few matrices");
            model.skins.push(Skin {
                joints: joints.into_iter().zip(matrices).collect(),
            });
        }
        for (n, _) in model.order.clone() {
            let node = document.nodes().nth(n).context("a node is missing")?;
            for primitive in node.mesh().iter().flat_map(|m| m.primitives()) {
                let part = model
                    .part(&node, &primitive)
                    .with_context(|| format!("cannot use the mesh of {:?}", node.name().unwrap_or("a node")))?;
                model.parts.extend(part);
            }
        }
        ensure!(!model.parts.is_empty(), "the file has no triangles to show");
        Ok(model)
    }

    fn buffer(&self, buffer: gltf::Buffer) -> Option<&[u8]> {
        matches!(buffer.source(), gltf::buffer::Source::Bin).then_some(&self.blob[..])
    }

    fn pose(node: &Node) -> Pose {
        let (translation, rotation, scale) = node.transform().decomposed();
        let shapes = node
            .mesh()
            .and_then(|m| m.primitives().map(|p| p.morph_targets().len()).max());
        let mut weights = node
            .weights()
            .or_else(|| node.mesh()?.weights())
            .unwrap_or(&[])
            .to_vec();
        weights.resize(shapes.unwrap_or(0), 0.0);
        Pose {
            translation: translation.into(),
            rotation: Quat::from_array(rotation),
            scale: scale.into(),
            weights,
        }
    }

    fn part(&mut self, node: &Node, primitive: &gltf::Primitive) -> Result<Option<Part>> {
        let reader = primitive.reader(|b| self.buffer(b));
        let positions = reader
            .read_positions()
            .context("its positions are damaged or not inside the file")?;
        let positions: Vec<Vec3> = positions.map(Vec3::from).collect();
        let count = positions.len();
        ensure!(positions.iter().all(|p| p.is_finite()), "a position is not a number");
        let list: Vec<u32> = match (primitive.indices(), reader.read_indices()) {
            (_, Some(indices)) => indices.into_u32().collect(),
            (None, _) => (0..count as u32).collect(),
            (Some(_), None) => bail!("its triangles are damaged"),
        };
        ensure!(
            list.iter().all(|i| (*i as usize) < count),
            "a triangle uses a vertex that does not exist"
        );
        let Some(indices) = triangles(primitive.mode(), list).filter(|t| !t.is_empty()) else {
            self.left_out.insert("points and lines");
            return Ok(None);
        };

        let material = primitive.material();
        let base = material.pbr_metallic_roughness().base_color_texture();
        let set = base.as_ref().map_or(0, |t| {
            t.texture_transform()
                .and_then(|m| m.tex_coord())
                .unwrap_or(t.tex_coord())
        });
        let mut uvs: Vec<[f32; 2]> = match reader.read_tex_coords(set) {
            Some(uvs) if base.is_some() => uvs.into_f32().collect(),
            _ => vec![[0.0; 2]; count],
        };
        if let Some(m) = base.and_then(|t| t.texture_transform()) {
            let ([ox, oy], (sin, cos), [sx, sy]) = (m.offset(), m.rotation().sin_cos(), m.scale());
            for [u, v] in &mut uvs {
                let (x, y) = (*u * sx, *v * sy);
                (*u, *v) = (cos * x + sin * y + ox, cos * y - sin * x + oy);
            }
        }
        let normals: Vec<Vec3> = reader.read_normals().map_or(vec![], |n| n.map(Vec3::from).collect());
        let mut shapes = vec![];
        for (moves, turns, _) in reader.read_morph_targets() {
            let list = |v: Option<Vec<Vec3>>| v.unwrap_or_else(|| vec![Vec3::ZERO; count]);
            shapes.push((
                list(moves.map(|m| m.map(Vec3::from).collect())),
                list(turns.map(|m| m.map(Vec3::from).collect())),
            ));
        }
        let mut pulls = vec![];
        let skin = node.skin().map(|s| s.index());
        if let Some(skin) = skin {
            let joints = self.skins[skin].joints.len();
            for set in 0.. {
                let (Some(j), Some(w)) = (reader.read_joints(set), reader.read_weights(set)) else {
                    break;
                };
                let set: Vec<_> = j.into_u16().zip(w.into_f32()).collect();
                let known = |(j, w): &([u16; 4], [f32; 4])| (0..4).all(|i| w[i] == 0.0 || (j[i] as usize) < joints);
                ensure!(set.iter().all(known), "a vertex follows a joint that does not exist");
                pulls.push(set);
            }
        }
        let lengths = [uvs.len()]
            .into_iter()
            .chain((!normals.is_empty()).then_some(normals.len()))
            .chain(shapes.iter().flat_map(|(p, n)| [p.len(), n.len()]))
            .chain(pulls.iter().map(Vec::len));
        for length in lengths {
            ensure!(length == count, "its lists have different lengths");
        }
        ensure!(
            uvs.iter().flatten().all(|x| x.is_finite()),
            "a texture position is not a number"
        );

        if let Some(colours) = reader.read_colors(0)
            && colours.into_rgb_f32().any(|c| c.iter().any(|x| *x < 0.99))
        {
            self.left_out.insert("colours of single vertices");
        }
        if material.alpha_mode() != gltf::material::AlphaMode::Opaque {
            self.left_out.insert("transparency");
        }
        if material.emissive_factor() != [0.0; 3] {
            self.left_out.insert("glow");
        }

        let flat = normals.is_empty();
        let mut part = Part {
            node: node.index(),
            skin: skin.filter(|_| !pulls.is_empty()),
            material: material.index(),
            positions,
            normals,
            shapes,
            pulls,
            uvs,
            indices,
        };
        if flat {
            let corners = std::mem::take(&mut part.indices);
            part.select(&corners);
            part.indices = (0..corners.len() as u32).collect();
        }
        Ok(Some(part))
    }

    pub fn animations(&self) -> Result<Vec<Animation>> {
        self.document.animations().map(|a| self.animation(&a)).collect()
    }

    fn animation(&self, animation: &gltf::Animation) -> Result<Animation> {
        let name = animation
            .name()
            .map_or_else(|| animation.index().to_string(), String::from);
        let mut channels = vec![];
        for channel in animation.channels() {
            let damaged = || format!("the animation {name:?} is damaged");
            let reader = channel.reader(|b| self.buffer(b));
            let times: Vec<f32> = reader.read_inputs().with_context(damaged)?.collect();
            let values = match reader.read_outputs().with_context(damaged)? {
                ReadOutputs::Translations(v) => Values::Translation(v.map(Vec3::from).collect()),
                ReadOutputs::Scales(v) => Values::Scale(v.map(Vec3::from).collect()),
                ReadOutputs::Rotations(v) => Values::Rotation(v.into_f32().map(Quat::from_array).collect()),
                ReadOutputs::MorphTargetWeights(v) => Values::Weights(v.into_f32().collect()),
            };
            let node = channel.target().node().index();
            let (count, width) = match &values {
                Values::Translation(v) | Values::Scale(v) => (v.len(), 1),
                Values::Rotation(v) => (v.len(), 1),
                Values::Weights(v) => (v.len(), self.rest[node].weights.len()),
            };
            let interpolation = channel.sampler().interpolation();
            let per_key = if interpolation == Interpolation::CubicSpline {
                3
            } else {
                1
            };
            let rising = times.iter().all(|t| t.is_finite()) && times.windows(2).all(|t| t[0] < t[1]);
            ensure!(rising && count >= times.len() * width * per_key, damaged());
            channels.push(Channel {
                node,
                times,
                values,
                interpolation,
            });
        }
        let ends = |pick: fn(&Channel) -> f32| channels.iter().map(pick);
        let start = ends(|c| c.times[0]).reduce(f32::min).unwrap_or(0.0);
        let end = ends(|c| c.times[c.times.len() - 1]).reduce(f32::max).unwrap_or(0.0);
        Ok(Animation {
            name,
            start,
            seconds: end - start,
            channels,
        })
    }

    /// Positions and normals of all parts, one after the other, at a moment of an animation.
    pub fn at(&self, animation: &Animation, time: f32) -> Result<Shape> {
        let mut poses = self.rest.clone();
        for c in &animation.channels {
            c.apply(&mut poses[c.node], time);
        }
        let mut world = vec![Mat4::IDENTITY; poses.len()];
        for (n, parent) in &self.order {
            let p = &poses[*n];
            let own = Mat4::from_scale_rotation_translation(p.scale, p.rotation, p.translation);
            world[*n] = parent.map_or(Mat4::IDENTITY, |p| world[p]) * own;
        }

        let total = self.parts.iter().map(Part::vertices).sum();
        let (mut positions, mut normals) = (Vec::with_capacity(total), Vec::with_capacity(total));
        for part in &self.parts {
            let joints: Vec<Mat4> = part.skin.map_or(vec![], |s| {
                self.skins[s].joints.iter().map(|(n, rest)| world[*n] * *rest).collect()
            });
            let weights = &poses[part.node].weights;
            let first = positions.len();
            for v in 0..part.vertices() {
                let mut position = part.positions[v];
                let mut normal = part.normals.get(v).copied().unwrap_or(Vec3::Y);
                for ((moves, turns), w) in part.shapes.iter().zip(weights) {
                    position += moves[v] * *w;
                    normal += turns[v] * *w;
                }
                let matrix = if joints.is_empty() {
                    world[part.node]
                } else {
                    let pulls = part
                        .pulls
                        .iter()
                        .flat_map(|set| (0..4).map(move |i| (set[v].0[i], set[v].1[i])));
                    let mut sum = Mat4::ZERO;
                    for (joint, weight) in pulls.filter(|(_, w)| *w != 0.0) {
                        sum += joints[joint as usize] * weight;
                    }
                    // Weights should add up to 1, but rounding in files means that they do not always.
                    let strength = sum.w_axis.w;
                    if strength > 0.0 {
                        sum * strength.recip()
                    } else {
                        world[part.node]
                    }
                };
                let moved = matrix * Vec4::from((position, 1.0));
                positions.push(moved.truncate());
                normals.push(turn(matrix, normal));
            }
            if part.normals.is_empty() {
                for corner in (first..positions.len()).step_by(3) {
                    let [a, b, c] = [0, 1, 2].map(|i| positions[corner + i]);
                    let normal = (b - a).cross(c - a).normalize_or(Vec3::Y);
                    normals[corner..corner + 3].fill(normal);
                }
            }
        }
        ensure!(
            positions.iter().all(|p| p.is_finite()),
            "a vertex moves infinitely far at {time:.2} s"
        );
        Ok(Shape {
            positions: positions.into_iter().map(Into::into).collect(),
            normals: normals.into_iter().map(Into::into).collect(),
        })
    }
}

/// Turns a normal with a surface. Unlike positions, normals must lean the other way when a surface is stretched.
fn turn(matrix: Mat4, normal: Vec3) -> Vec3 {
    let m = Mat3::from_mat4(matrix);
    let (x, y, z) = (m.x_axis, m.y_axis, m.z_axis);
    let turned = y.cross(z) * normal.x + z.cross(x) * normal.y + x.cross(y) * normal.z;
    // Mirroring turns the cross products around. Something that is shrunk to nothing has no direction left.
    (turned * m.determinant().signum()).normalize_or(Vec3::Y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_between_keys_follow_the_curve() {
        let channel = |interpolation, values| Channel {
            node: 0,
            times: vec![1.0, 3.0],
            values: Values::Weights(values),
            interpolation,
        };
        let at = |c: &Channel, time| {
            let Values::Weights(v) = &c.values else { unreachable!() };
            c.sample(v, 1, 0, time)
        };
        let step = channel(Interpolation::Step, vec![2.0, 6.0]);
        assert_eq!(
            [0.0, 1.0, 2.9, 3.0, 9.0].map(|t| at(&step, t)),
            [2.0, 2.0, 2.0, 6.0, 6.0]
        );
        let linear = channel(Interpolation::Linear, vec![2.0, 6.0]);
        assert_eq!(
            [0.0, 1.0, 1.5, 3.0, 9.0].map(|t| at(&linear, t)),
            [2.0, 2.0, 3.0, 6.0, 6.0]
        );
        // The curve x² from 1 to 3, whose slopes are 2 and 6.
        let cubic = channel(Interpolation::CubicSpline, vec![0.0, 1.0, 2.0, 6.0, 9.0, 0.0]);
        for t in [1.0f32, 1.5, 2.0, 2.75, 3.0] {
            assert!((at(&cubic, t) - t * t).abs() < 1e-5);
        }
    }

    #[test]
    fn normals_stay_upright_on_stretched_and_mirrored_surfaces() {
        // The line x + y = 0 stretched along x becomes x/3 + y = 0.
        let stretched = turn(
            Mat4::from_scale(Vec3::new(3.0, 1.0, 1.0)),
            Vec3::new(1.0, 1.0, 0.0).normalize(),
        );
        assert!(stretched.distance(Vec3::new(1.0, 3.0, 0.0).normalize()) < 1e-6);
        let mirrored = turn(Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0)), Vec3::X);
        assert!(mirrored.distance(Vec3::NEG_X) < 1e-6);
        assert_eq!(turn(Mat4::from_scale(Vec3::ZERO), Vec3::X), Vec3::Y);
    }

    #[test]
    fn strips_and_fans_become_triangles_that_face_the_same_way() {
        let of = |mode| triangles(mode, vec![0, 1, 2, 3]).unwrap_or_default();
        assert_eq!(of(Mode::Triangles), [0, 1, 2]);
        assert_eq!(of(Mode::TriangleStrip), [0, 1, 2, 2, 1, 3]);
        assert_eq!(of(Mode::TriangleFan), [0, 1, 2, 0, 2, 3]);
        assert!(triangles(Mode::Lines, vec![0, 1]).is_none());
    }
}
