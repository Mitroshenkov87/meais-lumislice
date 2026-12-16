use image::{DynamicImage, GrayImage, ImageFormat};
use lumislice_core::{LayerImage, PrintJob};
use std::io::Cursor;
use std::path::{Path, PathBuf};

pub const MAX_PNG_RANGE: usize = 512;

pub fn read_png(path: &Path, width: u32, height: u32) -> Result<LayerImage, String> {
    let image = image::open(path)
        .map_err(|error| format!("Cannot open PNG {}: {error}", path.display()))?
        .to_luma8();
    if image.width() != width || image.height() != height {
        return Err(format!(
            "PNG resolution {}x{} does not match layer resolution {}x{}",
            image.width(),
            image.height(),
            width,
            height
        ));
    }
    let layer = LayerImage {
        width,
        height,
        pixels: image.into_raw().into(),
    };
    layer.validate().map_err(|error| error.to_string())?;
    Ok(layer)
}

pub fn read_png_range(
    job: &PrintJob,
    from_layer: usize,
    to_layer: usize,
    paths: &[PathBuf],
) -> Result<Vec<LayerImage>, String> {
    let range = checked_range(job, from_layer, to_layer)?;
    let count = range.clone().count();
    if paths.len() != count {
        return Err(format!(
            "Select exactly {count} PNG files for the inclusive layer range"
        ));
    }
    range
        .zip(paths)
        .map(|(layer, path)| {
            let image = &job.layers[layer].image;
            read_png(path, image.width, image.height)
        })
        .collect()
}

pub fn write_png(image: &LayerImage, path: &Path) -> Result<(), String> {
    image.validate().map_err(|error| error.to_string())?;
    let pixels = GrayImage::from_raw(image.width, image.height, image.pixels.to_vec())
        .ok_or("Layer pixel buffer does not match its dimensions")?;
    let mut encoded = Cursor::new(Vec::new());
    DynamicImage::ImageLuma8(pixels)
        .write_to(&mut encoded, ImageFormat::Png)
        .map_err(|error| format!("Cannot encode PNG: {error}"))?;
    lumislice_mdl::util::atomic_write(path, encoded.get_ref()).map_err(|error| error.to_string())
}

pub fn write_png_range(
    job: &PrintJob,
    from_layer: usize,
    to_layer: usize,
    folder: &Path,
) -> Result<Vec<PathBuf>, String> {
    let range = checked_range(job, from_layer, to_layer)?;
    let mut paths = Vec::with_capacity(range.clone().count());
    for layer in range {
        let path = folder.join(format!("layer-{:05}.png", layer + 1));
        write_png(&job.layers[layer].image, &path)?;
        paths.push(path);
    }
    Ok(paths)
}

fn checked_range(
    job: &PrintJob,
    from_layer: usize,
    to_layer: usize,
) -> Result<std::ops::RangeInclusive<usize>, String> {
    if from_layer > to_layer || to_layer >= job.layers.len() {
        return Err("PNG layer range is out of bounds".into());
    }
    let count = to_layer - from_layer + 1;
    if count > MAX_PNG_RANGE {
        return Err(format!(
            "PNG layer range is limited to {MAX_PNG_RANGE} layers"
        ));
    }
    Ok(from_layer..=to_layer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumislice_core::{Layer, LayerParams};

    fn job() -> PrintJob {
        PrintJob {
            machine_name: "Test".into(),
            resolution: (8, 6),
            display_mm: (8.0, 6.0),
            machine_z_mm: 20.0,
            layer_height_mm: 0.05,
            bottom_layers: 1,
            bottom: LayerParams::default(),
            normal: LayerParams::default(),
            transition_layers: 0,
            anti_alias_level: 1,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 0,
            layers: (0..3)
                .map(|index| Layer {
                    image: LayerImage::new(8, 6),
                    z_mm: (index + 1) as f32 * 0.05,
                    params: LayerParams::default(),
                })
                .collect(),
        }
    }

    #[test]
    fn png_round_trip_preserves_resolution_and_every_gray_value() {
        let mut job = job();
        job.layers[1].image.pixels = (0..48).map(|value| value * 5).collect::<Vec<_>>().into();
        let directory = tempfile::tempdir().unwrap();
        let paths = write_png_range(&job, 1, 1, directory.path()).unwrap();
        assert_eq!(paths[0].file_name().unwrap(), "layer-00002.png");
        let decoded = read_png_range(&job, 1, 1, &paths).unwrap();
        assert_eq!(decoded[0].pixels, job.layers[1].image.pixels);
        assert_eq!(decoded[0].width, 8);
        assert_eq!(decoded[0].height, 6);
    }

    #[test]
    fn range_import_validates_count_resolution_and_bounds_before_mutation() {
        let job = job();
        let directory = tempfile::tempdir().unwrap();
        write_png_range(&job, 0, 1, directory.path()).unwrap();
        let mut paths = write_png_range(&job, 0, 1, directory.path()).unwrap();
        assert!(read_png_range(&job, 0, 1, &paths[..1]).is_err());
        assert!(read_png_range(&job, 1, 0, &paths).is_err());
        assert!(read_png_range(&job, 0, 3, &paths).is_err());
        paths.reverse();
        let decoded = read_png_range(&job, 0, 1, &paths).unwrap();
        assert_eq!(decoded.len(), 2);
    }
}
