# Milestone 0: proving the risky parts

Throwaway tests, run on 29 December 2026. Milestone 1 should reuse the findings, not this code.

| Test | Question | Result |
|---|---|---|
| `track` | Can a Matroska file carry our own geometry track? | Yes. 331 packets come back identical, and FFmpeg extracts the same geometry. |
| `mesh` | Does meshopt decode correctly and quickly in WASM? | Yes. About 0.03 ms per frame with SIMD, 0.07 ms without, on a real capture. |
| `video` | Can decoded video frames go straight into a `wgpu` texture? | Yes, on WebGPU and WebGL. All 90 frames show the right number and colours. |

Run everything (about 30 seconds once built):

```bash
./run-all.sh /path/to/vol_libs/examples/example_vologram/vologram_video/sequence_0.vols
```

One Chrome window opens briefly, because headless Chrome has no WebGL2 without extra flags.

## Browsers tested (Linux, AMD Radeon 890M)

| | WebGPU | WebGL |
|---|---|---|
| Chrome 159 | Only with experimental flags | Works |
| Firefox 161 | Not available | Works |

So the player needs WebGL as its fallback. Other systems and phones are untested.

## Rules for milestone 1

**Container**
- The geometry codec ID must start with `D` or `S`, or FFmpeg skips the track. We use `D_VOLUMETRIC/GEOMETRY`.
- `mkv-element` 0.4.0 writes positive signed numbers wrongly when their top bit is set (13,500,000 becomes -3,277,216).
  It affects the audio end-trim value. Write that element by hand.
- `mkv-element` ends text with a zero byte. That is legal, but `matroska-demuxer` does not strip it.
- `matroska-demuxer` does not expose the audio end trim. The player should cut audio at the clip's duration.
- `MatroskaFile::seek` lands on the exact time, not on a keyframe. Read the target geometry packet, take its keyframe
  number, then seek to that. For video, use the index of video keyframes.
- `matroska-demuxer` needs a blocking `Read + Seek`. Range downloads in milestone 2 will need their own buffering.

**Geometry**
- meshopt 0.7.0 needs the compiler flags in `.cargo/config.toml` to build for WASM.
- Decoded normals may differ by one step of 1/127 between native and WASM. Tests must allow for that.
  Positions, UVs and indices are bit-identical.

**Video**
- Call `queue.submit` before `frame.close()`. On WebGL the copy waits for the submit, and a closed frame copies as blank.
- Copy the handle with `Clone::clone(&frame)`. `frame.clone()` creates a second frame that also needs closing.
- Set chunk timestamps with `set_timestamp_f64`. The default setter is 32-bit and overflows after 36 minutes.
- web-sys needs `--cfg=web_sys_unstable_apis`.

## First compression figures

Geometry of the 7-second `vol_libs` sample, 210 frames:

| | Size | Of original |
|---|---|---|
| Original 32-bit floats | 20.63 MB | 100% |
| Packed (16-bit positions, 4-byte normals) | 10.79 MB | 52% |
| Packed, then meshopt | 5.85 MB | 28% |
| Packed, meshopt, then gzip | 5.17 MB | 25% |

The largest position error is 0.000014 on a clip 1.79 units across. Visual quality has not been checked.
Indices barely shrink (0.94 MB), because triangles are not yet reordered for compression.

The combined WASM module, with both graphics backends, is 3.9 MB, or 1.1 MB with gzip. It has not been optimised.
