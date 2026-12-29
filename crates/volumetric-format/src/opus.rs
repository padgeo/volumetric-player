//! The little that a container needs to know about Opus sound.

use crate::{Error, Result};

/// Opus always counts in this many samples per second.
pub const SAMPLE_RATE: u32 = 48_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioHeader {
    /// 1 or 2.
    pub channels: u8,
    /// Samples at the start of the decoded sound that are not part of it.
    pub pre_skip: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AudioPacket {
    /// Where the packet starts in the decoded sound, in samples, including those that are skipped.
    pub start: u64,
    pub samples: u32,
    pub data: Vec<u8>,
}

impl AudioPacket {
    /// `start` is the end of the packet before this one.
    pub(crate) fn new(start: u64, data: Vec<u8>) -> Result<Self> {
        let samples = samples(&data).ok_or_else(|| Error::new("the clip has a damaged sound packet"))?;
        Ok(Self { start, samples, data })
    }

    pub fn end(&self) -> u64 {
        self.start + self.samples as u64
    }

    /// The timestamp stored for this packet, in whole milliseconds.
    pub(crate) fn ms(&self) -> u64 {
        (self.start + SAMPLE_RATE as u64 / 2000) / (SAMPLE_RATE as u64 / 1000)
    }
}

/// Reads the `OpusHead` structure that Matroska stores with the track.
pub(crate) fn read_head(private: &[u8]) -> Result<AudioHeader> {
    let valid = private.len() >= 19 && private.starts_with(b"OpusHead") && private[8] >> 4 == 0;
    if !valid {
        return Err(Error::new("the sound track has no valid description"));
    }
    if !(1..=2).contains(&private[9]) || private[18] != 0 {
        return Err(Error::new("the sound must be mono or stereo"));
    }
    Ok(AudioHeader {
        channels: private[9],
        pre_skip: u16::from_le_bytes([private[10], private[11]]),
    })
}

/// Length of a packet's sound, from its first bytes. `None` if it breaks the rules of RFC 6716.
fn samples(packet: &[u8]) -> Option<u32> {
    let first = *packet.first()?;
    let config = first >> 3;
    let frame = match config {
        0..12 => [480, 960, 1920, 2880][config as usize % 4],
        12..16 => [480, 960][config as usize % 2],
        _ => [120, 240, 480, 960][config as usize % 4],
    };
    let frames = match first & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => (packet.get(1)? & 0x3F) as u32,
    };
    let samples = frame * frames;
    (1..=5760).contains(&samples).then_some(samples)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_lengths_follow_the_first_bytes() {
        assert_eq!(samples(&[]), None);
        assert_eq!(samples(&[31 << 3]), Some(960)); // 20 ms, one frame
        assert_eq!(samples(&[31 << 3 | 1]), Some(1920));
        assert_eq!(samples(&[16 << 3 | 3, 5]), Some(600));
        assert_eq!(samples(&[3 << 3]), Some(2880)); // 60 ms
        assert_eq!(samples(&[13 << 3]), Some(960));
        assert_eq!(samples(&[31 << 3 | 3]), None);
        assert_eq!(samples(&[31 << 3 | 3, 0]), None);
        assert_eq!(samples(&[31 << 3 | 3, 7]), None); // over 120 ms
    }
}
