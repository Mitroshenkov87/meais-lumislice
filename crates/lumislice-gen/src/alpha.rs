use image::{DynamicImage, Rgba, RgbaImage};
use std::fmt;

const ALPHA_BINS: usize = 20;
const ALPHA_THRESHOLD: u8 = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlphaError(pub String);

impl fmt::Display for AlphaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for AlphaError {}

pub fn has_valid_triposg_alpha(image: &DynamicImage) -> bool {
    image.color().has_alpha() && rgba_has_valid_triposg_alpha(&image.to_rgba8())
}

pub fn rgba_has_valid_triposg_alpha(image: &RgbaImage) -> bool {
    let (transparent, opaque) = extreme_alpha_bins(image);
    let pixels = u64::from(image.width()) * u64::from(image.height());
    pixels > 0 && transparent * 100 >= pixels && opaque * 100 >= pixels
}

pub fn extreme_alpha_bins(image: &RgbaImage) -> (u64, u64) {
    let mut bins = [0_u64; ALPHA_BINS];
    for pixel in image.pixels() {
        bins[usize::from(pixel[3]) * ALPHA_BINS / 256] += 1;
    }
    (bins[0], bins[ALPHA_BINS - 1])
}

pub fn prepare_triposg_alpha(source: &RgbaImage) -> Result<RgbaImage, AlphaError> {
    if source.width() == 0 || source.height() == 0 {
        return Err(AlphaError("segmentation produced an empty image".into()));
    }
    let mut thresholded = source.clone();
    for pixel in thresholded.pixels_mut() {
        pixel[3] = if pixel[3] >= ALPHA_THRESHOLD { 255 } else { 0 };
    }
    if rgba_has_valid_triposg_alpha(&thresholded) {
        return Ok(thresholded);
    }

    let (_, opaque) = extreme_alpha_bins(&thresholded);
    let original_pixels = u64::from(source.width()) * u64::from(source.height());
    if opaque * 100 < original_pixels {
        return Err(AlphaError(
            "segmentation mask has less than 1% foreground pixels".into(),
        ));
    }

    let mut bordered = thresholded;
    loop {
        bordered = transparent_border(&bordered)?;
        if rgba_has_valid_triposg_alpha(&bordered) {
            return Ok(bordered);
        }
        let (_, opaque) = extreme_alpha_bins(&bordered);
        let pixels = u64::from(bordered.width()) * u64::from(bordered.height());
        if opaque * 100 < pixels {
            return Err(AlphaError(
                "segmentation mask cannot satisfy both TripoSG alpha bins".into(),
            ));
        }
    }
}

fn transparent_border(source: &RgbaImage) -> Result<RgbaImage, AlphaError> {
    let width = source
        .width()
        .checked_add(2)
        .ok_or_else(|| AlphaError("segmentation border dimensions overflow".into()))?;
    let height = source
        .height()
        .checked_add(2)
        .ok_or_else(|| AlphaError("segmentation border dimensions overflow".into()))?;
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| AlphaError("segmentation border dimensions overflow".into()))?;
    if pixels > crate::artifact::ArtifactLimits::default().max_decoded_pixels {
        return Err(AlphaError(
            "segmentation border exceeds the decoded-pixel limit".into(),
        ));
    }

    let mut output = RgbaImage::from_pixel(width, height, Rgba([0, 0, 0, 0]));
    for (x, y, pixel) in source.enumerate_pixels() {
        output.put_pixel(x + 1, y + 1, *pixel);
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_alpha_requires_an_actual_channel_and_both_extreme_bins() {
        let rgba = RgbaImage::from_fn(10, 10, |x, _| {
            if x == 0 {
                Rgba([10, 20, 30, 0])
            } else {
                Rgba([10, 20, 30, 255])
            }
        });
        assert!(has_valid_triposg_alpha(&DynamicImage::ImageRgba8(
            rgba.clone()
        )));
        assert!(!has_valid_triposg_alpha(&DynamicImage::ImageRgb8(
            DynamicImage::ImageRgba8(rgba).to_rgb8()
        )));
    }

    #[test]
    fn opaque_rgba_does_not_skip_segmentation() {
        let opaque = DynamicImage::ImageRgba8(RgbaImage::from_pixel(16, 16, Rgba([1, 2, 3, 255])));
        assert!(!has_valid_triposg_alpha(&opaque));
    }

    #[test]
    fn thresholds_difficult_alpha_and_adds_only_the_needed_border() {
        let source = RgbaImage::from_pixel(4, 4, Rgba([20, 30, 40, 128]));
        let prepared = prepare_triposg_alpha(&source).unwrap();
        assert!(prepared.width() > source.width());
        assert!(prepared.height() > source.height());
        assert!(rgba_has_valid_triposg_alpha(&prepared));
        assert!(prepared
            .pixels()
            .all(|pixel| pixel[3] == 0 || pixel[3] == 255));
        assert_eq!(prepared.get_pixel(0, 0)[3], 0);
    }

    #[test]
    fn exact_one_percent_bins_are_valid() {
        let image = RgbaImage::from_fn(10, 10, |x, y| {
            Rgba([0, 0, 0, if x == 0 && y == 0 { 0 } else { 255 }])
        });
        assert_eq!(extreme_alpha_bins(&image), (1, 99));
        assert!(rgba_has_valid_triposg_alpha(&image));
    }

    #[test]
    fn rejects_a_mask_without_enough_foreground() {
        let mut image = RgbaImage::from_pixel(100, 100, Rgba([0, 0, 0, 0]));
        image.put_pixel(0, 0, Rgba([255, 255, 255, 255]));
        assert!(prepare_triposg_alpha(&image).is_err());
    }
}
