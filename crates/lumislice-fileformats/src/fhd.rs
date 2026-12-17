//! SparkMaker FHD text container.
//!
//! FHD uses WOW framing and column-major packed images at the panel's native
//! 1920x1080 orientation.

use crate::wow::{self, Profile};
use lumislice_core::{PrintJob, Result};

pub const RESOLUTION: (u32, u32) = (1920, 1080);
pub const PACKED_RESOLUTION: (u32, u32) = RESOLUTION;
pub const DISPLAY_MM: (f32, f32) = (110.016, 61.885);
pub const BUILD_HEIGHT_MM: f32 = 125.0;

pub fn write(job: &PrintJob) -> Result<Vec<u8>> {
    wow::write_profile(job, Profile::Fhd)
}

pub fn read(data: &[u8]) -> Result<PrintJob> {
    wow::read_profile(data, Profile::Fhd)
}
