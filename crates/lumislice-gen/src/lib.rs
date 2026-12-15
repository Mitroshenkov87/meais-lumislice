//! Generation sidecar runtime, artifact validation, and process supervision.

pub mod alpha;
pub mod artifact;
mod line;
#[cfg(feature = "mock")]
pub mod mock;
pub mod pins;
#[cfg(feature = "lux3d")]
pub mod real;
pub mod sd;
mod stdio;
pub mod supervisor;
pub mod text_pipeline;

pub use artifact::{inspect_artifact, publish_artifact, verify_done, ArtifactLimits};
pub use supervisor::{Sidecar, SidecarConfig, SupervisorError};
