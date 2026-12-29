mod generate;
mod obj;
mod pack;

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use volumetric_core::Fps;

/// Makes and inspects volumetric clips.
#[derive(Parser)]
#[command(version)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Generate the numbered test clip as an OBJ sequence and a video. Needs FFmpeg.
    Gen {
        /// Folder for the results
        folder: PathBuf,
        /// Number the video this many frames ahead of the meshes, to prove that tests notice
        #[arg(long, default_value_t = 0)]
        shift_video: u32,
    },
    /// Join a folder of numbered OBJ files and a VP9 video into a clip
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
        Command::Gen { folder, shift_video } => {
            generate::run(&folder, shift_video).with_context(|| format!("cannot generate into {}", folder.display()))
        }
        Command::Pack {
            meshes,
            video,
            output,
            fps,
        } => pack::run(&meshes, &video, &output, fps),
        Command::Inspect { clip } => pack::inspect(&clip),
    }
}
