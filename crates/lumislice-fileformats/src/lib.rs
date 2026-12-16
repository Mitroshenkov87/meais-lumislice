//! Readers/writers for resin printer slice files.

pub use lumislice_core::{Error, Result};

pub mod anycubic;
mod archive;
pub mod cbddlp;
pub mod chitubox_zip;
pub mod ctb;
pub mod ctb_encrypted;
pub mod cws;
pub mod inspect;
pub mod output;
pub mod profile;
pub mod rle;
