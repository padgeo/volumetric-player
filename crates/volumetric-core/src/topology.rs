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

/// Checks the rules that span packets: frames run 0, 1, 2 and so on, and each one
/// fits the latest keyframe. After this, any frame can be drawn from two packets.
pub fn check_sequence(packets: &[Packet]) -> Result<(), TopologyError> {
    let mut key: Option<&Packet> = None;
    for (expected, p) in packets.iter().enumerate() {
        let expected = expected as u32;
        if p.frame != expected {
            return Err(TopologyError::WrongFrame {
                expected,
                found: p.frame,
            });
        }
        if p.is_keyframe() {
            key = Some(p);
        }
        let Some(k) = key else {
            return Err(TopologyError::WrongKeyframe {
                frame: p.frame,
                expected: 0,
                found: p.keyframe,
            });
        };
        if p.keyframe != k.frame {
            return Err(TopologyError::WrongKeyframe {
                frame: p.frame,
                expected: k.frame,
                found: p.keyframe,
            });
        }
        if p.positions.len() != k.positions.len() {
            let (keyframe, found) = (k.positions.len(), p.positions.len());
            return Err(TopologyError::VertexCountChanged {
                frame: p.frame,
                keyframe,
                found,
            });
        }
    }
    if key.is_none() {
        Err(TopologyError::Empty)
    } else {
        Ok(())
    }
}
