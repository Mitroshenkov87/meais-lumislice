//! Generation sidecar runtime, artifact validation, and process supervision.

pub mod artifact;
mod line;
#[cfg(feature = "mock")]
pub mod mock;
pub mod supervisor;

pub use artifact::{inspect_artifact, publish_artifact, verify_done, ArtifactLimits};
pub use supervisor::{Sidecar, SidecarConfig, SupervisorError};
