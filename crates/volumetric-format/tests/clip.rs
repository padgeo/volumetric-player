use std::process::Command;

use volumetric_core::{Fps, Grid, Packet, Topology};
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
    let source = read_source_video(&vp9(FRAMES), true).unwrap();
    let geometry = meshes(FRAMES);
    let file = write_clip(fps(), &source, &geometry, None).unwrap();
    let clip = read_clip(&file).unwrap();
    assert_eq!((clip.fps, clip.width, clip.height), (fps(), 64, 48));
    assert_eq!(clip.geometry, geometry);
    assert_eq!(clip.video.len(), FRAMES as usize);
    assert_eq!(clip.video.iter().filter(|p| p.key).count(), 3);

    let s = ClipSummary::new(&clip);
    assert_eq!(
        (s.extent.max_vertices, s.extent.max_indices, s.extent.min, s.extent.max),
        (10, 3, [0.0, 0.0, -1.5], [9.0, 11.0, -1.5])
    );
    let text = describe("my clip.mkv", &s, false).unwrap();
    let unlit = parse_descriptor(&describe("x.mkv", &s, true).unwrap()).unwrap().unlit;
    assert!(unlit && !parse_descriptor(&text).unwrap().unlit);
    let media = parse_descriptor(&text).unwrap();
    assert_eq!(media.extent, s.extent);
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
fn compressed_clips_keep_their_structure() {
    let source = read_source_video(&vp9(FRAMES), true).unwrap();
    let geometry = meshes(FRAMES);
    let grid = Grid::fit(&geometry, 16);
    let clip = read_clip(&write_clip(fps(), &source, &geometry, Some(grid)).unwrap()).unwrap();
    assert_eq!(clip.geometry.len(), geometry.len());
    for (a, b) in geometry.iter().zip(&clip.geometry) {
        assert_eq!(
            (a.frame, a.keyframe, a.is_keyframe()),
            (b.frame, b.keyframe, b.is_keyframe())
        );
        for (a, b) in a.positions.as_flattened().iter().zip(b.positions.as_flattened()) {
            assert!((a - b).abs() < 0.0002, "{a} became {b}");
        }
    }
}

#[test]
fn mismatched_inputs_are_refused() {
    let source = read_source_video(&vp9(FRAMES), true).unwrap();
    let error = |fps, meshes: &[Packet]| write_clip(fps, &source, meshes, None).unwrap_err().to_string();
    assert_eq!(
        error(fps(), &meshes(FRAMES - 1)),
        "the video has 12 frames but there are 11 meshes"
    );
    assert!(error(Fps::new(25, 1).unwrap(), &meshes(FRAMES)).contains("does not fit a constant 25 fps"));
    let vp8 = webm(&["-frames:v", "3", "-c:v", "libvpx"]);
    assert_eq!(
        read_source_video(&vp8, true).err().unwrap().to_string(),
        "the video must be VP9, not V_VP8"
    );
    let deep = webm(&["-frames:v", "3", "-pix_fmt", "yuv444p", "-c:v", "libvpx-vp9"]);
    assert!(
        read_source_video(&deep, true)
            .err()
            .unwrap()
            .to_string()
            .contains("8-bit 4:2:0")
    );
    assert!(read_source_video(b"nonsense", true).is_err());
}

/// Damaged files must be refused or read as a valid clip. They must never panic.
#[test]
fn damaged_clips_never_panic() {
    let source = read_source_video(&with_sound("0.4", "anull", "libopus"), true).unwrap();
    let meshes = meshes(FRAMES);
    for grid in [None, Some(Grid::fit(&meshes, 14))] {
        let good = write_clip(fps(), &source, &meshes, grid).unwrap();
        for n in 0..good.len() {
            for value in [0x00, 0xFF, good[n] ^ 0x80, good[n].wrapping_add(1)] {
                let mut b = good.clone();
                b[n] = value;
                let _ = read_clip(&b);
            }
            assert!(read_clip(&good[..n]).is_err(), "accepted a file cut at byte {n}");
        }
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

/// However the download is cut up, the result is the same, and frames are available as soon as they can be.
#[test]
fn clips_can_be_read_in_pieces() {
    let source = read_source_video(&vp9(FRAMES), true).unwrap();
    let geometry = meshes(FRAMES);
    let file = write_clip(fps(), &source, &geometry, Some(Grid::fit(&geometry, 14))).unwrap();
    let whole = read_clip(&file).unwrap();
    for size in [1, 2, 7, 100, 1000, file.len()] {
        let mut reader = ClipReader::default();
        let (mut ready, mut half) = (0, None);
        for (n, piece) in file.chunks(size).enumerate() {
            assert!(n == 0 || reader.finish().is_err(), "claimed to be complete too early");
            reader.push(piece).unwrap();
            assert!(reader.frames_ready() >= ready);
            ready = reader.frames_ready();
            if reader.bytes_received() * 2 > file.len() as u64 {
                half.get_or_insert(ready);
            }
            if let Some(h) = reader.header() {
                assert_eq!((h.frames, h.bytes, h.fps), (FRAMES as usize, file.len() as u64, fps()));
            }
        }
        assert!(size > 100 || (1..FRAMES as usize).contains(&half.unwrap()));
        let clip = reader.into_clip().unwrap();
        assert_eq!(
            (clip.geometry, clip.video),
            (whole.geometry.clone(), whole.video.clone())
        );
    }
}

#[test]
fn a_clip_must_match_its_gltf_file() {
    let source = read_source_video(&vp9(FRAMES), true).unwrap();
    let file = write_clip(fps(), &source, &meshes(FRAMES), None).unwrap();
    let right = ClipSummary::new(&read_clip(&file).unwrap()).extent;
    assert!(read_described_clip(&file, right).is_ok());
    let changes: [fn(&mut Extent); 5] = [
        |e| e.width += 1,
        |e| e.max_vertices -= 1,
        |e| e.max_indices -= 3,
        |e| e.min[1] = 0.5,
        |e| e.max[0] = 8.9,
    ];
    for change in changes {
        let mut wrong = right;
        change(&mut wrong);
        let e = read_described_clip(&file, wrong).err().unwrap().to_string();
        assert_eq!(e, "the clip does not match its glTF file");
    }
    assert!(read_clip(&[&file[..], b"x"].concat()).is_err());
    assert!(read_clip(b"nonsense").is_err());
}

#[test]
fn unusable_limits_in_a_descriptor_are_refused() {
    let source = read_source_video(&vp9(FRAMES), true).unwrap();
    let clip = read_clip(&write_clip(fps(), &source, &meshes(FRAMES), None).unwrap()).unwrap();
    let summary = ClipSummary::new(&clip);
    let with = |change: fn(&mut Extent)| {
        let mut s = summary.clone();
        change(&mut s.extent);
        parse_descriptor(&describe("x.mkv", &s, false).unwrap())
    };
    let changes: [fn(&mut Extent); 5] = [
        |e| e.max_vertices = 0,
        |e| e.max_vertices = 1_000_001,
        |e| e.max_indices = 6_000_001,
        |e| e.min[0] = f32::NAN,
        |e| e.min[0] = 100.0,
    ];
    for change in changes {
        let e = with(change).unwrap_err().to_string();
        assert_eq!(e, "the glTF file does not say how large the clip is");
    }
    // The radius is only a hint, so a bad one falls back to the corners of the box.
    let radius = with(|e| e.radius = 1e9).unwrap().extent.radius;
    assert!((radius - (4.5f32.powi(2) + 5.5f32.powi(2)).sqrt()).abs() < 1e-5);
}

/// The usual video with sound of the given length, made by a filter that may delay it.
fn with_sound(seconds: &str, filter: &str, codec: &str) -> Vec<u8> {
    let tone = format!("sine=440:sample_rate=48000:duration={seconds}");
    webm(&[
        "-f",
        "lavfi",
        "-i",
        &tone,
        "-frames:v",
        "12",
        "-pix_fmt",
        "yuv420p",
        "-c:v",
        "libvpx-vp9",
        "-g",
        "5",
        "-af",
        filter,
        "-c:a",
        codec,
    ])
}

#[test]
fn sound_survives_a_round_trip() {
    let bytes = with_sound("0.4", "anull", "libopus");
    let source = read_source_video(&bytes, true).unwrap();
    let file = write_clip(fps(), &source, &meshes(FRAMES), None).unwrap();
    let clip = read_clip(&file).unwrap();
    let header = clip.audio_header.unwrap();
    assert_eq!((header.channels, header.pre_skip), (1, 312));
    // Enough for the 0.4 s that the clip lasts, without gaps.
    assert!(clip.audio.last().unwrap().end() >= 312 + 48_000 * 4 / 10);
    assert!(clip.audio.windows(2).all(|w| w[0].end() == w[1].start));
    let text = describe("x.mkv", &ClipSummary::new(&clip), false).unwrap();
    assert!(text.contains("#track=2") && parse_descriptor(&text).is_ok());

    // While downloading, the sound of a frame is there as soon as the frame is.
    let mut reader = ClipReader::default();
    for piece in file.chunks(50) {
        reader.push(piece).unwrap();
        let ready = reader.frames_ready() as u64;
        let heard = reader.audio().last().map_or(0, |p| p.end());
        assert!(heard >= ready * 1600, "{ready} frames but only {heard} samples");
    }

    let silent = write_clip(fps(), &read_source_video(&bytes, false).unwrap(), &meshes(FRAMES), None).unwrap();
    assert_eq!(read_clip(&silent).unwrap().audio_header, None);
}

#[test]
fn unusable_sound_is_refused() {
    let error = |b: &[u8]| read_source_video(b, true).err().unwrap().to_string();
    assert!(error(&with_sound("0.4", "anull", "libvorbis")).contains("the sound must be Opus, not A_VORBIS"));
    let late = with_sound("0.4", "asetpts=PTS+0.1/TB", "libopus");
    assert!(error(&late).contains("starts late or has a gap"));
    assert!(read_source_video(&late, false).is_ok());
}
