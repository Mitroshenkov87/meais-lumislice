//! Native model download and shared-store support compatible with VOXPrint MDL.
//!
//! The crate keeps model bytes in a content-addressed store, verifies signed
//! catalog metadata, and exposes deterministic per-application model views.

pub use catalog::{
    bundled_manifest, CatalogLoad, CatalogOrigin, CatalogStore, SignedCatalog,
    BUNDLED_MANIFEST_JSON,
};
mod catalog;
pub mod download;
pub mod error;
pub mod manifest;
pub mod paths;
pub mod state;
pub mod store;
pub mod trust;
pub mod util;
pub mod view;

pub use error::{Error, Result};
pub use manifest::{AppManifest, Descriptor, Model, ModelFile, VramTier};
pub use paths::SuitePaths;
pub use store::{BlobStatus, Store, StoreFile};
