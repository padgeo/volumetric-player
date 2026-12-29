//! Plays volumetric clips in a web browser.
//!
//! The picture on screen decides which mesh is drawn. Both carry the same frame number, so a slow
//! decoder can delay playback but can never pair a mesh with the wrong picture.

pub mod buffering;
pub mod camera;
pub mod clock;

#[cfg(target_arch = "wasm32")]
mod audio;
#[cfg(target_arch = "wasm32")]
mod decoder;
#[cfg(target_arch = "wasm32")]
mod player;
#[cfg(target_arch = "wasm32")]
mod renderer;
