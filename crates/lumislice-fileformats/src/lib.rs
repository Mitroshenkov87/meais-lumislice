//! Readers/writers for resin printer slice files.

pub use lumislice_core::{Error, Result};

pub mod anycubic;
pub mod anycubic_binary;
pub mod cbddlp;
pub mod ctb;
pub mod ctb_encrypted;
pub mod cxdlp;
pub mod cxdlpv4;
pub mod goo;
pub mod inspect;
pub mod output;
pub mod photon;
pub mod photons;
pub mod phz;
pub mod profile;
pub mod prz;
pub mod rle;
