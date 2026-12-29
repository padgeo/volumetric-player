//! Geometry packets, topology rules and timeline maths. See `docs/FORMAT.md`.
//! No I/O, no browser and no GPU, so all of it runs under plain `cargo test`.

mod codec;
mod packet;
mod reorder;
mod timeline;
mod topology;

pub use codec::{Decoder, Encoder, Grid};
pub use packet::{HEADER_LEN, MAX_INDICES, MAX_VERTICES, Packet, PacketError, Topology, VERSION};
pub use reorder::reorder;
pub use timeline::Fps;
pub use topology::{SequenceCheck, TopologyError, check_sequence};

/// Marks both geometry packets and the geometry track's private data.
pub const MAGIC: [u8; 4] = *b"VGEO";
