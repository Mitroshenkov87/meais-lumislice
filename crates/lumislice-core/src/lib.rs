//! Lumislice shared types.

pub mod estimate;
pub mod material;
pub mod output_capability;
pub mod printer;

pub use estimate::PrintEstimate;
pub use material::{ResinDatabase, ResinProfile};
pub use output_capability::{OutputFormatCapability, OutputFormatCatalog};
pub use printer::{MachineProfile, Printer, PrinterDatabase, PrinterDefaults};

#[derive(Clone, Copy, Debug, Default, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LatticePattern {
    #[default]
    ThreeAxis,
    Bcc,
    Fcc,
}

/// A monochrome (8-bit grayscale) layer bitmap. `0` = cured off, `255` = full cure.
#[derive(Clone, Debug)]
pub struct LayerImage {
    pub width: u32,
    pub height: u32,
    /// Row-major, `width * height` bytes. The buffer may hold the pixels
    /// verbatim or in a lossless run-length form (see [`PixelData`]).
    pub pixels: PixelData,
}

impl LayerImage {
    pub fn new(width: u32, height: u32) -> Self {
        Self::try_new(width, height).expect("LayerImage dimensions overflow usize")
    }

    /// Construct a zeroed `LayerImage`, returning `Error::Invalid` if
    /// `width * height` overflows `u32` or `usize`.
    pub fn try_new(width: u32, height: u32) -> Result<Self> {
        let len = Self::checked_len(width, height)?;
        Ok(Self {
            width,
            height,
            pixels: vec![0u8; len].into(),
        })
    }

    /// Verify that `width * height` does not overflow `u32` or `usize` and that
    /// `self.pixels.len() == width * height`.
    pub fn validate(&self) -> Result<()> {
        let expected = Self::checked_len(self.width, self.height)?;
        if self.pixels.len() != expected {
            return Err(Error::Invalid(format!(
                "LayerImage pixel buffer length {} does not match {}x{} ({})",
                self.pixels.len(),
                self.width,
                self.height,
                expected
            )));
        }
        Ok(())
    }

    fn checked_len(width: u32, height: u32) -> Result<usize> {
        width
            .checked_mul(height)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| {
                Error::Invalid(format!(
                    "LayerImage dimensions {}x{} overflow pixel count",
                    width, height
                ))
            })
    }

    /// Non-zero (cured) pixel count, used for layer area/exposure stats.
    pub fn nonzero(&self) -> u64 {
        self.pixels.nonzero()
    }
}

/// Per-layer exposure and motion parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerParams {
    pub exposure_s: f32,
    pub lift_height_mm: f32,
    pub lift_speed_mm_min: f32,
    pub retract_speed_mm_min: f32,
    pub light_off_delay_s: f32,
    pub rest_before_lift_s: f32,
    pub rest_after_lift_s: f32,
    pub lift_height_2_mm: f32,
    pub lift_speed_2_mm_min: f32,
    pub retract_height_2_mm: f32,
    pub retract_speed_2_mm_min: f32,
    pub light_pwm: u16,
}

impl Default for LayerParams {
    fn default() -> Self {
        Self {
            exposure_s: 2.5,
            lift_height_mm: 6.0,
            lift_speed_mm_min: 60.0,
            retract_speed_mm_min: 150.0,
            light_off_delay_s: 0.5,
            rest_before_lift_s: 0.0,
            rest_after_lift_s: 0.0,
            lift_height_2_mm: 0.0,
            lift_speed_2_mm_min: 0.0,
            retract_height_2_mm: 0.0,
            retract_speed_2_mm_min: 0.0,
            light_pwm: 255,
        }
    }
}

impl LayerParams {
    pub fn has_extended_motion(&self) -> bool {
        self.rest_before_lift_s != 0.0
            || self.rest_after_lift_s != 0.0
            || self.lift_height_2_mm != 0.0
            || self.lift_speed_2_mm_min != 0.0
            || self.retract_height_2_mm != 0.0
            || self.retract_speed_2_mm_min != 0.0
            || self.light_pwm != 255
    }
}

impl Layer {
    pub fn height_mm(&self, previous_z_mm: f32) -> f32 {
        (self.z_mm - previous_z_mm).max(0.0)
    }
}

/// The whole job handed to a file writer: machine geometry, global params, layers.
#[derive(Clone, Debug)]
pub struct PrintJob {
    pub machine_name: String,
    /// LCD resolution in pixels.
    pub resolution: (u32, u32),
    /// Physical build area in millimetres (x, y) and max Z height.
    pub display_mm: (f32, f32),
    pub machine_z_mm: f32,
    pub layer_height_mm: f32,
    pub bottom_layers: u32,
    pub bottom: LayerParams,
    pub normal: LayerParams,
    pub transition_layers: u32,
    pub anti_alias_level: u32,
    pub blur_level: u32,
    pub resin_density_g_ml: f32,
    pub resin_cost_per_kg: f32,
    pub support_volume_ml: f64,
    pub modified_timestamp_minutes: u32,
    pub layers: Vec<Layer>,
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub image: LayerImage,
    pub z_mm: f32,
    pub params: LayerParams,
}

/// Pixel storage of a [`LayerImage`].
///
/// Sliced jobs of tall, detailed models hold thousands of full-LCD bitmaps, and
/// keeping every one of them verbatim exhausts memory on a 16 GB machine. Most
/// pixels of a layer are long runs of one value, so a finished layer is stored
/// run-length encoded without loss and decoded on demand, one layer at a time.
///
/// There is deliberately no `Deref<Target = [u8]>`: a borrowed slice of a
/// compressed layer would need a cached decoded copy, and caching silently
/// re-inflates every layer that is read once. Readers use [`PixelData::as_raw`]
/// for verbatim data, [`PixelData::to_vec`] for a decoded copy, or
/// [`PixelData::runs`] to stream runs without decoding. Single pixels can be
/// read with indexing in either form; mutable indexing decodes first.
///
/// Encoded form: a sequence of runs. Each run is the pixel value followed by
/// the run length as an unsigned LEB128 varint (at least 1).
#[derive(Clone, Debug, Default)]
pub struct PixelData {
    storage: PixelStorage,
}

#[derive(Clone, Debug)]
enum PixelStorage {
    Raw(Vec<u8>),
    Rle {
        data: Vec<u8>,
        len: usize,
        nonzero: u64,
    },
}

impl Default for PixelStorage {
    fn default() -> Self {
        Self::Raw(Vec::new())
    }
}

/// Every byte value, so indexing a compressed layer can hand out a `&u8`.
static BYTE_VALUES: [u8; 256] = {
    let mut values = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        values[i] = i as u8;
        i += 1;
    }
    values
};

impl PixelData {
    /// Number of pixels.
    pub fn len(&self) -> usize {
        match &self.storage {
            PixelStorage::Raw(raw) => raw.len(),
            PixelStorage::Rle { len, .. } => *len,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the pixels are stored run-length encoded.
    pub fn is_compressed(&self) -> bool {
        matches!(self.storage, PixelStorage::Rle { .. })
    }

    /// Bytes currently held by the storage (encoded size when compressed).
    pub fn stored_bytes(&self) -> usize {
        match &self.storage {
            PixelStorage::Raw(raw) => raw.capacity(),
            PixelStorage::Rle { data, .. } => data.capacity(),
        }
    }

    /// Verbatim pixels, or `None` when the layer is compressed.
    pub fn as_raw(&self) -> Option<&[u8]> {
        match &self.storage {
            PixelStorage::Raw(raw) => Some(raw),
            PixelStorage::Rle { .. } => None,
        }
    }

    /// Verbatim pixels for editing; decodes a compressed layer first.
    pub fn raw_mut(&mut self) -> &mut Vec<u8> {
        self.decompress();
        match &mut self.storage {
            PixelStorage::Raw(raw) => raw,
            PixelStorage::Rle { .. } => unreachable!("decompressed above"),
        }
    }

    /// A decoded copy of the pixels.
    pub fn to_vec(&self) -> Vec<u8> {
        match &self.storage {
            PixelStorage::Raw(raw) => raw.clone(),
            PixelStorage::Rle { data, len, .. } => decode_runs(data, *len),
        }
    }

    /// Runs of `(value, length)` in row-major order, without decoding.
    pub fn runs(&self) -> Runs<'_> {
        match &self.storage {
            PixelStorage::Raw(raw) => Runs::Raw { raw, pos: 0 },
            PixelStorage::Rle { data, len, .. } => Runs::Rle {
                data,
                pos: 0,
                left: *len,
            },
        }
    }

    /// Replaces verbatim storage with the lossless run-length form. Layers
    /// that do not shrink stay verbatim.
    pub fn compress(&mut self) {
        let PixelStorage::Raw(raw) = &self.storage else {
            return;
        };
        if raw.is_empty() {
            return;
        }
        let (mut data, nonzero) = encode_runs(raw);
        if data.len() < raw.len() {
            data.shrink_to_fit();
            let len = raw.len();
            self.storage = PixelStorage::Rle { data, len, nonzero };
        }
    }

    /// Converts back to verbatim storage.
    pub fn decompress(&mut self) {
        if let PixelStorage::Rle { data, len, .. } = &self.storage {
            self.storage = PixelStorage::Raw(decode_runs(data, *len));
        }
    }

    /// Non-zero pixel count without decoding when compressed.
    pub fn nonzero(&self) -> u64 {
        match &self.storage {
            PixelStorage::Raw(raw) => raw.iter().filter(|&&p| p != 0).count() as u64,
            PixelStorage::Rle { nonzero, .. } => *nonzero,
        }
    }

    pub fn clear(&mut self) {
        self.storage = PixelStorage::Raw(Vec::new());
    }

    pub fn pop(&mut self) -> Option<u8> {
        self.raw_mut().pop()
    }

    /// One pixel, decoding at most the runs before it.
    pub fn get(&self, index: usize) -> Option<u8> {
        match &self.storage {
            PixelStorage::Raw(raw) => raw.get(index).copied(),
            PixelStorage::Rle { len, .. } if index >= *len => None,
            PixelStorage::Rle { .. } => {
                let mut start = 0;
                for (value, run) in self.runs() {
                    if index < start + run {
                        return Some(value);
                    }
                    start += run;
                }
                None
            }
        }
    }
}

/// Iterator over the runs of a [`PixelData`]; see [`PixelData::runs`].
pub enum Runs<'a> {
    Raw {
        raw: &'a [u8],
        pos: usize,
    },
    Rle {
        data: &'a [u8],
        pos: usize,
        left: usize,
    },
}

impl Iterator for Runs<'_> {
    type Item = (u8, usize);
    fn next(&mut self) -> Option<(u8, usize)> {
        match self {
            Runs::Raw { raw, pos } => {
                let value = *raw.get(*pos)?;
                let start = *pos;
                while *pos < raw.len() && raw[*pos] == value {
                    *pos += 1;
                }
                Some((value, *pos - start))
            }
            Runs::Rle { data, pos, left } => {
                if *left == 0 || *pos >= data.len() {
                    return None;
                }
                let value = data[*pos];
                *pos += 1;
                let mut run = 0_u64;
                let mut shift = 0;
                while *pos < data.len() {
                    let byte = data[*pos];
                    *pos += 1;
                    run |= u64::from(byte & 0x7f) << shift;
                    shift += 7;
                    if byte & 0x80 == 0 {
                        break;
                    }
                }
                let run = usize::try_from(run).unwrap_or(usize::MAX).min(*left);
                *left -= run;
                Some((value, run))
            }
        }
    }
}

fn encode_runs(raw: &[u8]) -> (Vec<u8>, u64) {
    let mut out = Vec::with_capacity(raw.len() / 64 + 16);
    let mut nonzero = 0_u64;
    for (value, run) in (Runs::Raw { raw, pos: 0 }) {
        if value != 0 {
            nonzero += run as u64;
        }
        out.push(value);
        let mut n = run as u64;
        loop {
            let byte = (n & 0x7f) as u8;
            n >>= 7;
            if n == 0 {
                out.push(byte);
                break;
            }
            out.push(byte | 0x80);
        }
    }
    (out, nonzero)
}

fn decode_runs(data: &[u8], len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    for (value, run) in (Runs::Rle {
        data,
        pos: 0,
        left: len,
    }) {
        out.resize(out.len() + run, value);
    }
    out.resize(len, 0);
    out
}

impl From<Vec<u8>> for PixelData {
    fn from(raw: Vec<u8>) -> Self {
        Self {
            storage: PixelStorage::Raw(raw),
        }
    }
}

impl From<&[u8]> for PixelData {
    fn from(raw: &[u8]) -> Self {
        Self::from(raw.to_vec())
    }
}

impl std::ops::Index<usize> for PixelData {
    type Output = u8;
    fn index(&self, index: usize) -> &u8 {
        match &self.storage {
            PixelStorage::Raw(raw) => &raw[index],
            PixelStorage::Rle { len, .. } => {
                let value = self
                    .get(index)
                    .unwrap_or_else(|| panic!("pixel index {index} out of range for {len} pixels"));
                &BYTE_VALUES[usize::from(value)]
            }
        }
    }
}

impl std::ops::IndexMut<usize> for PixelData {
    fn index_mut(&mut self, index: usize) -> &mut u8 {
        &mut self.raw_mut()[index]
    }
}

fn runs_equal(a: Runs<'_>, b: Runs<'_>) -> bool {
    a.eq(b)
}

impl PartialEq for PixelData {
    fn eq(&self, other: &Self) -> bool {
        if self.len() != other.len() {
            return false;
        }
        match (&self.storage, &other.storage) {
            (PixelStorage::Raw(a), PixelStorage::Raw(b)) => a == b,
            (PixelStorage::Rle { data: a, .. }, PixelStorage::Rle { data: b, .. }) => a == b,
            _ => runs_equal(self.runs(), other.runs()),
        }
    }
}

impl Eq for PixelData {}

impl PartialEq<[u8]> for PixelData {
    fn eq(&self, other: &[u8]) -> bool {
        self.len() == other.len() && runs_equal(self.runs(), Runs::Raw { raw: other, pos: 0 })
    }
}

impl PartialEq<Vec<u8>> for PixelData {
    fn eq(&self, other: &Vec<u8>) -> bool {
        *self == other[..]
    }
}

impl PartialEq<PixelData> for Vec<u8> {
    fn eq(&self, other: &PixelData) -> bool {
        *other == self[..]
    }
}

impl<'a> PartialEq<&'a [u8]> for PixelData {
    fn eq(&self, other: &&'a [u8]) -> bool {
        *self == **other
    }
}

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("i/o: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsupported format version: {0:#x}")]
    UnsupportedVersion(u32),
    #[error("invalid data: {0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_data_compression_is_lossless() {
        let mut raw = vec![0u8; 5000];
        raw[10..400].fill(255);
        raw[400] = 7;
        raw[4999] = 1;
        let mut data = PixelData::from(raw.clone());
        data.compress();
        assert!(data.is_compressed());
        assert!(data.stored_bytes() < 64);
        assert_eq!(data.len(), raw.len());
        assert_eq!(data.nonzero(), 392);
        assert_eq!(data.to_vec(), raw);
        assert_eq!(data, raw);
        assert_eq!(data[400], 7);
        assert_eq!(data[4999], 1);
        assert_eq!(data.get(5000), None);
        let runs: usize = data.runs().map(|(_, n)| n).sum();
        assert_eq!(runs, 5000);
        data[0] = 9;
        assert!(!data.is_compressed());
        raw[0] = 9;
        assert_eq!(data.as_raw(), Some(&raw[..]));
    }

    #[test]
    fn try_new_succeeds_for_valid_dimensions() {
        let img = LayerImage::try_new(16, 8).unwrap();
        assert_eq!(img.width, 16);
        assert_eq!(img.height, 8);
        assert_eq!(img.pixels.len(), 128);
        assert!(img.validate().is_ok());
    }

    #[test]
    fn try_new_rejects_overflow() {
        let err = LayerImage::try_new(u32::MAX, u32::MAX);
        assert!(err.is_err());
    }

    #[test]
    fn validate_rejects_length_mismatch() {
        let img = LayerImage {
            width: 4,
            height: 4,
            pixels: vec![0; 10].into(),
        };
        assert!(img.validate().is_err());
    }

    #[test]
    fn validate_rejects_dimension_overflow() {
        let img = LayerImage {
            width: u32::MAX,
            height: 2,
            pixels: Vec::<u8>::new().into(),
        };
        assert!(img.validate().is_err());
    }
}
