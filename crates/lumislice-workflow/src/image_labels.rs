use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use lumislice_mesh_ops::from_manifold;
use lumislice_slice::Mesh;
use manifold_rust::cross_section::CrossSection;
use manifold_rust::linalg::Vec2;
use manifold_rust::manifold::Manifold;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_SVG_BYTES: usize = 1024 * 1024;
const MAX_RASTER_DIMENSION: u32 = 512;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ImageLabelSource {
    Png(#[serde(with = "base64_bytes")] Vec<u8>),
    Svg(String),
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ImageLabelOptions {
    pub name: String,
    pub source: ImageLabelSource,
    pub size_mm: [f32; 2],
    pub threshold: u8,
    pub invert: bool,
}

impl ImageLabelOptions {
    pub fn from_path(
        path: &std::path::Path,
        size_mm: [f32; 2],
        threshold: u8,
        invert: bool,
    ) -> Result<Self, String> {
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .ok_or("Image labels must use a .png or .svg file")?;
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("The image label filename is not valid UTF-8")?
            .to_owned();
        let metadata = std::fs::metadata(path).map_err(|error| error.to_string())?;
        let limit = if extension == "png" {
            MAX_IMAGE_BYTES
        } else if extension == "svg" {
            MAX_SVG_BYTES
        } else {
            return Err("Image labels must use a .png or .svg file".into());
        };
        if metadata.len() == 0 || metadata.len() > limit as u64 {
            return Err(format!(
                "The image label must contain from 1 byte to {limit} bytes"
            ));
        }
        let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
        let source = if extension == "png" {
            ImageLabelSource::Png(bytes)
        } else {
            ImageLabelSource::Svg(
                String::from_utf8(bytes).map_err(|_| "The SVG label is not valid UTF-8")?,
            )
        };
        let options = Self {
            name,
            source,
            size_mm,
            threshold,
            invert,
        };
        options.validate()?;
        Ok(options)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() || self.name.chars().count() > 255 {
            return Err("Image label name must contain from 1 to 255 characters".into());
        }
        if self
            .size_mm
            .iter()
            .any(|value| !value.is_finite() || !(0.1..=500.0).contains(value))
        {
            return Err("Image label width and height must be from 0.1 to 500 mm".into());
        }
        match &self.source {
            ImageLabelSource::Png(bytes) => {
                if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
                    return Err("PNG labels must contain from 1 byte to 8 MiB".into());
                }
            }
            ImageLabelSource::Svg(source) => {
                if source.trim().is_empty() || source.len() > MAX_SVG_BYTES {
                    return Err("SVG labels must contain from 1 byte to 1 MiB".into());
                }
            }
        }
        Ok(())
    }

    pub fn mesh(&self, thickness_mm: f32) -> Result<Mesh, String> {
        self.validate()?;
        if !thickness_mm.is_finite() || thickness_mm <= 0.0 {
            return Err("Image label thickness must be positive".into());
        }
        let mask = self.rasterize()?;
        mask.mesh(self.size_mm, thickness_mm)
    }

    fn rasterize(&self) -> Result<BinaryMask, String> {
        let rgba = match &self.source {
            ImageLabelSource::Png(bytes) => {
                let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
                    .map_err(|error| format!("Could not decode PNG label: {error}"))?
                    .to_rgba8();
                let (width, height) = fit_raster(image.width(), image.height())?;
                if (width, height) != image.dimensions() {
                    image::imageops::resize(
                        &image,
                        width,
                        height,
                        image::imageops::FilterType::Lanczos3,
                    )
                } else {
                    image
                }
            }
            ImageLabelSource::Svg(source) => {
                let options = resvg::usvg::Options::default();
                let tree = resvg::usvg::Tree::from_str(
                    source,
                    &options,
                    &resvg::usvg::Resolvers::default(),
                )
                .map_err(|error| format!("Could not parse SVG label: {error}"))?;
                let size = tree.size();
                let (width, height) = fit_raster(
                    size.width().round().max(1.0) as u32,
                    size.height().round().max(1.0) as u32,
                )?;
                let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)
                    .ok_or("Could not allocate the SVG label raster")?;
                let transform = resvg::tiny_skia::Transform::from_scale(
                    width as f32 / size.width(),
                    height as f32 / size.height(),
                );
                resvg::render(&tree, transform, &mut pixmap.as_mut());
                image::RgbaImage::from_raw(width, height, pixmap.take())
                    .ok_or("Could not read the SVG label raster")?
            }
        };
        let (width, height) = rgba.dimensions();
        let pixels = rgba
            .pixels()
            .map(|pixel| {
                let [red, green, blue, alpha] = pixel.0;
                if alpha == 0 {
                    return false;
                }
                let luminance =
                    (u32::from(red) * 77 + u32::from(green) * 150 + u32::from(blue) * 29 + 128)
                        / 256;
                let dark = luminance < u32::from(self.threshold);
                dark != self.invert
            })
            .collect();
        let mask = BinaryMask {
            width: width as usize,
            height: height as usize,
            pixels,
        };
        if !mask.pixels.iter().any(|pixel| *pixel) {
            return Err("The image threshold produced an empty label".into());
        }
        Ok(mask)
    }
}

fn fit_raster(width: u32, height: u32) -> Result<(u32, u32), String> {
    if width == 0 || height == 0 {
        return Err("Image label dimensions must be nonzero".into());
    }
    let scale = (MAX_RASTER_DIMENSION as f64 / f64::from(width.max(height))).min(1.0);
    Ok((
        (f64::from(width) * scale).round().max(1.0) as u32,
        (f64::from(height) * scale).round().max(1.0) as u32,
    ))
}

struct BinaryMask {
    width: usize,
    height: usize,
    pixels: Vec<bool>,
}

impl BinaryMask {
    fn active(&self, x: isize, y: isize) -> bool {
        x >= 0
            && y >= 0
            && (x as usize) < self.width
            && (y as usize) < self.height
            && self.pixels[y as usize * self.width + x as usize]
    }

    fn mesh(&self, size_mm: [f32; 2], thickness_mm: f32) -> Result<Mesh, String> {
        let mut resolved = self.pixels.clone();
        for row in 0..self.height.saturating_sub(1) {
            for column in 0..self.width.saturating_sub(1) {
                let top_left = self.active(column as isize, row as isize);
                let top_right = self.active(column as isize + 1, row as isize);
                let bottom_left = self.active(column as isize, row as isize + 1);
                let bottom_right = self.active(column as isize + 1, row as isize + 1);
                if (top_left && bottom_right && !top_right && !bottom_left)
                    || (top_right && bottom_left && !top_left && !bottom_right)
                {
                    resolved[row * self.width + column + 1] = true;
                }
            }
        }
        let resolved = Self {
            width: self.width,
            height: self.height,
            pixels: resolved,
        };
        let mut edges: BTreeMap<(i32, i32), Vec<(i32, i32)>> = BTreeMap::new();
        let mut add_edge = |start: (i32, i32), end: (i32, i32)| {
            edges.entry(start).or_default().push(end);
        };
        for row in 0..resolved.height {
            for column in 0..resolved.width {
                if !resolved.active(column as isize, row as isize) {
                    continue;
                }
                let x = column as i32;
                let y = (resolved.height - 1 - row) as i32;
                let corners = [(x, y), (x + 1, y), (x + 1, y + 1), (x, y + 1)];
                let neighbors = [
                    (column as isize, row as isize + 1),
                    (column as isize + 1, row as isize),
                    (column as isize, row as isize - 1),
                    (column as isize - 1, row as isize),
                ];
                for edge in 0..4 {
                    if !resolved.active(neighbors[edge].0, neighbors[edge].1) {
                        add_edge(corners[edge], corners[(edge + 1) % 4]);
                    }
                }
            }
        }
        let mut polygons = Vec::new();
        while let Some((&start, _)) = edges.iter().find(|(_, ends)| !ends.is_empty()) {
            let mut current = start;
            let mut polygon = vec![start];
            let mut previous_direction = None;
            loop {
                let next = {
                    let ends = edges.get_mut(&current).ok_or("Broken image boundary")?;
                    if ends.is_empty() {
                        return Err("Broken image boundary".into());
                    }
                    let choice = previous_direction.map_or(0, |direction: i32| {
                        (0..ends.len())
                            .min_by_key(|index| {
                                let delta = ends[*index].0 - current.0;
                                let delta_y = ends[*index].1 - current.1;
                                let next_direction = match (delta, delta_y) {
                                    (1, 0) => 0,
                                    (0, 1) => 1,
                                    (-1, 0) => 2,
                                    (0, -1) => 3,
                                    _ => 0,
                                };
                                (next_direction - direction).rem_euclid(4)
                            })
                            .unwrap()
                    });
                    ends.swap_remove(choice)
                };
                let direction = match (next.0 - current.0, next.1 - current.1) {
                    (1, 0) => 0,
                    (0, 1) => 1,
                    (-1, 0) => 2,
                    (0, -1) => 3,
                    _ => return Err("Invalid image boundary segment".into()),
                };
                current = next;
                if current == start {
                    break;
                }
                if polygon.len() > resolved.pixels.len() * 4 + 4 {
                    return Err("Image boundary tracing did not converge".into());
                }
                polygon.push(current);
                previous_direction = Some(direction);
            }
            let mut simplified = Vec::with_capacity(polygon.len());
            for (index, point) in polygon.iter().enumerate() {
                let previous = polygon[(index + polygon.len() - 1) % polygon.len()];
                let next = polygon[(index + 1) % polygon.len()];
                let first = (point.0 - previous.0, point.1 - previous.1);
                let second = (next.0 - point.0, next.1 - point.1);
                if first.0 * second.1 != first.1 * second.0 {
                    simplified.push(*point);
                }
            }
            if simplified.len() >= 3 {
                polygons.push(simplified);
            }
        }
        if polygons.is_empty() {
            return Err("The image contains no closed label contours".into());
        }
        let scale = [
            f64::from(size_mm[0]) / resolved.width as f64,
            f64::from(size_mm[1]) / resolved.height as f64,
        ];
        let polygons: Vec<Vec<Vec2>> = polygons
            .into_iter()
            .map(|polygon| {
                polygon
                    .into_iter()
                    .map(|point| {
                        Vec2::new(
                            (f64::from(point.0) - resolved.width as f64 * 0.5) * scale[0],
                            (f64::from(point.1) - resolved.height as f64 * 0.5) * scale[1],
                        )
                    })
                    .collect()
            })
            .collect();
        let polygons = CrossSection::new(polygons).to_polygons();
        if polygons.is_empty() {
            return Err("The image contours produced an empty label".into());
        }
        let solid = Manifold::extrude(
            &polygons,
            f64::from(thickness_mm),
            0,
            0.0,
            Vec2::new(1.0, 1.0),
        );
        from_manifold(&solid, "image label tessellation").map_err(|error| error.to_string())
    }
}

mod base64_bytes {
    use super::*;

    pub fn serialize<S>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&BASE64.encode(bytes))
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Vec<u8>, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let encoded = String::deserialize(deserializer)?;
        BASE64.decode(encoded).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checker_source() -> ImageLabelOptions {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4" viewBox="0 0 4 4"><path fill="#fff" d="M0 0h4v4H0z"/><path fill="#000" d="M0 0h2v2H0zM2 2h2v2H2z"/></svg>"##;
        ImageLabelOptions {
            name: "checker.svg".into(),
            source: ImageLabelSource::Svg(svg.into()),
            size_mm: [4.0, 4.0],
            threshold: 128,
            invert: false,
        }
    }

    #[test]
    fn svg_and_png_masks_create_closed_geometry() {
        let svg = checker_source();
        let mesh = svg.mesh(0.5).unwrap();
        assert!(lumislice_mesh_ops::to_manifold(&mesh).is_ok());
        let png = image::RgbaImage::from_fn(4, 4, |x, y| {
            if (x + y) % 2 == 0 {
                image::Rgba([0, 0, 0, 255])
            } else {
                image::Rgba([255, 255, 255, 255])
            }
        });
        let mut bytes = std::io::Cursor::new(Vec::new());
        png.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let options = ImageLabelOptions {
            name: "checker.png".into(),
            source: ImageLabelSource::Png(bytes.into_inner()),
            ..svg
        };
        assert!(lumislice_mesh_ops::to_manifold(&options.mesh(0.5).unwrap()).is_ok());
    }

    #[test]
    fn inversion_and_invalid_images_are_validated() {
        let source = checker_source();
        let inverted = ImageLabelOptions {
            invert: true,
            ..source.clone()
        };
        assert_ne!(
            source.mesh(0.5).unwrap().tris,
            inverted.mesh(0.5).unwrap().tris
        );
        let empty = ImageLabelOptions {
            threshold: 0,
            ..source
        };
        assert!(empty.mesh(0.5).is_err());
    }
}
