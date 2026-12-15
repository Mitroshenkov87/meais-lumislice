//! Generation sidecar runtime, artifact validation, and process supervision.

pub mod artifact;
mod line;
#[cfg(feature = "mock")]
pub mod mock;
pub mod pins;
pub mod sd;
pub mod supervisor;
pub mod text_pipeline;

pub use artifact::{inspect_artifact, publish_artifact, verify_done, ArtifactLimits};
pub use supervisor::{Sidecar, SidecarConfig, SupervisorError};
