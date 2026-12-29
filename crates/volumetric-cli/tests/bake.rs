//! Bakes a model made here, and checks the clip against what the model says.

use std::{
    f32::consts::FRAC_PI_2,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use serde_json::{Value, json};
use volumetric_format::{Clip, read_clip};

/// Collects a GLB file's numbers.
#[derive(Default)]
struct Glb {
    data: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Glb {
    fn view(&mut self, bytes: &[u8]) -> usize {
        self.data.resize(self.data.len().next_multiple_of(4), 0);
        self.views
            .push(json!({"buffer": 0, "byteOffset": self.data.len(), "byteLength": bytes.len()}));
        self.data.extend(bytes);
        self.views.len() - 1
    }

    fn accessor(&mut self, bytes: &[u8], component: u32, kind: &str, count: usize) -> usize {
        let view = self.view(bytes);
        self.accessors
            .push(json!({"bufferView": view, "componentType": component, "type": kind, "count": count}));
        self.accessors.len() - 1
    }

    fn floats<const N: usize>(&mut self, values: &[[f32; N]]) -> usize {
        let bytes: Vec<u8> = values.iter().flatten().flat_map(|x| x.to_le_bytes()).collect();
        let kind = ["", "SCALAR", "VEC2", "VEC3", "VEC4"].get(N).copied().unwrap_or("MAT4");
        let index = self.accessor(&bytes, 5126, kind, values.len());
        if N == 3 || N == 1 {
            let end = |f: fn(f32, f32) -> f32| -> Vec<f32> {
                (0..N).map(|i| values.iter().map(|v| v[i]).reduce(f).unwrap()).collect()
            };
            self.accessors[index]["min"] = json!(end(f32::min));
            self.accessors[index]["max"] = json!(end(f32::max));
        }
        index
    }

    fn write(self, path: &Path, mut gltf: Value, change: impl Fn(&mut Value)) {
        gltf["asset"] = json!({"version": "2.0"});
        gltf["buffers"] = json!([{"byteLength": self.data.len()}]);
        gltf["bufferViews"] = json!(self.views);
        gltf["accessors"] = json!(self.accessors);
        change(&mut gltf);
        let mut text = gltf.to_string().into_bytes();
        text.resize(text.len().next_multiple_of(4), b' ');
        let mut data = self.data;
        data.resize(data.len().next_multiple_of(4), 0);
        let mut out = b"glTF\x02\0\0\0".to_vec();
        out.extend((28 + text.len() as u32 + data.len() as u32).to_le_bytes());
        for (kind, chunk) in [(b"JSON", text), (b"BIN\0", data)] {
            out.extend((chunk.len() as u32).to_le_bytes());
            out.extend(kind);
            out.extend(chunk);
        }
        fs::write(path, out).unwrap();
    }
}

fn ffmpeg(args: &[&str], input: &[u8]) -> Vec<u8> {
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input).unwrap();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    out.stdout
}

/// A 64x64 PNG with red, green, blue and yellow quarters.
fn quarters() -> Vec<u8> {
    let mut ppm = b"P6 64 64 255\n".to_vec();
    for i in 0..64 * 64 {
        ppm.extend([[220, 30, 30], [30, 180, 30], [30, 30, 220], [220, 220, 30]][i / 64 / 32 * 2 + i % 64 / 32]);
    }
    ffmpeg(
        &["-f", "ppm_pipe", "-i", "-", "-c:v", "png", "-f", "image2pipe", "-"],
        &ppm,
    )
}

const SQUARE: [[f32; 3]; 4] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]];

/// Four squares: one slides on a turned parent, one hangs on a skeleton, one changes shape and one stands still.
fn model(path: &Path, change: impl Fn(&mut Value)) {
    let mut glb = Glb::default();
    let image = glb.view(&quarters());
    let square = glb.floats(&SQUARE);
    let normals = glb.floats(&[[0.0, 0.0, 1.0]; 4]);
    let indices = glb.accessor(&[0, 1, 2, 0, 2, 3], 5121, "SCALAR", 6);
    // The texture is seen twice as wide as it is, starting at its third copy.
    let uvs = glb.floats(&[[2.0, 1.0], [4.0, 1.0], [4.0, 0.0], [2.0, 0.0]]);
    let grown = glb.floats(&[[0.0, 0.0, 0.0], [0.0; 3], [0.0, 2.0, 0.0], [0.0, 2.0, 0.0]]);
    let joints = glb.accessor(&[0, 1, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0], 5121, "VEC4", 4);
    let weights = glb.floats(&[[1.0f32, 0.0, 0.0, 0.0]; 4]);
    let bind = |x: f32| {
        [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, x, 0.0, 0.0, 1.0f32,
        ]
    };
    let binds = glb.floats(&[bind(0.0), bind(-5.0)]);
    // Starts at 0.5 s and lasts 1 s.
    let times = glb.floats(&[[0.5f32], [1.5]]);
    let slide = glb.floats(&[[0.0, 0.0, 0.0], [3.0, 0.0, 0.0]]);
    let grow = glb.floats(&[[0.0f32], [1.0]]);
    let mesh = |attributes: Value, material: usize| json!({"attributes": attributes, "indices": indices, "material": material});
    let mut shape = mesh(json!({"POSITION": square}), 1);
    shape["targets"] = json!([{"POSITION": grown}]);
    let (sin, cos) = (FRAC_PI_2 / 2.0).sin_cos();
    let gltf = json!({
        "scene": 0,
        "scenes": [{"nodes": [0, 2, 3, 5]}],
        "nodes": [
            {"translation": [0.0, 0.0, 8.0], "rotation": [0.0, 0.0, sin, cos], "children": [1]},
            {"mesh": 0},
            {"mesh": 1, "skin": 0, "translation": [100.0, 0.0, 0.0]},
            {"translation": [0.0, 0.0, -2.0], "children": [4]},
            {"translation": [5.0, 0.0, 0.0]},
            {"mesh": 2, "translation": [0.0, 0.0, 4.0]},
        ],
        "meshes": [
            {"primitives": [mesh(json!({"POSITION": square, "NORMAL": normals, "TEXCOORD_0": uvs}), 0)]},
            {"primitives": [mesh(json!({"POSITION": square, "NORMAL": normals, "JOINTS_0": joints, "WEIGHTS_0": weights}), 1)]},
            {"primitives": [shape], "weights": [0.0]},
        ],
        "skins": [{"joints": [3, 4], "inverseBindMatrices": binds}],
        "materials": [
            {"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}},
            {"pbrMetallicRoughness": {"baseColorFactor": [0.0, 0.2122, 1.0, 1.0]}},
        ],
        "textures": [{"source": 0}],
        "images": [{"bufferView": image, "mimeType": "image/png"}],
        "animations": [
            {
                "name": "move",
                "samplers": [
                    {"input": times, "output": slide},
                    {"input": times, "output": grow},
                ],
                "channels": [
                    {"sampler": 0, "target": {"node": 1, "path": "translation"}},
                    {"sampler": 0, "target": {"node": 3, "path": "translation"}},
                    {"sampler": 1, "target": {"node": 5, "path": "weights"}},
                ],
            },
        ],
    });
    glb.write(path, gltf, change);
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn at(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().into()
    }
    fn bake(&self, extra: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_volumetric"))
            .args(["bake", &self.at("model.glb"), &self.at("clip.gltf")])
            .args(extra)
            .output()
            .unwrap()
    }
    fn refused(&self, extra: &[&str], message: &str) {
        let o = self.bake(extra);
        let e = String::from_utf8_lossy(&o.stderr).to_string();
        assert!(
            !o.status.success() && e.contains(message) && !e.contains("panicked"),
            "{message}: {e}"
        );
    }
    fn clip(&self) -> Clip {
        read_clip(&fs::read(self.at("clip.mkv")).unwrap()).unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

/// Whether a frame has a vertex here, and that vertex's texture position.
fn find(clip: &Clip, frame: usize, wanted: [f32; 3]) -> Option<[f32; 2]> {
    let near = |p: &[f32; 3]| (0..3).all(|i| (p[i] - wanted[i]).abs() < 2e-3);
    let at = clip.geometry[frame].positions.iter().position(near)?;
    Some(clip.geometry[0].topology.as_ref().unwrap().uvs[at])
}

#[test]
fn every_kind_of_movement_and_colour_arrives() {
    let folder = Folder::new("bake");
    model(&folder.0.join("model.glb"), |_| {});
    let o = folder.bake(&[]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let clip = folder.clip();
    assert_eq!((clip.geometry.len(), clip.video.len()), (30, 30));
    assert!(clip.geometry.iter().all(|p| p.is_keyframe() == (p.frame == 0)));

    let size = 512;
    let picture = ffmpeg(
        &[
            "-i",
            &folder.at("clip.mkv"),
            "-frames:v",
            "1",
            "-vf",
            "scale=in_color_matrix=bt709",
            "-pix_fmt",
            "rgb24",
            "-f",
            "rawvideo",
            "-",
        ],
        &[],
    );
    assert_eq!(
        picture.len(),
        size * size * 3,
        "the picture should be as small as possible"
    );
    let colour = |[u, v]: [f32; 2]| {
        let at = ((v * size as f32) as usize * size + (u * size as f32) as usize) * 3;
        [picture[at], picture[at + 1], picture[at + 2]]
    };
    let is = |found: [u8; 3], wanted: [u8; 3]| {
        let near = (0..3).all(|i| found[i].abs_diff(wanted[i]) < 12);
        assert!(near, "{found:?} instead of {wanted:?}");
    };

    for frame in [0, 10, 29] {
        let t = frame as f32 / 30.0;
        // Slides 3 to the right, which its parent turns to upwards. Its corners are at 2, 1 and so on.
        let corners = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]
            .map(|[x, y]: [f32; 2]| find(&clip, frame, [-y, x + 3.0 * t, 8.0]).expect("the sliding square"));
        // The texture is there twice: check the middle of the lower quarters, and of one copy further.
        let [a, b, _, d] = corners;
        let inside = |x: f32, y: f32| colour([a[0] + (b[0] - a[0]) * x, a[1] + (d[1] - a[1]) * y]);
        is(inside(0.125, 0.25), [30, 30, 220]);
        is(inside(0.375, 0.25), [220, 220, 30]);
        is(inside(0.625, 0.75), [220, 30, 30]);
        is(inside(0.875, 0.75), [30, 180, 30]);

        // The skeleton moves by 3 and hangs 2 back. The mesh node's own place does not count.
        // Joint 1 starts at 5 and its matrix takes that away again, so both joints agree.
        for [x, y, z] in SQUARE {
            let uv = find(&clip, frame, [x + 3.0 * t, y, z]).expect("the square on a skeleton");
            is(colour(uv), [0, 127, 255]);
        }
        // Its upper edge rises by 2.
        for [x, y, _] in SQUARE {
            find(&clip, frame, [x, y * (1.0 + 2.0 * t), 4.0]).expect("the square that changes shape");
        }
    }
    for n in &clip.geometry[15].normals {
        assert!(n[2] > 0.999, "{n:?}");
    }
}

#[test]
fn problems_are_explained() {
    let folder = Folder::new("refused");
    let path = folder.0.join("model.glb");
    let with = |change: &dyn Fn(&mut Value)| model(&path, change);
    with(&|_| {});
    folder.refused(&["--animation", "run"], "there is no animation \"run\"");
    let whole = fs::read(&path).unwrap();
    fs::write(&path, &whole[..whole.len() / 2]).unwrap();
    folder.refused(&[], "cannot use");
    fs::write(&path, "v 0 0 0").unwrap();
    folder.refused(&[], "not a GLB file");
    with(&|g| g["animations"] = json!([]));
    folder.refused(&[], "no animation");
    with(&|g| {
        let mut second = g["animations"][0].clone();
        second["name"] = json!("other");
        g["animations"].as_array_mut().unwrap().push(second);
    });
    folder.refused(
        &[],
        "has 2 animations. Choose one with --animation:\n  move (1.00 s)\n  other (1.00 s)",
    );
    // Nodes that contain each other.
    with(&|g| g["nodes"][1]["children"] = json!([0]));
    folder.refused(&[], "twice");
    // A list that ends far outside the file.
    with(&|g| g["accessors"][0]["count"] = json!(4_000_000_000u32));
    folder.refused(&[], "damaged");
    // The library misses this one when it opens the file, and panics later.
    with(&|g| g["animations"][0]["channels"][0]["target"]["path"] = json!("rotatiom"));
    folder.refused(&[], "probably damaged");
    // Files that are none of the model's business.
    fs::write(folder.0.join("ok.png"), quarters()).unwrap();
    for uri in [
        "../ok.png",
        "/etc/hostname",
        "%2e%2e/ok.png",
        "https://example.com/a.png",
        "file:ok.png",
        "..\\ok.png",
    ] {
        with(&|g| g["images"][0] = json!({"uri": uri}));
        folder.refused(&[], "only files in the model's folder");
    }
    with(&|g| g["images"][0] = json!({"uri": "missing.png"}));
    folder.refused(&[], "cannot read");
    fs::write(folder.0.join("list.png"), "#EXTM3U\n/etc/hostname\n").unwrap();
    with(&|g| g["images"][0] = json!({"uri": "list.png"}));
    folder.refused(&[], "only PNG, JPEG and WebP");
    assert!(!folder.0.join("clip.gltf").exists() && !folder.0.join("clip.mkv").exists());

    with(&|g| g["images"][0] = json!({"uri": "./ok%2Epng"}));
    let o = folder.bake(&["--fps", "10"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(folder.clip().geometry.len(), 10);
}
