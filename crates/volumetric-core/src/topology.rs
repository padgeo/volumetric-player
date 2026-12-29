use std::fmt;

use crate::Packet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TopologyError {
    Empty,
    WrongFrame { expected: u32, found: u32 },
    WrongKeyframe { frame: u32, expected: u32, found: u32 },
    VertexCountChanged { frame: u32, keyframe: usize, found: usize },
}

impl fmt::Display for TopologyError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "the clip has no geometry"),
            Self::WrongFrame { expected, found } => write!(f, "expected geometry for frame {expected}, found {found}"),
            Self::WrongKeyframe { frame, expected, found } => {
                write!(
                    f,
                    "frame {frame} depends on keyframe {found}, but the latest is {expected}"
                )
            }
            Self::VertexCountChanged { frame, keyframe, found } => {
                write!(f, "frame {frame} has {found} vertices, but its keyframe has {keyframe}")
            }
        }
    }
}

impl std::error::Error for TopologyError {}

/// Checks the rules that span packets, one packet at a time: frames run 0, 1, 2 and so on, and each one
/// fits the latest keyframe. After this, any frame can be drawn from two packets.
#[derive(Default)]
pub struct SequenceCheck {
    expected: u32,
    /// Frame number and vertex count of the latest keyframe.
    key: Option<(u32, usize)>,
}

impl SequenceCheck {
    pub fn next(&mut self, p: &Packet) -> Result<(), TopologyError> {
        let expected = self.expected;
        if p.frame != expected {
            return Err(TopologyError::WrongFrame {
                expected,
                found: p.frame,
            });
        }
        let found = p.positions.len();
        if p.is_keyframe() {
            self.key = Some((p.frame, found));
        }
        let (key, vertices) = self.key.unwrap_or((0, found));
        if self.key.is_none() || p.keyframe != key {
            return Err(TopologyError::WrongKeyframe {
                frame: p.frame,
                expected: key,
                found: p.keyframe,
            });
        }
        if found != vertices {
            return Err(TopologyError::VertexCountChanged {
                frame: p.frame,
                keyframe: vertices,
                found,
            });
        }
        self.expected += 1;
        Ok(())
    }
}

/// Runs a [`SequenceCheck`] over a whole clip.
pub fn check_sequence(packets: &[Packet]) -> Result<(), TopologyError> {
    if packets.is_empty() {
        return Err(TopologyError::Empty);
    }
    let mut check = SequenceCheck::default();
    packets.iter().try_for_each(|p| check.next(p))
}
