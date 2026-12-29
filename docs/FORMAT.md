# File format, version 1

Experimental. It uses published MPEG extensions for glTF, plus parts of our own. It is not an MPEG or Khronos standard,
and full conformance is not claimed. All numbers are little-endian unless noted.

A clip is two files:

- `name.gltf` says what the scene is: one mesh, one material, and where the timed data lives.
- `name.mkv` holds everything that changes: a video track and a geometry track.

## Terms

- **Frame number:** counts from 0. A mesh and a video picture belong together if their frame numbers are equal.
- **Geometry keyframe:** a packet that carries triangles and UVs. Later packets reuse them until the next keyframe.
- **Video keyframe:** a picture the video decoder can start from. The two kinds need not line up.

## Matroska file

| Track | Type | Codec ID | Contents |
|---|---|---|---|
| 1 | video (1) | `V_VP9` | Profile 0 (8-bit 4:2:0), one block per frame |
| 2 | audio (2) | | Reserved for milestone 2 |
| 3 | metadata (33) | `D_VOLUMETRIC/GEOMETRY` | One geometry packet per block |

- The codec ID starts with `D` because FFmpeg skips metadata tracks that start with anything other than `D` or `S`.
- Readers must strip trailing zero bytes from text fields. They are legal padding.
- Timestamps are whole milliseconds: `round(frame * 1000 * den / num)`. Readers recover the frame number with
  `round(ms * num / (1000 * den))` and must never compare times for equality.
- Both tracks have the same frames, with no gaps, starting at 0.
- The segment's Duration equals the timestamp that the frame after the last one would have. Readers must check this,
  because a file cut off between clusters otherwise looks like a valid shorter clip.
- Clusters start at video keyframes. The index (Cues) lists video keyframes and comes before the first cluster.
- The keyframe flag of a geometry block matches the flag in its packet.

The geometry track's private data is 16 bytes:

| Offset | Type | Meaning |
|---|---|---|
| 0 | 4 bytes | `VGEO` |
| 4 | u16 | Format version, 1 |
| 6 | u16 | Reserved, 0 |
| 8 | u32 | Frame rate numerator, such as 30 or 30000 |
| 12 | u32 | Frame rate denominator, such as 1 or 1001 |

## Geometry packet

A 64-byte header:

| Offset | Type | Meaning |
|---|---|---|
| 0 | 4 bytes | `VGEO` |
| 4 | u16 | Format version, 1 |
| 6 | u16 | Flags. Bit 0: keyframe. All others are reserved and must be 0 |
| 8 | u32 | Frame number |
| 12 | u32 | Frame number of the keyframe this packet depends on. Its own number, for a keyframe |
| 16 | u32 | Vertex count |
| 20 | u32 | Index count. 0 unless this is a keyframe |
| 24 | 3 × f32 | Smallest x, y, z in this frame |
| 36 | 3 × f32 | Largest x, y, z in this frame |
| 48 | 16 bytes | Reserved, 0 |

Then plain arrays, with no padding:

| Array | Type | Present |
|---|---|---|
| Indices | u32, three per triangle | Keyframes only |
| UVs | 2 × f32 per vertex, (0, 0) at the top left | Keyframes only |
| Positions | 3 × f32 per vertex | Always |
| Normals | 3 × f32 per vertex | Always |

A packet depends only on its keyframe, never on the packet before it. Seeking therefore reads at most two packets.

### What a reader must reject

Files are untrusted. Check all of this before allocating memory or uploading to the GPU:

- a wrong magic value or version, unknown flags, or reserved bytes that are not 0;
- more than 1,000,000 vertices or 6,000,000 indices, no vertices, or an index count that is not a multiple of 3;
- a length that differs from the one the counts imply;
- an index that points past the last vertex, or any number that is NaN or infinite;
- a bounding box that does not match the positions;
- a keyframe number that contradicts the flag, or lies after the frame;
- a packet whose vertex count differs from its keyframe's.

## glTF file

Uses `MPEG_media`, `MPEG_buffer_circular`, `MPEG_accessor_timed` and `MPEG_texture_video`, all listed in
`extensionsRequired`. The media entry names the `.mkv` file relative to the `.gltf`, and lists its tracks.

Where we differ from the MPEG specification, or fill a gap in it:

1. **Video pixels are not exposed through an accessor buffer.** The player copies decoded pictures straight to a GPU
   texture. The accessor is present only because the extension requires it.
2. **There is no timed accessor header.** Vertex and index counts come from our packet header instead. The counts and
   offsets in the glTF file describe the largest packet in the clip.
3. **Matroska tracks are named `#track=N`,** where N is the track number.
4. **The packet layout and codec ID are ours.**

## Planned for milestone 3

16-bit positions and UVs, 4-byte normals and meshopt compression. They will use new flags, so version 1 readers
reject them cleanly.
