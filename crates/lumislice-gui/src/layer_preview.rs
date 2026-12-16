use eframe::egui;
use lumislice_core::Layer;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayerSelection {
    number: u32,
}

impl LayerSelection {
    pub fn number(self, layer_count: usize) -> Option<u32> {
        clamped_layer_number(self.number, layer_count)
    }

    pub fn index(self, layer_count: usize) -> Option<usize> {
        usize::try_from(self.number(layer_count)? - 1).ok()
    }

    pub fn set_number(&mut self, requested: u32, layer_count: usize) {
        if let Some(number) = clamped_layer_number(requested, layer_count) {
            self.number = number;
        }
    }
}

pub fn clamped_layer_number(requested: u32, layer_count: usize) -> Option<u32> {
    let layer_count = u32::try_from(layer_count).ok()?;
    if layer_count == 0 {
        None
    } else {
        Some(requested.clamp(1, layer_count))
    }
}

pub fn selected_layer(layers: &[Layer], selection: LayerSelection) -> Option<&Layer> {
    layers.get(selection.index(layers.len())?)
}

pub fn layer_color_image(layer: &Layer) -> Option<egui::ColorImage> {
    layer_color_image_compared(layer, None, crate::layer_tools::ReferenceMode::Off)
}

pub fn layer_color_image_compared(
    layer: &Layer,
    reference: Option<&Layer>,
    mode: crate::layer_tools::ReferenceMode,
) -> Option<egui::ColorImage> {
    const MAX_TEXTURE_DIMENSION: usize = 2048;

    let image = &layer.image;
    let size = [image.width as usize, image.height as usize];
    let pixel_count = size[0].checked_mul(size[1])?;
    if image.width == 0 || image.height == 0 || image.pixels.len() != pixel_count {
        return None;
    }
    let reference = reference.filter(|reference| {
        mode != crate::layer_tools::ReferenceMode::Off
            && reference.image.width == image.width
            && reference.image.height == image.height
            && reference.image.pixels.len() == pixel_count
    });
    let decoded = image.pixels.to_vec();
    let source: &[u8] = &decoded;
    let scale = size[0].max(size[1]) as f32 / MAX_TEXTURE_DIMENSION as f32;
    let target = if scale <= 1.0 {
        size
    } else {
        [
            (size[0] as f32 / scale).round().max(1.0) as usize,
            (size[1] as f32 / scale).round().max(1.0) as usize,
        ]
    };
    let mut pixels = vec![egui::Color32::BLACK; target[0] * target[1]];
    for (y, row) in pixels.chunks_exact_mut(target[0]).enumerate() {
        let source_y = y * size[1] / target[1];
        let source_y_end = ((y + 1) * size[1] / target[1]).max(source_y + 1);
        for (x, pixel) in row.iter_mut().enumerate() {
            let source_x = x * size[0] / target[0];
            let source_x_end = ((x + 1) * size[0] / target[0]).max(source_x + 1);
            let current = if reference.is_none() {
                let mut maximum = 0_u8;
                for source_y in source_y..source_y_end {
                    let row_start = source_y * size[0];
                    maximum = maximum.max(
                        source[row_start + source_x..row_start + source_x_end]
                            .iter()
                            .copied()
                            .max()
                            .unwrap_or(0),
                    );
                }
                maximum
            } else {
                source[source_y * size[0] + source_x]
            };
            let reference = reference
                .and_then(|reference| reference.image.pixels.get(source_y * size[0] + source_x));
            *pixel = crate::layer_tools::comparison_color(current, reference, mode);
        }
    }
    Some(egui::ColorImage::new(target, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumislice_core::{LayerImage, LayerParams};

    fn layer(number: u8, z_mm: f32) -> Layer {
        Layer {
            image: LayerImage {
                width: 2,
                height: 1,
                pixels: vec![0, number].into(),
            },
            z_mm,
            params: LayerParams {
                exposure_s: 2.0,
                lift_height_mm: 5.0,
                lift_speed_mm_min: 60.0,
                retract_speed_mm_min: 120.0,
                light_off_delay_s: 0.0,
                ..LayerParams::default()
            },
        }
    }

    #[test]
    fn layer_selection_is_clamped_to_available_layers() {
        let layers = vec![layer(10, 0.05), layer(20, 0.10), layer(30, 0.15)];
        let mut selection = LayerSelection::default();
        assert_eq!(selection.number(layers.len()), Some(1));
        assert_eq!(selected_layer(&layers, selection).unwrap().z_mm, 0.05);

        selection.set_number(2, layers.len());
        assert_eq!(selection.index(layers.len()), Some(1));
        selection.set_number(u32::MAX, layers.len());
        assert_eq!(selection.number(layers.len()), Some(3));
        selection.set_number(0, layers.len());
        assert_eq!(selection.number(layers.len()), Some(1));

        assert_eq!(selection.number(0), None);
        assert!(selected_layer(&[], selection).is_none());
    }

    #[test]
    fn selected_layer_bitmap_is_decoded_on_demand_as_grayscale() {
        let layers = vec![layer(10, 0.05), layer(128, 0.10)];
        let mut selection = LayerSelection::default();
        selection.set_number(2, layers.len());
        let selected = selected_layer(&layers, selection).unwrap();
        assert_eq!(selected.z_mm, 0.10);
        assert_eq!(selected.image.pixels, vec![0, 128]);

        let image = layer_color_image(selected).unwrap();
        assert_eq!(image.resolution(), [2, 1]);
        assert_eq!(
            image.pixels(),
            vec![egui::Color32::from_gray(0), egui::Color32::from_gray(128)]
        );
    }

    #[test]
    fn oversized_layer_is_downscaled_without_losing_cured_pixels() {
        let mut selected = layer(0, 0.05);
        selected.image.width = 2049;
        selected.image.height = 2;
        selected.image.pixels = vec![0; 4098].into();
        selected.image.pixels[2048] = 255;
        selected.image.pixels[4097] = 128;

        let image = layer_color_image(&selected).unwrap();
        assert_eq!(image.resolution(), [2048, 2]);
        assert!(image.pixels().contains(&egui::Color32::from_gray(255)));
        assert!(image.pixels().contains(&egui::Color32::from_gray(128)));
    }

    #[test]
    fn malformed_layer_bitmap_is_not_decoded() {
        let mut selected = layer(255, 0.05);
        selected.image.pixels.pop();
        assert!(layer_color_image(&selected).is_none());
        selected.image.width = 0;
        selected.image.pixels.clear();
        assert!(layer_color_image(&selected).is_none());
    }
}
