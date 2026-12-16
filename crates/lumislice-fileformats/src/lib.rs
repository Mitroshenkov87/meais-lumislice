//! Readers/writers for resin printer slice files.

pub use lumislice_core::{Error, Result};

pub mod anycubic;
pub mod cbddlp;
pub mod ctb;
pub mod ctb_encrypted;
pub mod fhd;
pub mod inspect;
pub mod output;
pub mod profile;
pub mod rle;
pub mod svgx;
pub mod wow;
