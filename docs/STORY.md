# Volumetric Player: 3D video in a web page

*A video you can walk around. Written in Rust, and running in the browser.*

**[Try it](https://padgeo.dev/volumetric-player/)** · [Read the code](https://github.com/padgeo/volumetric-player)

![Three moments of the showcase clip: coloured drops of liquid that merge and split](images/showcase.jpg)

A normal video is a stack of flat pictures. A volumetric video is a stack of 3D shapes, each with its own picture
wrapped around it, so you can look from any side while it plays. I built a file format for such clips, the tools to make
them, and a player that runs in a web page with nothing to install.

## Why I made it

At a former startup I worked on volumetric video, where the player libraries used their own file type
([vol_libs](https://github.com/Volograms/vol_libs)). I wanted to know how far today's open building blocks would get me
instead: glTF for the scene, Matroska, VP9 and Opus for the data, and WebAssembly, WebCodecs and WebGPU to play it.

The timing is good. MPEG has published extensions for timed media in glTF, and Khronos has announced work on volumetric
media. This project builds on the MPEG extensions and adds the parts I found missing. It is an experiment and not an
implementation of a Khronos standard, which does not exist yet. All of the code is new.

## What it does

- **Plays in the page,** with a camera to move, lighting, sound and a timeline.
- **Starts before the download ends,** once the measured speed says that the rest will arrive in time.
- **Opens your own clips** from your computer, without uploading them.
- **Converts animated models:** drop a GLB file on the page and it becomes a clip. Nothing is uploaded here either.
- **Falls back** to an ordinary recording in browsers that cannot run the player.

## How it works

![Meshes, video and sound go into two files, and the browser draws the mesh and picture with the same frame number](images/how-it-works.svg)

**Frame numbers keep shape and picture together.** The browser decodes the video in its own time, so a picture can arrive
late or not at all. If the mesh is one frame off, the texture slides across the surface. So the player never asks "what
time is it?" to choose a mesh. It looks at the picture it is about to show, and draws the mesh with the same number.

**Geometry is stored as differences.** For as long as the triangles stay the same, each frame only stores how its points
moved since the last full mesh. Positions become whole numbers on a fine grid, and
[meshoptimizer](https://github.com/zeux/meshoptimizer) packs the result. A frame needs only one other mesh, the
full one, so jumping around stays cheap.

**Sound leads.** People hear a gap in sound sooner than they see a missing picture. With sound on, the picture follows the
sound's clock, and a late picture is skipped.

**Files are not trusted.** Anyone can open any file on the page. Every count and size is checked before memory is set
aside, and a bad file gets an explanation while the clip before it plays on.

## What I measured

| | Uncompressed | Compressed | Largest position error |
|---|---|---|---|
| Showcase, 8 s, up to 6,160 triangles | 28.0 MB | **8.9 MB** | 0.005% of the clip's size |
| A real capture, 7 s | 25.8 MB | **8.7 MB** | 0.005% of the clip's size |

The geometry alone became 4.7 times smaller in the first and 4.8 times in the second. The video is the same in both columns.
The capture is the sample from vol_libs, with its video encoded again as VP9. I used it for measuring only.

| Question | Result |
|---|---|
| Do mesh and picture match? | On all 365 pictures checked, in each of three browser setups |
| How soon does it start? | After 0.3 s at 50 Mbit/s, while the whole showcase takes 1.4 s to download |
| How fast is a jump on the timeline? | 11 to 13 ms on average, over 213 jumps in a 3 s test clip |
| How close are sound and picture? | Within 50 ms |
| How large is the player? | 2.3 MB, or 0.8 MB as a compressed download |
| Do real models convert? | All 205 animated models I tried, made by [Kenney](https://kenney.nl) |

All of this comes from one Linux computer, with Chrome and Firefox. The connection speeds were simulated.

## How I know that it works

"It looks right" is not enough when an error lasts a thirtieth of a second. So I made a test clip in which every mesh and
every picture shows its own number. The test plays it in real browsers, reads both numbers back from the pixels, and
compares them. A second clip has its pictures one frame early on purpose, and the test must catch every one.

Sound is tested the same way. Each frame has its own pitch, and the test listens to find out which frame it hears.

**The best bug** showed up about once in thousands of jumps: the timeline froze. The player tells old pictures from new
ones by a number that must never be used twice. Near the end of a clip, the decoder had already started on the next
loop, so a jump used some numbers again. An old picture passed for a new one, and the right one was thrown away. I
fixed it and ran 17,000 more jumps. Because luck is a poor test, there is now also one that checks the rule itself.

## What it cannot do yet

- I have tried it on only one phone, a Samsung Galaxy S23+ with the Brave browser. The showcase plays there,
  and GLB models open. I have not tested iPhones, Safari, Windows or macOS.
- A jump past the downloaded part has to wait for the download to get there.
- Clips cannot show transparency, glow or reflections.
- The format is my own and may change. No other player reads it.

## More

I made this project with Claude Code, an AI assistant that wrote the code and this text under my direction.

[How to build and use it](../README.md) · [The file format](FORMAT.md)
