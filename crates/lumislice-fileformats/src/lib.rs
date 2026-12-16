//! Readers/writers for resin printer slice files.

pub use lumislice_core::{Error, Result};

pub mod anycubic;
pub mod cbddlp;
pub mod ctb;
pub mod ctb_encrypted;
pub mod goo;
pub mod inspect;
pub mod output;
pub mod profile;
pub mod prz;
pub mod rle;
