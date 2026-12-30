//! Puts the base colours of all materials side by side in one picture, because a clip has only one.

use std::collections::{BTreeMap, HashMap};

use gltf::texture::{MagFilter, WrappingMode};

use crate::model::{Model, Part};

/// An image as rows of RGBA bytes.
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// Free space around each material's place, because video compression mixes neighbouring pixels.
const EDGE: usize = 8;
const SMALLEST: usize = 256;

fn wrap(i: i64, n: usize, mode: WrappingMode) -> usize {
    let n = n as i64;
    (match mode {
        WrappingMode::Repeat => i.rem_euclid(n),
        WrappingMode::ClampToEdge => i.clamp(0, n - 1),
        WrappingMode::MirroredRepeat => {
            let i = i.rem_euclid(2 * n);
            i.min(2 * n - 1 - i)
        }
    }) as usize
}

fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(c: f32) -> f32 {
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// What a material looks like, at any texture position.
struct Paint<'a> {
    image: Option<&'a Image>,
    /// In linear light.
    colour: [f32; 3],
    wrap: [WrappingMode; 2],
    sharp: bool,
}

impl Paint<'_> {
    /// Linear light at a texture position, between the nearest four pixels unless the texture asks for hard edges.
    fn at(&self, u: f32, v: f32, light: &[f32; 256]) -> [f32; 3] {
        let Some(image) = self.image else { return self.colour };
        let pixel = |x: i64, y: i64| {
            let (x, y) = (wrap(x, image.width, self.wrap[0]), wrap(y, image.height, self.wrap[1]));
            let at = (y * image.width + x) * 4;
            [0, 1, 2].map(|c| light[image.rgba[at + c] as usize])
        };
        let (x, y) = (u * image.width as f32, v * image.height as f32);
        let found = if self.sharp {
            pixel(x.floor() as i64, y.floor() as i64)
        } else {
            let (x, y) = (x - 0.5, y - 0.5);
            let (left, top) = (x.floor(), y.floor());
            let (fx, fy) = (x - left, y - top);
            let mut sum = [0.0; 3];
            for (dx, dy, w) in [
                (0, 0, (1.0 - fx) * (1.0 - fy)),
                (1, 0, fx * (1.0 - fy)),
                (0, 1, (1.0 - fx) * fy),
                (1, 1, fx * fy),
            ] {
                let p = pixel(left as i64 + dx, top as i64 + dy);
                for c in 0..3 {
                    sum[c] += p[c] * w;
                }
            }
            sum
        };
        [0, 1, 2].map(|c| found[c] * self.colour[c])
    }
}

/// The part of a texture that a material uses.
#[derive(Clone, Copy)]
struct Region {
    min: [f32; 2],
    max: [f32; 2],
}

impl Region {
    fn include(&mut self, uv: &[f32; 2]) {
        self.min = [self.min[0].min(uv[0]), self.min[1].min(uv[1])];
        self.max = [self.max[0].max(uv[0]), self.max[1].max(uv[1])];
    }
}

/// Moves each triangle to the start of a repeating texture, so that far copies of it need no space of their own.
/// Vertices whose triangles move differently become several.
fn bring_together(part: &mut Part, wrap: [WrappingMode; 2]) -> Region {
    let (mut old, mut uvs) = (vec![], vec![]);
    let mut places: HashMap<(u32, [i32; 2]), u32> = HashMap::new();
    for corners in part.indices.as_chunks_mut::<3>().0 {
        let shift = [0, 1].map(|axis| {
            let least = corners
                .iter()
                .map(|i| part.uvs[*i as usize][axis])
                .fold(f32::INFINITY, f32::min);
            match wrap[axis] {
                WrappingMode::Repeat => (least + 1e-3).floor() as i32,
                WrappingMode::MirroredRepeat => ((least + 1e-3) / 2.0).floor() as i32 * 2,
                WrappingMode::ClampToEdge => 0,
            }
        });
        for i in corners {
            *i = *places.entry((*i, shift)).or_insert_with(|| {
                let uv = part.uvs[*i as usize];
                uvs.push([uv[0] - shift[0] as f32, uv[1] - shift[1] as f32]);
                old.push(*i);
                old.len() as u32 - 1
            });
        }
    }
    part.select(&old);
    let mut region = Region {
        min: [f32::INFINITY; 2],
        max: [f32::NEG_INFINITY; 2],
    };
    for uv in &uvs {
        region.include(uv);
    }
    part.uvs = uvs;
    region
}

/// Finds a place for each size in a square picture, in rows. Gives the left top corners.
fn arrange(sizes: &[[usize; 2]], side: usize) -> Option<Vec<[usize; 2]>> {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by_key(|i| std::cmp::Reverse(sizes[*i][1]));
    let mut places = vec![[0; 2]; sizes.len()];
    let (mut x, mut y, mut row) = (0, 0, 0);
    for i in order {
        let [w, h] = sizes[i];
        if x + w > side {
            (x, y, row) = (0, y + row, 0);
        }
        if x + w > side || y + h > side {
            return None;
        }
        places[i] = [x, y];
        x += w;
        row = row.max(h);
    }
    Some(places)
}

/// The picture of all materials, as rows of RGB bytes.
pub struct Atlas {
    pub side: usize,
    pub rgb: Vec<u8>,
    /// How many picture pixels there are for each texture pixel. Below 1, detail is lost.
    pub scale: f32,
}

impl Atlas {
    /// The picture as I420 in the colours of BT.709: brightness for each pixel, then two lists of colour
    /// differences for each block of four.
    #[cfg(any(target_arch = "wasm32", test))]
    pub fn yuv(&self) -> Vec<u8> {
        let (side, half) = (self.side, self.side / 2);
        let at = |x: usize, y: usize| {
            let i = (y * side + x) * 3;
            [0, 1, 2].map(|c| self.rgb[i + c] as f32 / 255.0)
        };
        let brightness = |[r, g, b]: [f32; 3]| 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let mut out = Vec::with_capacity(side * side * 3 / 2);
        for y in 0..side {
            out.extend((0..side).map(|x| (16.5 + 219.0 * brightness(at(x, y))) as u8));
        }
        // Blue first, then red.
        for (colour, range) in [(2, 1.8556), (0, 1.5748)] {
            for y in 0..half {
                out.extend((0..half).map(|x| {
                    let block = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| at(x * 2 + dx, y * 2 + dy));
                    let difference: f32 = block.iter().map(|p| p[colour] - brightness(*p)).sum();
                    (128.5 + 224.0 * difference / 4.0 / range) as u8
                }));
            }
        }
        out
    }
}

/// Paints the picture, and points every vertex of the model at its new place there.
/// `images` are the file's images, where they are needed. `largest` limits the picture's side.
/// Gives nothing if there are more materials than fit.
pub fn build(model: &mut Model, images: &BTreeMap<usize, Image>, largest: usize) -> Option<Atlas> {
    let mut paints: BTreeMap<Option<usize>, Paint> = BTreeMap::new();
    let mut regions: BTreeMap<Option<usize>, Region> = BTreeMap::new();
    let document = model.document.clone();
    for part in &mut model.parts {
        let paint = paints.entry(part.material).or_insert_with(|| {
            let material = part.material.and_then(|m| document.materials().nth(m));
            let surface = material.as_ref().map(|m| m.pbr_metallic_roughness());
            let [r, g, b, _] = surface.as_ref().map_or([1.0; 4], |s| s.base_color_factor());
            let texture = surface.and_then(|s| s.base_color_texture()).map(|t| t.texture());
            let sampler = texture.as_ref().map(|t| t.sampler());
            Paint {
                image: texture.as_ref().and_then(|t| images.get(&t.source().index())),
                colour: [r, g, b].map(|c| c.clamp(0.0, 1.0)),
                wrap: sampler
                    .as_ref()
                    .map_or([WrappingMode::Repeat; 2], |s| [s.wrap_s(), s.wrap_t()]),
                sharp: sampler.is_some_and(|s| s.mag_filter() == Some(MagFilter::Nearest)),
            }
        });
        let used = bring_together(part, paint.wrap);
        let region = regions.entry(part.material).or_insert(used);
        region.include(&used.min);
        region.include(&used.max);
    }

    // Texture pixels that each material needs. A plain colour needs just one.
    let needs: Vec<[f32; 2]> = paints
        .iter()
        .map(|(m, paint)| {
            let size = paint.image.map_or([0.0; 2], |i| [i.width as f32, i.height as f32]);
            [0, 1].map(|axis| ((regions[m].max[axis] - regions[m].min[axis]) * size[axis]).max(1.0))
        })
        .collect();
    let sizes = |scale: f32| -> Vec<[usize; 2]> {
        needs
            .iter()
            .map(|n| n.map(|n| ((n * scale).ceil().min(1e6) as usize).max(8).next_multiple_of(2) + 2 * EDGE))
            .collect()
    };
    // Twice the texture's size keeps colours sharp, because video stores them at half the resolution.
    let mut scale = 2.0;
    let (side, places, sizes) = loop {
        let sizes = sizes(scale);
        let mut side = SMALLEST.min(largest);
        let found = loop {
            match arrange(&sizes, side) {
                Some(places) => break Some(places),
                None if side < largest => side = (side * 2).min(largest),
                None => break None,
            }
        };
        if let Some(places) = found {
            break (side, places, sizes);
        }
        scale *= 0.95;
        if scale < 1e-4 {
            return None;
        }
    };

    let light: [f32; 256] = std::array::from_fn(|i| to_linear(i as f32 / 255.0));
    let mut rgb = vec![0; side * side * 3];
    let mut slots = BTreeMap::new();
    for (i, (material, paint)) in paints.iter().enumerate() {
        let (region, [w, h]) = (regions[material], [sizes[i][0] - 2 * EDGE, sizes[i][1] - 2 * EDGE]);
        let step = [
            (region.max[0] - region.min[0]) / w as f32,
            (region.max[1] - region.min[1]) / h as f32,
        ];
        // When making a texture smaller, look at several of its pixels for each new one.
        let looks = paint.image.map_or(1, |p| {
            let covered = (step[0] * p.width as f32).max(step[1] * p.height as f32);
            (covered.ceil() as usize).clamp(1, 8)
        });
        for y in 0..h + 2 * EDGE {
            for x in 0..w + 2 * EDGE {
                let mut sum = [0.0; 3];
                for look in 0..looks * looks {
                    let part = [look % looks, look / looks].map(|l| (l as f32 + 0.5) / looks as f32);
                    // The edge around it repeats the outermost pixels.
                    let at =
                        |pixel: usize, part: f32, n: usize| (pixel as f32 + part - EDGE as f32).clamp(0.0, n as f32);
                    let u = region.min[0] + at(x, part[0], w) * step[0];
                    let v = region.min[1] + at(y, part[1], h) * step[1];
                    let found = paint.at(u, v, &light);
                    for c in 0..3 {
                        sum[c] += found[c];
                    }
                }
                let out = ((places[i][1] + y) * side + places[i][0] + x) * 3;
                for c in 0..3 {
                    rgb[out + c] = (to_srgb(sum[c] / (looks * looks) as f32) * 255.0 + 0.5) as u8;
                }
            }
        }
        slots.insert(*material, (region, places[i], [w, h]));
    }
    for part in &mut model.parts {
        let (region, place, size) = slots[&part.material];
        for uv in &mut part.uvs {
            for axis in 0..2 {
                let width = region.max[axis] - region.min[axis];
                // A material that uses a single point gets the middle of its place.
                let along = if width > 0.0 {
                    (uv[axis] - region.min[axis]) / width
                } else {
                    0.5
                };
                uv[axis] = ((place[axis] + EDGE) as f32 + along * size[axis] as f32) / side as f32;
            }
        }
    }
    Some(Atlas { side, rgb, scale })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_outside_a_texture_wrap_as_the_file_says() {
        let of = |mode| [-3, -1, 0, 2, 3, 5, 6].map(|i| wrap(i, 3, mode));
        assert_eq!(of(WrappingMode::Repeat), [0, 2, 0, 2, 0, 2, 0]);
        assert_eq!(of(WrappingMode::ClampToEdge), [0, 0, 0, 2, 2, 2, 2]);
        assert_eq!(of(WrappingMode::MirroredRepeat), [2, 0, 0, 2, 2, 0, 0]);
    }

    #[test]
    fn places_do_not_overlap() {
        let sizes = [[60, 20], [30, 50], [40, 50], [90, 10], [10, 10]];
        let places = arrange(&sizes, 100).unwrap();
        let mut used = vec![false; 100 * 100];
        for (size, place) in sizes.iter().zip(places) {
            for y in place[1]..place[1] + size[1] {
                for x in place[0]..place[0] + size[0] {
                    assert!(!std::mem::replace(&mut used[y * 100 + x], true));
                }
            }
        }
        assert!(arrange(&sizes, 80).is_none());
    }

    #[test]
    fn colours_become_video_colours() {
        let of = |rgb: [u8; 3]| {
            let atlas = Atlas {
                side: 2,
                rgb: rgb.repeat(4),
                scale: 1.0,
            };
            let yuv = atlas.yuv();
            assert_eq!(yuv.len(), 6);
            assert!(yuv[..4].iter().all(|y| *y == yuv[0]));
            [yuv[0], yuv[4], yuv[5]]
        };
        assert_eq!(of([0, 0, 0]), [16, 128, 128]);
        assert_eq!(of([255, 255, 255]), [235, 128, 128]);
        assert_eq!(of([255, 0, 0]), [63, 102, 240]);
        assert_eq!(of([0, 255, 0]), [173, 42, 26]);
        assert_eq!(of([0, 0, 255]), [32, 240, 118]);
    }

    #[test]
    fn light_survives_the_trip_to_linear_and_back() {
        for i in 0..=255 {
            let c = i as f32 / 255.0;
            assert!((to_srgb(to_linear(c)) - c).abs() < 1e-5);
        }
    }
}
