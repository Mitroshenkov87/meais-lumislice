//! Lumislice generation sidecar.

pub mod alpha;
mod artifact;
mod line;
pub mod mock;
#[cfg(feature = "lux3d")]
pub mod real;
mod stdio;
pub mod supervisor;

pub use artifact::{inspect_artifact, publish_artifact, verify_done, ArtifactLimits};
