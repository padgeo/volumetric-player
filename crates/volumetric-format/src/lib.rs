//! Reads and writes clips as described in `docs/FORMAT.md`.

mod descriptor;
mod matroska;
mod opus;
mod stream;
mod vp9;

pub use descriptor::{ClipSummary, Extent, MediaRef, describe, parse_descriptor};
pub use matroska::{Clip, SourceVideo, VideoPacket, read_source_video, still_video, write_clip};
pub use opus::{AudioHeader, AudioPacket, SAMPLE_RATE};
pub use stream::{ClipHeader, ClipReader, read_clip, read_described_clip};
pub use vp9::codec_string as vp9_codec;

/// What went wrong, in words meant for the person running the tool or player.
#[derive(Debug)]
pub struct Error(String);

impl Error {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// Adds context to errors from other crates.
trait Context<T> {
    fn context(self, what: &str) -> Result<T>;
}

impl<T, E: std::fmt::Display> Context<T> for std::result::Result<T, E> {
    fn context(self, what: &str) -> Result<T> {
        self.map_err(|e| Error(format!("{what}: {e}")))
    }
}
