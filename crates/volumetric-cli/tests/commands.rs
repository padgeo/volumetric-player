use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

fn volumetric(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_volumetric"))
        .args(args)
        .output()
        .unwrap()
}

fn stdout(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into()
}

#[test]
fn a_generated_clip_can_be_packed_and_inspected() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("numbered-{}", std::process::id()));
    let at = |name: &str| dir.join(name).to_str().unwrap().to_string();
    stdout(&volumetric(&["gen", "numbered", &at("")]));
    let pack = |out: &str| volumetric(&["pack", &at("meshes"), &at("video.webm"), &at(out)]);
    let raw = |out: &str| volumetric(&["pack", "--raw", &at("meshes"), &at("video.webm"), &at(out)]);

    let text = stdout(&pack("clip.gltf"));
    assert!(text.contains("90 frames, 3.00 s at 30.000 fps"), "{text}");
    assert!(text.contains("mesh keyframes   8 [0, 1, 2, 4, 7, 8, 52, 59]"), "{text}");
    assert_eq!(stdout(&volumetric(&["inspect", &at("clip.gltf")])), text);

    assert!(text.contains("times smaller"), "{text}");
    assert!(stdout(&raw("raw.gltf")).contains("compression      none"));
    let size = |name: &str| fs::metadata(at(name)).unwrap().len();
    assert!(size("clip.mkv") < size("raw.mkv"));
    assert!(stdout(&volumetric(&["compare", &at("raw.gltf")])).contains("14 bits"));

    let refused = |o: Output, message: &str| {
        let e = String::from_utf8_lossy(&o.stderr).to_string();
        assert!(!o.status.success() && e.contains(message), "{e}");
    };
    refused(pack("clip.txt"), "must end in .gltf");
    refused(volumetric(&["compare", &at("clip.gltf")]), "already compressed");
    fs::remove_file(at("meshes/0089.obj")).unwrap();
    refused(pack("short.gltf"), "the video has 90 frames but there are 89 meshes");
    fs::remove_file(at("meshes/0040.obj")).unwrap();
    refused(pack("gap.gltf"), "frame 40 is missing");
    assert!(!dir.join("short.gltf").exists() && !dir.join("gap.mkv").exists());
    fs::write(at("clip.mkv"), &fs::read(at("clip.mkv")).unwrap()[..50_000]).unwrap();
    refused(volumetric(&["inspect", &at("clip.gltf")]), "cannot use");
    fs::remove_dir_all(&dir).unwrap();
}
