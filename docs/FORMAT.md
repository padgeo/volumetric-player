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
| 2 | audio (2) | `A_OPUS` | Optional. Mono or stereo, 48,000 samples per second, one packet per block |
| 3 | metadata (33) | `D_VOLUMETRIC/GEOMETRY` | One geometry packet per block |

- The codec ID starts with `D` because FFmpeg skips metadata tracks that start with anything other than `D` or `S`.
- Readers must strip trailing zero bytes from text fields. They are legal padding.
- Timestamps are whole milliseconds: `round(frame * 1000 * den / num)`. Readers recover the frame number with
  `round(ms * num / (1000 * den))` and must never compare times for equality.
- The video and geometry tracks have the same frames, with no gaps, starting at 0.
- The segment's Duration equals the timestamp that the frame after the last one would have. Readers must check this,
  because a file cut off between clusters otherwise looks like a valid shorter clip.
- Sound has no gaps, so its position is found by counting samples. Decoding from the first packet and leaving out the
  pre-skip samples named in the track's `OpusHead` gives the sound from time 0. A block's timestamp is the time of its
  first decoded sample, counted before anything is left out, in whole milliseconds.
- Sound may be shorter than the clip. Whatever lies past the segment's Duration is not played.
- The sound that is heard during a frame comes before that frame's blocks, so whoever has a frame has its sound too.
- Clusters start at video keyframes. The index (Cues) lists video keyframes and comes before the first cluster.
- So that a clip can play while it downloads, the segment information and the track list also come before the first
  cluster, the two blocks of a frame sit side by side, and every element states its length.
- Frames are stored as SimpleBlocks, without lacing and without Matroska's own compression. Timestamps count
  milliseconds. Our reader refuses files that differ.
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
| 6 | u16 | Flags. Bit 0: keyframe. Bit 1: compressed. All others are reserved and must be 0 |
| 8 | u32 | Frame number |
| 12 | u32 | Frame number of the keyframe this packet depends on. Its own number, for a keyframe |
| 16 | u32 | Vertex count |
| 20 | u32 | Index count. 0 unless this is a keyframe |
| 24 | 3 × f32 | Smallest x, y, z in this frame |
| 36 | 3 × f32 | Largest x, y, z in this frame |
| 48 | 3 × f32 | Compressed: origin of the position grid. Otherwise 0 |
| 60 | f32 | Compressed: step of the position grid. Otherwise 0 |

Without compression, plain arrays follow, with no padding:

| Array | Type | Present |
|---|---|---|
| Indices | u32, three per triangle | Keyframes only |
| UVs | 2 × f32 per vertex, (0, 0) at the top left | Keyframes only |
| Positions | 3 × f32 per vertex | Always |
| Normals | 3 × f32 per vertex | Always |

A packet depends only on its keyframe, never on the packet before it. Seeking therefore reads at most two packets.

### Compressed packets

The arrays become *streams*. Each is a u32 length in bytes, followed by that much meshopt data. Nothing may follow the
last one.

| Stream | meshopt codec | Contents | Present |
|---|---|---|---|
| Indices | index buffer | u32, three per triangle | Keyframes only |
| UVs | vertex buffer, 4 bytes each | 2 × u16: UV = value / 65535 | Keyframes only |
| Shape | vertex buffer, 12 bytes each | 6 × u16: x, y, z, an unused 0, and two for the normal | Always |

- **Positions** lie on a grid: `origin + value * step`, calculated in 32-bit floats. A clip should use one grid
  throughout, so that still surfaces do not shimmer. Our tool places 2^14 steps along the clip's longest side.
- **Normals** use octahedral mapping. The two values are signed, from -511 to 511. Divide by 511 to get x and y, and
  let z = 1 - |x| - |y|. If z is negative, replace x by (1 - |y|) with the sign of x, and y by (1 - |x|) with the sign
  of y, using the old values and counting 0 as positive. Then scale the result to length 1.
- **Differences:** in a packet that is not a keyframe, all six shape values are differences from the same vertex of its
  keyframe, modulo 65536. That keyframe must be compressed too, with the same grid and vertex count.
- The bounding box is that of the positions after decompression.

Compression is lossy: positions move to the grid, normals get length 1, and UVs must lie from 0 to 1. A triangle may
start at another of its corners, but keeps its direction.

### What a reader must reject

Files are untrusted. Check all of this before allocating memory or uploading to the GPU:

- a wrong magic value or version, unknown flags, or reserved bytes that are not 0;
- more than 1,000,000 vertices or 6,000,000 indices, no vertices, or an index count that is not a multiple of 3;
- a length that differs from the one the counts imply, or streams that are damaged or do not fill the packet exactly;
- a grid with a step that is not above 0, or whose farthest corner is not finite;
- a compressed packet whose keyframe is missing, is not compressed, or has another grid;
- an index that points past the last vertex, or any number that is NaN or infinite;
- a bounding box that does not match the positions;
- a keyframe number that contradicts the flag, or lies after the frame;
- a packet whose vertex count differs from its keyframe's.

A small compressed file can expand to a huge clip. Our reader stops at 1 GiB of decompressed geometry.

## glTF file

Uses `MPEG_media`, `MPEG_buffer_circular`, `MPEG_accessor_timed` and `MPEG_texture_video`, all listed in
`extensionsRequired`. The media entry names the `.mkv` file relative to the `.gltf`, and lists its tracks.

A clip whose light is already in the video also uses Khronos's `KHR_materials_unlit`. It is listed in `extensionsUsed`
only, so a player without it still shows the clip, with light added.

A player must set up its camera and GPU memory before the first mesh arrives, so the glTF file has to state the clip's
limits: the picture size, the vertex and index counts of the largest frame, and the `min` and `max` of all positions.
Readers must refuse a clip that exceeds them. The mesh's `extras.boundingRadius` is our own optional note: the distance
from the middle of that box to the farthest point of any frame, for a closer first view.

Where we differ from the MPEG specification, or fill a gap in it:

1. **Video pixels are not exposed through an accessor buffer.** The player copies decoded pictures straight to a GPU
   texture. The accessor is present only because the extension requires it.
2. **There is no timed accessor header.** Vertex and index counts come from our packet header instead. The counts and
   offsets in the glTF file describe the largest packet in the clip, after decompression.
3. **Matroska tracks are named `#track=N`,** where N is the track number.
4. **The packet layout and codec ID are ours.**
5. **Sound is only listed as a track,** `#track=2` with codec `opus`. It has no position in the scene, so
   `MPEG_audio_spatial` is not used.
