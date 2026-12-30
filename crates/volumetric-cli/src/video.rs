//! Runs FFmpeg.

use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, ensure};
use volumetric_core::Fps;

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
