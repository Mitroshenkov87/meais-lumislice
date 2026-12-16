use lumislice_core::LayerImage;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PrinterMask {
    pub enabled: bool,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Default for PrinterMask {
    fn default() -> Self {
        Self {
            enabled: false,
            width: 0,
            height: 0,
            pixels: Vec::new(),
        }
    }
}

impl PrinterMask {
    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        let len = pixel_len(width, height)?;
        Ok(Self {
            enabled: true,
            width,
            height,
            pixels: vec![255; len],
        })
    }

    pub fn import_png(path: &Path, width: u32, height: u32) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
        Self::from_png_bytes(&bytes, width, height)
    }

    pub fn from_png_bytes(bytes: &[u8], width: u32, height: u32) -> Result<Self, String> {
        let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
            .map_err(|error| format!("The printer mask must be a readable PNG: {error}"))?
            .to_luma8();
        if image.dimensions() != (width, height) {
            return Err(format!(
                "Printer mask resolution must be exactly {width}x{height}; imported PNG is {}x{}",
                image.width(),
                image.height()
            ));
        }
        Ok(Self {
            enabled: true,
            width,
            height,
            pixels: image.into_raw(),
        })
    }

    pub fn validate(&self, width: u32, height: u32) -> Result<(), String> {
        if !self.enabled && self.pixels.is_empty() {
            return Ok(());
        }
        if self.width != width || self.height != height {
            return Err(format!(
                "Printer mask resolution {}x{} does not match printer resolution {width}x{height}",
                self.width, self.height
            ));
        }
        let expected = pixel_len(width, height)?;
        if self.pixels.len() != expected {
            return Err(format!(
                "Printer mask contains {} pixels; expected {expected}",
                self.pixels.len()
            ));
        }
        Ok(())
    }

    pub fn set(&mut self, x: u32, y: u32, erase: bool) -> Result<(), String> {
        if x >= self.width || y >= self.height {
            return Err("Printer mask paint position is outside the image".into());
        }
        let index = y as usize * self.width as usize + x as usize;
        let pixel = self
            .pixels
            .get_mut(index)
            .ok_or_else(|| "Printer mask pixel buffer is invalid".to_owned())?;
        *pixel = if erase { 0 } else { 255 };
        Ok(())
    }

    pub fn invert(&mut self) {
        for pixel in &mut self.pixels {
            *pixel = 255 - *pixel;
        }
    }

    pub fn reset(&mut self) {
        self.pixels.fill(255);
    }

    pub fn apply(&self, image: &mut LayerImage) {
        if !self.enabled {
            return;
        }
        debug_assert_eq!((image.width, image.height), (self.width, self.height));
        for (pixel, &mask) in image.pixels.raw_mut().iter_mut().zip(&self.pixels) {
            *pixel = ((u16::from(*pixel) * u16::from(mask) + 127) / 255) as u8;
        }
    }
}

fn pixel_len(width: u32, height: u32) -> Result<usize, String> {
    if width == 0 || height == 0 {
        return Err("Printer mask resolution must be greater than zero".into());
    }
    width
        .checked_mul(height)
        .and_then(|len| usize::try_from(len).ok())
        .ok_or_else(|| "Printer mask resolution is too large".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_editing_and_application_use_exact_printer_pixels() {
        let mut png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png, 3, 2);
            encoder.set_color(png::ColorType::Grayscale);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[255, 128, 0, 255, 255, 255])
                .unwrap();
        }
        let mut mask = PrinterMask::from_png_bytes(&png, 3, 2).unwrap();
        assert_eq!(mask.pixels, [255, 128, 0, 255, 255, 255]);
        assert!(PrinterMask::from_png_bytes(&png, 2, 3)
            .unwrap_err()
            .contains("exactly 2x3"));
        mask.set(0, 0, true).unwrap();
        mask.set(2, 0, false).unwrap();
        mask.invert();
        assert_eq!(mask.pixels, [255, 127, 0, 0, 0, 0]);
        mask.reset();
        mask.set(1, 0, true).unwrap();
        let mut image = LayerImage {
            width: 3,
            height: 2,
            pixels: vec![255; 6].into(),
        };
        mask.apply(&mut image);
        assert_eq!(image.pixels.to_vec(), [255, 0, 255, 255, 255, 255]);
    }

    #[test]
    fn disabled_default_is_pixel_identical() {
        let mut image = LayerImage {
            width: 2,
            height: 1,
            pixels: vec![0, 173].into(),
        };
        let before = image.pixels.to_vec();
        PrinterMask::default().apply(&mut image);
        assert_eq!(image.pixels.to_vec(), before);
    }
}
