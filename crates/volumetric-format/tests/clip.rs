use std::process::Command;

use volumetric_core::{Fps, Packet, Topology};
use volumetric_format::*;

const FRAMES: u32 = 12;

fn fps() -> Fps {
    Fps::new(30, 1).unwrap()
}

/// Real VP9, because the reader checks the bitstream. Needs FFmpeg, as `pack` does.
fn webm(args: &[&str]) -> Vec<u8> {
    let mut c = Command::new("ffmpeg");
    c.args(["-v", "error", "-f", "lavfi", "-i", "testsrc=size=64x48:rate=30"])
        .args(args);
    let out = c
        .args(["-f", "webm", "-"])
        .output()
        .expect("FFmpeg is needed for this test");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

fn vp9(frames: u32) -> Vec<u8> {
    webm(&[
        "-frames:v",
        &frames.to_string(),
        "-pix_fmt",
        "yuv420p",
        "-c:v",
        "libvpx-vp9",
        "-g",
        "5",
    ])
}

fn meshes(frames: u32) -> Vec<Packet> {
    let keys = [0, 1, 2, 7];
    (0..frames)
        .map(|frame| {
            let keyframe = *keys.iter().rfind(|k| **k <= frame).unwrap();
            let vertices = 3 + keyframe as usize;
            Packet {
                frame,
                keyframe,
                positions: (0..vertices).map(|i| [i as f32, frame as f32, -1.5]).collect(),
                normals: vec![[0.0, 0.0, 1.0]; vertices],
                topology: (frame == keyframe).then(|| Topology {
                    indices: vec![0, 1, 2],
                    uvs: vec![[0.5, 0.25]; vertices],
                }),
            }
        })
        .collect()
}

#[test]
fn clips_survive_a_round_trip() {
    let source = read_source_video(&vp9(FRAMES)).unwrap();
    let geometry = meshes(FRAMES);
    let file = write_clip(fps(), &source, &geometry).unwrap();
    let clip = read_clip(&file).unwrap();
    assert_eq!((clip.fps, clip.width, clip.height), (fps(), 64, 48));
    assert_eq!(clip.geometry, geometry);
    assert_eq!(clip.video.len(), FRAMES as usize);
    assert_eq!(clip.video.iter().filter(|p| p.key).count(), 3);

    let s = ClipSummary::new(&clip);
    assert_eq!(
        (s.max_vertices, s.max_indices, s.min, s.max),
        (10, 3, [0.0, 0.0, -1.5], [9.0, 11.0, -1.5])
    );
    let text = describe("my clip.mkv", &s).unwrap();
    let media = parse_descriptor(&text).unwrap();
    assert_eq!(
        (media.uri.as_str(), media.video_codec.as_str()),
        ("my%20clip.mkv", "vp09.00.10.08")
    );
    assert_eq!(media.file_name().as_deref(), Some("my clip.mkv"));
    for elsewhere in [
        "../x.mkv",
        "a%2Fb.mkv",
        "https://example.com/x.mkv",
        "bad%4",
        "%FF",
        "..",
    ] {
        assert_eq!(
            MediaRef {
                uri: elsewhere.into(),
                ..media.clone()
            }
            .file_name(),
            None,
            "{elsewhere}"
        );
    }
}

#[test]
fn mismatched_inputs_are_refused() {
    let source = read_source_video(&vp9(FRAMES)).unwrap();
    let error = |fps, meshes: &[Packet]| write_clip(fps, &source, meshes).unwrap_err().to_string();
    assert_eq!(
        error(fps(), &meshes(FRAMES - 1)),
        "the video has 12 frames but there are 11 meshes"
    );
    assert!(error(Fps::new(25, 1).unwrap(), &meshes(FRAMES)).contains("does not fit a constant 25 fps"));
    let vp8 = webm(&["-frames:v", "3", "-c:v", "libvpx"]);
    assert_eq!(
        read_source_video(&vp8).err().unwrap().to_string(),
        "the video must be VP9, not V_VP8"
    );
    let deep = webm(&["-frames:v", "3", "-pix_fmt", "yuv444p", "-c:v", "libvpx-vp9"]);
    assert!(
        read_source_video(&deep)
            .err()
            .unwrap()
            .to_string()
            .contains("8-bit 4:2:0")
    );
    assert!(read_source_video(b"nonsense").is_err());
}

/// Damaged files must be refused or read as a valid clip. They must never panic.
#[test]
// matroska-demuxer 0.8.3 computes i16::MIN.abs() on some damaged files. Debug builds panic there,
// while release builds, which the player uses, return an ordinary error.
#[cfg_attr(debug_assertions, ignore = "run with --release")]
fn damaged_clips_never_panic() {
    let source = read_source_video(&vp9(FRAMES)).unwrap();
    let good = write_clip(fps(), &source, &meshes(FRAMES)).unwrap();
    for n in 0..good.len() {
        for value in [0x00, 0xFF, good[n] ^ 0x80, good[n].wrapping_add(1)] {
            let mut b = good.clone();
            b[n] = value;
            let _ = read_clip(&b);
        }
        assert!(read_clip(&good[..n]).is_err(), "accepted a file cut at byte {n}");
    }
}

#[test]
fn unusable_descriptors_are_refused() {
    let error = |t: &str| parse_descriptor(t).unwrap_err().to_string();
    assert!(error("{").starts_with("this is not a glTF file"));
    assert_eq!(error("{}"), "this is not a glTF 2.0 file");
    assert_eq!(
        error(r#"{"asset":{"version":"2.0"}}"#),
        "the glTF file does not name any timed media"
    );
    let unknown = error(r#"{"asset":{"version":"2.0"},"extensionsRequired":["KHR_other"]}"#);
    assert!(unknown.contains("KHR_other"));
}
