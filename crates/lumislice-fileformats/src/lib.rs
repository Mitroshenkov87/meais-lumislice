//! Readers/writers for resin printer slice files.

pub use lumislice_core::{Error, Result};

pub mod anycubic;
pub mod anycubic_binary;
mod archive;
pub mod cbddlp;
pub mod chitubox_zip;
pub mod ctb;
pub mod ctb_encrypted;
pub mod cws;
pub mod cxdlp;
pub mod cxdlpv4;
pub mod fdg;
pub mod fhd;
pub mod goo;
pub mod inspect;
pub mod lgs;
pub mod output;
pub mod photon;
pub mod photons;
pub mod phz;
pub mod profile;
pub mod prz;
pub mod qdt;
pub mod qdx;
pub mod rle;
pub mod slc;
pub mod svgx;
pub mod wow;
