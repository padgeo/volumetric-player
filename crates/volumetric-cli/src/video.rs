//! Runs FFmpeg.

use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, bail, ensure};
use volumetric_core::Fps;

use crate::atlas::Image;

/// Turns RGB into the colours that the player expects, and encodes VP9. A lower `crf` gives a better, larger video.
/// `filter` runs first, and needs a comma at its end.
pub fn encode_vp9(ffmpeg: &mut Command, filter: &str, crf: u32) {
    let filter = format!("{filter}scale=out_color_matrix=bt709:out_range=tv");
    ffmpeg
        .args(["-vf", &filter, "-pix_fmt", "yuv420p"])
        .args(["-colorspace", "bt709", "-color_primaries", "bt709"])
        .args(["-color_trc", "bt709", "-color_range", "tv"])
        .args(["-c:v", "libvpx-vp9", "-crf", &crf.to_string(), "-b:v", "0", "-g", "25"])
        .args(["-row-mt", "1", "-tile-columns", "2", "-threads", "8", "-cpu-used", "3"]);
}

/// Gives FFmpeg its input while it writes, and returns what it writes.
fn run(ffmpeg: &mut Command, input: &[u8]) -> Result<Vec<u8>> {
    let mut ffmpeg = ffmpeg
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("cannot start FFmpeg. Is it installed?")?;
    let mut stdin = ffmpeg.stdin.take().expect("stdin is piped");
    let output = std::thread::scope(|scope| {
        // If FFmpeg stops early, its exit status says so.
        scope.spawn(move || stdin.write_all(input).ok());
        ffmpeg.wait_with_output()
    })?;
    ensure!(output.status.success(), "FFmpeg failed");
    Ok(output.stdout)
}

/// Encodes a video that shows one square picture all the time.
pub fn still(rgb: &[u8], side: usize, frames: usize, fps: Fps, crf: u32, output: &Path) -> Result<()> {
    let rate = format!("{}/{}", fps.num(), fps.den());
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg
        .args(["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24"])
        .args(["-s", &format!("{side}x{side}"), "-r", &rate, "-i", "pipe:0"]);
    encode_vp9(&mut ffmpeg, &format!("loop=loop={}:size=1:start=0,", frames - 1), crf);
    run(ffmpeg.arg(output), rgb)?;
    Ok(())
}

/// Decodes a PNG, JPEG or WebP image.
pub fn image(bytes: &[u8]) -> Result<Image> {
    // Say which format it is. FFmpeg would otherwise guess, and some formats make it open other files.
    let format = match bytes {
        [0x89, b'P', b'N', b'G', ..] => "png_pipe",
        [0xFF, 0xD8, ..] => "jpeg_pipe",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "webp_pipe",
        _ => bail!("only PNG, JPEG and WebP images can be used"),
    };
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "pipe",
            "-f",
            format,
            "-i",
            "pipe:0",
        ])
        .args([
            "-frames:v",
            "1",
            "-pix_fmt",
            "rgba",
            "-c:v",
            "pam",
            "-f",
            "image2pipe",
            "pipe:1",
        ]);
    let pam = run(&mut ffmpeg, bytes)?;
    parse_pam(&pam).context("FFmpeg gave no picture")
}

/// PAM is a few lines of text with the size, and then the plain pixels.
fn parse_pam(pam: &[u8]) -> Option<Image> {
    const END: &[u8] = b"ENDHDR\n";
    let start = pam.windows(END.len()).position(|w| w == END)? + END.len();
    let header = std::str::from_utf8(&pam[..start]).ok()?;
    let number = |name: &str| {
        header
            .lines()
            .find_map(|l| l.strip_prefix(name)?.trim().parse::<usize>().ok())
    };
    let (width, height) = (number("WIDTH ")?, number("HEIGHT ")?);
    let rgba = pam[start..].to_vec();
    (width > 0 && rgba.len() == width * height * 4).then_some(Image { width, height, rgba })
}
