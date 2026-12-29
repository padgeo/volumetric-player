mod atlas;
mod bake;
mod compare;
mod generate;
mod model;
mod obj;
mod pack;
mod showcase;
mod sound;
mod video;

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use volumetric_core::Fps;

/// Makes and inspects volumetric clips.
#[derive(Parser)]
#[command(version)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum Clip {
    /// A test clip whose meshes and pictures show their own frame numbers
    Numbered,
    /// Drops of liquid that merge and split, for the public page
    Showcase,
}

#[derive(Subcommand)]
enum Command {
    /// Generate a clip as an OBJ sequence and a video. Needs FFmpeg.
    Gen {
        /// Which clip to make
        clip: Clip,
        /// Folder for the results
        folder: PathBuf,
        /// Number the numbered clip's video this many frames ahead of its meshes, to prove that tests notice
        #[arg(long, default_value_t = 0)]
        shift_video: u32,
    },
    /// Join a folder of numbered OBJ files and a VP9 video, with or without Opus sound, into a clip
    Pack {
        /// Folder of OBJ files, one per frame
        meshes: PathBuf,
        /// WebM or Matroska file with VP9 video
        video: PathBuf,
        /// The .gltf file to write. The .mkv file goes next to it
        output: PathBuf,
        /// Frames per second, such as 30 or 30000/1001
        #[arg(long, default_value = "30", value_parser = parse_fps)]
        fps: Fps,
        /// The video already contains the light, so players should not add any
        #[arg(long)]
        unlit: bool,
        /// Precision of compressed positions: 2^BITS steps along the clip's longest side
        #[arg(long, value_name = "BITS", default_value_t = 14, value_parser = clap::value_parser!(u32).range(8..=16))]
        position_bits: u32,
        /// Store the geometry exactly, without compression
        #[arg(long, conflicts_with = "position_bits")]
        raw: bool,
        /// Leave the video's sound out
        #[arg(long)]
        no_sound: bool,
    },
    /// Turn an animated GLB model into a clip that loops. Needs FFmpeg
    Bake {
        /// The .glb file. Textures can be inside it or in its folder
        model: PathBuf,
        /// The .gltf file to write. The .mkv file goes next to it
        output: PathBuf,
        /// Which animation to play. If the model has several, leaving this out lists them
        #[arg(long, value_name = "NAME")]
        animation: Option<String>,
        /// Frames per second, such as 30 or 30000/1001
        #[arg(long, default_value = "30", value_parser = parse_fps)]
        fps: Fps,
        /// Largest width and height of the picture that holds the textures
        #[arg(long, value_name = "PIXELS", default_value = "2048", value_parser = ["512", "1024", "2048", "4096"])]
        texture_size: String,
        /// Precision of positions: 2^BITS steps along the clip's longest side
        #[arg(long, value_name = "BITS", default_value_t = 14, value_parser = clap::value_parser!(u32).range(8..=16))]
        position_bits: u32,
    },
    /// Measure how small and how exact compression would make a clip packed with --raw
    Compare {
        /// The .gltf file
        clip: PathBuf,
    },
    /// Check a clip and describe what is in it
    Inspect {
        /// The .gltf file
        clip: PathBuf,
    },
}

fn parse_fps(text: &str) -> Result<Fps, String> {
    let (num, den) = text.split_once('/').unwrap_or((text, "1"));
    let fps = num.parse().ok().zip(den.parse().ok()).and_then(|(n, d)| Fps::new(n, d));
    fps.ok_or_else(|| "use a rate from 1 to 240, such as 30 or 30000/1001".into())
}

fn main() -> Result<()> {
    match Args::parse().command {
        Command::Gen {
            clip,
            folder,
            shift_video,
        } => match clip {
            Clip::Numbered => generate::numbered(&folder, shift_video),
            Clip::Showcase => generate::showcase(&folder),
        }
        .with_context(|| format!("cannot generate into {}", folder.display())),
        Command::Pack {
            meshes,
            video,
            output,
            fps,
            unlit,
            position_bits,
            raw,
            no_sound,
        } => {
            let options = pack::Options {
                fps,
                unlit,
                bits: (!raw).then_some(position_bits),
                sound: !no_sound,
            };
            pack::run(&meshes, &video, &output, options)
        }
        Command::Bake {
            model,
            output,
            animation,
            fps,
            texture_size,
            position_bits,
        } => {
            let options = bake::Options {
                animation,
                fps,
                bits: Some(position_bits),
                largest: texture_size.parse()?,
            };
            bake::run(&model, &output, options)
        }
        Command::Compare { clip } => compare::run(&clip),
        Command::Inspect { clip } => pack::inspect(&clip),
    }
}
