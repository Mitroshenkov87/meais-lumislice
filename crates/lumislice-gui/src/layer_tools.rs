use eframe::egui;
use lumislice_core::{Layer, LayerImage, PrintJob};
use std::collections::VecDeque;

const MAX_UNDO_PER_LAYER: usize = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LayerTool {
    #[default]
    Inspect,
    Pan,
    Brush,
    Erase,
    Fill,
    Line,
    Rectangle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerShape {
    Line,
    Rectangle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StrokeMode {
    Freehand,
    Shape(LayerShape),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReferenceMode {
    #[default]
    Off,
    Parity,
    Difference,
}

#[derive(Clone, Debug)]
pub struct LayerView {
    pub zoom: f32,
    pub pan: egui::Vec2,
    pub magnifier: bool,
    pub tool: LayerTool,
    pub brush_radius: u32,
    pub brush_value: u8,
    pub stroke_replay: bool,
    pub stroke_from: u32,
    pub stroke_to: u32,
    pub reference_mode: ReferenceMode,
}

impl Default for LayerView {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan: egui::Vec2::ZERO,
            magnifier: false,
            tool: LayerTool::Inspect,
            brush_radius: 2,
            brush_value: 255,
            stroke_replay: false,
            stroke_from: 1,
            stroke_to: 1,
            reference_mode: ReferenceMode::Off,
        }
    }
}

impl LayerView {
    pub fn set_zoom_percent(&mut self, percent: f32) {
        self.zoom = (percent / 100.0).clamp(0.1, 16.0);
    }

    pub fn zoom_percent(&self) -> f32 {
        self.zoom * 100.0
    }

    pub fn reset(&mut self) {
        self.zoom = 1.0;
        self.pan = egui::Vec2::ZERO;
    }
}

pub fn image_rect(area: egui::Rect, width: u32, height: u32, view: &LayerView) -> egui::Rect {
    let fit = (area.width() / width.max(1) as f32)
        .min(area.height() / height.max(1) as f32)
        .max(0.0001);
    egui::Rect::from_center_size(
        area.center() + view.pan,
        egui::vec2(width as f32, height as f32) * fit * view.zoom,
    )
}

pub fn pixel_at(
    image: egui::Rect,
    pointer: egui::Pos2,
    width: u32,
    height: u32,
) -> Option<[u32; 2]> {
    if width == 0
        || height == 0
        || pointer.x < image.left()
        || pointer.y < image.top()
        || pointer.x >= image.right()
        || pointer.y >= image.bottom()
    {
        return None;
    }
    let uv = (pointer - image.left_top()) / image.size();
    Some([
        (uv.x * width as f32).floor() as u32,
        (uv.y * height as f32).floor() as u32,
    ])
}

pub fn comparison_color(current: u8, reference: Option<u8>, mode: ReferenceMode) -> egui::Color32 {
    let Some(reference) = reference else {
        return egui::Color32::from_gray(current);
    };
    match mode {
        ReferenceMode::Off => egui::Color32::from_gray(current),
        ReferenceMode::Parity if current == reference => egui::Color32::from_gray(current),
        ReferenceMode::Parity => {
            let gray = u16::from(current.max(reference)) / 2;
            egui::Color32::from_rgb(gray as u8, 160, 255)
        }
        ReferenceMode::Difference if current == reference => egui::Color32::from_gray(current / 5),
        ReferenceMode::Difference => {
            let difference = current.abs_diff(reference);
            if current > reference {
                egui::Color32::from_rgb(255, 255u8.saturating_sub(difference), 0)
            } else {
                egui::Color32::from_rgb(0, 160, 255u8.saturating_sub(difference / 2))
            }
        }
    }
}

pub fn magnifier_image(
    layer: &Layer,
    reference: Option<&Layer>,
    mode: ReferenceMode,
    center: [u32; 2],
    radius: u32,
) -> Option<egui::ColorImage> {
    layer.image.validate().ok()?;
    if layer.image.width == 0 || layer.image.height == 0 {
        return None;
    }
    if reference.is_some_and(|reference| {
        reference.image.width != layer.image.width
            || reference.image.height != layer.image.height
            || reference.image.validate().is_err()
    }) {
        return None;
    }
    let x0 = center[0].saturating_sub(radius).min(layer.image.width - 1);
    let y0 = center[1].saturating_sub(radius).min(layer.image.height - 1);
    let x1 = center[0].saturating_add(radius).min(layer.image.width - 1);
    let y1 = center[1].saturating_add(radius).min(layer.image.height - 1);
    let width = (x1 - x0 + 1) as usize;
    let height = (y1 - y0 + 1) as usize;
    let mut pixels = Vec::with_capacity(width * height);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let index = (y * layer.image.width + x) as usize;
            let reference = reference.and_then(|reference| reference.image.pixels.get(index));
            pixels.push(comparison_color(
                layer.image.pixels.get(index)?,
                reference,
                mode,
            ));
        }
    }
    Some(egui::ColorImage::new([width, height], pixels))
}

#[derive(Debug)]
struct ActiveStroke {
    layer: usize,
    before: LayerImage,
    origin: [u32; 2],
    last: [u32; 2],
    points: Vec<[u32; 2]>,
    radius: u32,
    value: u8,
    mode: StrokeMode,
}

#[derive(Debug)]
struct LayerUndo {
    before: Vec<(usize, LayerImage)>,
}

#[derive(Debug, Default)]
pub struct LayerEditor {
    undo: Vec<LayerUndo>,
    active: Option<ActiveStroke>,
}

impl LayerEditor {
    pub fn is_drawing(&self) -> bool {
        self.active.is_some()
    }

    pub fn can_undo(&self, layer: usize) -> bool {
        self.active.is_none() && self.undo_index(layer).is_some()
    }

    fn undo_index(&self, layer: usize) -> Option<usize> {
        let index = self
            .undo
            .iter()
            .rposition(|action| action.before.iter().any(|(index, _)| *index == layer))?;
        let action = &self.undo[index];
        if action.before.len() > 1
            && self.undo[index + 1..].iter().any(|later| {
                later.before.iter().any(|(later_layer, _)| {
                    action
                        .before
                        .iter()
                        .any(|(action_layer, _)| action_layer == later_layer)
                })
            })
        {
            return None;
        }
        Some(index)
    }

    pub fn begin_stroke(
        &mut self,
        job: &mut PrintJob,
        layer: usize,
        point: [u32; 2],
        radius: u32,
        value: u8,
    ) -> Result<bool, String> {
        self.begin(job, layer, point, radius, value, StrokeMode::Freehand)
    }

    pub fn begin_shape(
        &mut self,
        job: &mut PrintJob,
        layer: usize,
        point: [u32; 2],
        radius: u32,
        value: u8,
        shape: LayerShape,
    ) -> Result<bool, String> {
        self.begin(job, layer, point, radius, value, StrokeMode::Shape(shape))
    }

    fn begin(
        &mut self,
        job: &mut PrintJob,
        layer: usize,
        point: [u32; 2],
        radius: u32,
        value: u8,
        mode: StrokeMode,
    ) -> Result<bool, String> {
        if self.active.is_some() {
            return Err("Finish the current layer stroke before starting another".into());
        }
        let image = &job
            .layers
            .get(layer)
            .ok_or("Layer index is out of bounds")?
            .image;
        image.validate().map_err(|error| error.to_string())?;
        let before = image.clone();
        let changed = stamp(&mut job.layers[layer].image, point, radius, value);
        self.active = Some(ActiveStroke {
            layer,
            before,
            origin: point,
            last: point,
            points: vec![point],
            radius,
            value,
            mode,
        });
        Ok(changed)
    }

    pub fn continue_stroke(&mut self, job: &mut PrintJob, point: [u32; 2]) -> Result<bool, String> {
        let active = self.active.as_ref().ok_or("No layer stroke is active")?;
        let layer = active.layer;
        let last = active.last;
        let radius = active.radius;
        let value = active.value;
        let mode = active.mode;
        if job.layers.len() <= layer {
            return Err("Layer index is out of bounds".into());
        }
        let changed = match mode {
            StrokeMode::Freehand => {
                paint_line(&mut job.layers[layer].image, last, point, radius, value)
            }
            StrokeMode::Shape(_) => false,
        };
        let active = self.active.as_mut().unwrap();
        active.last = point;
        if active.points.last() != Some(&point) {
            active.points.push(point);
        }
        Ok(changed)
    }

    pub fn end_stroke(&mut self, job: &mut PrintJob) -> bool {
        let Some(layer) = self.active.as_ref().map(|active| active.layer) else {
            return false;
        };
        self.end_stroke_range(job, layer, layer).unwrap_or(false)
    }

    pub fn end_stroke_range(
        &mut self,
        job: &mut PrintJob,
        from_layer: usize,
        to_layer: usize,
    ) -> Result<bool, String> {
        let Some(active) = self.active.as_ref() else {
            return Ok(false);
        };
        if from_layer > to_layer
            || to_layer >= job.layers.len()
            || active.layer < from_layer
            || active.layer > to_layer
        {
            return Err("Stroke replay range is out of bounds".into());
        }
        if from_layer != to_layer && active.mode != StrokeMode::Freehand {
            return Err("Only freehand strokes can be replayed across layers".into());
        }
        for layer in &job.layers[from_layer..=to_layer] {
            layer.image.validate().map_err(|error| error.to_string())?;
        }
        let active = self.active.take().unwrap();
        let current = &mut job.layers[active.layer];
        if let StrokeMode::Shape(shape) = active.mode {
            current.image = active.before.clone();
            match shape {
                LayerShape::Line => {
                    paint_line(
                        &mut current.image,
                        active.origin,
                        active.last,
                        active.radius,
                        active.value,
                    );
                }
                LayerShape::Rectangle => {
                    paint_rectangle(
                        &mut current.image,
                        active.origin,
                        active.last,
                        active.radius,
                        active.value,
                    );
                }
            }
        }
        let current_changed = current.image.width == active.before.width
            && current.image.height == active.before.height
            && current.image.pixels != active.before.pixels;
        let mut before_images = Vec::new();
        if current_changed {
            current.image.pixels.compress();
            before_images.push((active.layer, active.before.clone()));
        }
        if active.mode == StrokeMode::Freehand {
            for layer_index in from_layer..=to_layer {
                if layer_index == active.layer {
                    continue;
                }
                let layer = &mut job.layers[layer_index];
                let before = layer.image.clone();
                let mut changed = false;
                if let Some((first, rest)) = active.points.split_first() {
                    changed |= stamp(&mut layer.image, *first, active.radius, active.value);
                    let mut previous = *first;
                    for &point in rest {
                        changed |= paint_line(
                            &mut layer.image,
                            previous,
                            point,
                            active.radius,
                            active.value,
                        );
                        previous = point;
                    }
                }
                if changed {
                    layer.image.pixels.compress();
                    before_images.push((layer_index, before));
                }
            }
        }
        let changed = !before_images.is_empty();
        self.push_undo_action(before_images);
        Ok(changed)
    }

    pub fn fill(
        &mut self,
        job: &mut PrintJob,
        layer: usize,
        point: [u32; 2],
        value: u8,
    ) -> Result<bool, String> {
        if self.active.is_some() {
            return Err("Finish the current layer stroke before filling".into());
        }
        let target = job
            .layers
            .get_mut(layer)
            .ok_or("Layer index is out of bounds")?;
        target.image.validate().map_err(|error| error.to_string())?;
        let before = target.image.clone();
        if !flood_fill(&mut target.image, point, value) {
            return Ok(false);
        }
        target.image.pixels.compress();
        self.push_undo(layer, before);
        Ok(true)
    }

    pub fn replace_range(
        &mut self,
        job: &mut PrintJob,
        from_layer: usize,
        images: &[LayerImage],
    ) -> Result<bool, String> {
        if self.active.is_some() {
            return Err("Finish the current layer stroke before importing pixels".into());
        }
        let to_layer = from_layer
            .checked_add(images.len())
            .ok_or("Layer range overflow")?;
        if images.is_empty() || to_layer > job.layers.len() {
            return Err("Layer import range is out of bounds".into());
        }
        for (offset, image) in images.iter().enumerate() {
            image.validate().map_err(|error| error.to_string())?;
            let target = &job.layers[from_layer + offset].image;
            if image.width != target.width || image.height != target.height {
                return Err("Imported layer resolution does not match the job".into());
            }
        }
        let mut changed = false;
        for (offset, image) in images.iter().enumerate() {
            let layer = from_layer + offset;
            let target = &mut job.layers[layer];
            if target.image.pixels == image.pixels {
                continue;
            }
            self.push_undo(layer, target.image.clone());
            target.image = image.clone();
            target.image.pixels.compress();
            changed = true;
        }
        Ok(changed)
    }

    pub fn undo(&mut self, job: &mut PrintJob, layer: usize) -> bool {
        if self.active.is_some() {
            return false;
        }
        let Some(index) = self.undo_index(layer) else {
            return false;
        };
        if self.undo[index]
            .before
            .iter()
            .any(|(layer, _)| *layer >= job.layers.len())
        {
            return false;
        }
        let action = self.undo.remove(index);
        for (layer, before) in action.before {
            job.layers[layer].image = before;
        }
        true
    }

    fn push_undo(&mut self, layer: usize, before: LayerImage) {
        self.push_undo_action(vec![(layer, before)]);
    }

    fn push_undo_action(&mut self, before: Vec<(usize, LayerImage)>) {
        if before.is_empty() {
            return;
        }
        let layers: Vec<_> = before.iter().map(|(layer, _)| *layer).collect();
        self.undo.push(LayerUndo { before });
        for layer in layers {
            while self
                .undo
                .iter()
                .filter(|action| action.before.iter().any(|(index, _)| *index == layer))
                .count()
                > MAX_UNDO_PER_LAYER
            {
                let oldest = self
                    .undo
                    .iter()
                    .position(|action| action.before.iter().any(|(index, _)| *index == layer))
                    .unwrap();
                self.undo.remove(oldest);
            }
        }
    }
}

fn paint_line(
    image: &mut LayerImage,
    from: [u32; 2],
    to: [u32; 2],
    radius: u32,
    value: u8,
) -> bool {
    let dx = to[0].abs_diff(from[0]);
    let dy = to[1].abs_diff(from[1]);
    let steps = dx.max(dy).max(1);
    let mut changed = false;
    for step in 0..=steps {
        let x = from[0] as i64 + (to[0] as i64 - from[0] as i64) * step as i64 / steps as i64;
        let y = from[1] as i64 + (to[1] as i64 - from[1] as i64) * step as i64 / steps as i64;
        changed |= stamp(image, [x as u32, y as u32], radius, value);
    }
    changed
}

fn paint_rectangle(
    image: &mut LayerImage,
    from: [u32; 2],
    to: [u32; 2],
    radius: u32,
    value: u8,
) -> bool {
    let a = [from[0].min(to[0]), from[1].min(to[1])];
    let b = [from[0].max(to[0]), from[1].max(to[1])];
    let mut changed = false;
    for (from, to) in [
        (a, [b[0], a[1]]),
        ([b[0], a[1]], b),
        (b, [a[0], b[1]]),
        ([a[0], b[1]], a),
    ] {
        changed |= paint_line(image, from, to, radius, value);
    }
    changed
}

fn stamp(image: &mut LayerImage, center: [u32; 2], radius: u32, value: u8) -> bool {
    if center[0] >= image.width || center[1] >= image.height {
        return false;
    }
    let radius = radius as i64;
    let mut changed = false;
    for y in -radius..=radius {
        for x in -radius..=radius {
            if x * x + y * y > radius * radius {
                continue;
            }
            let px = center[0] as i64 + x;
            let py = center[1] as i64 + y;
            if px < 0 || py < 0 || px >= image.width as i64 || py >= image.height as i64 {
                continue;
            }
            let index = py as usize * image.width as usize + px as usize;
            let pixel = &mut image.pixels[index];
            if *pixel != value {
                *pixel = value;
                changed = true;
            }
        }
    }
    changed
}

fn flood_fill(image: &mut LayerImage, start: [u32; 2], value: u8) -> bool {
    if start[0] >= image.width || start[1] >= image.height {
        return false;
    }
    let start_index = start[1] as usize * image.width as usize + start[0] as usize;
    let original = image.pixels[start_index];
    if original == value {
        return false;
    }
    let mut visited = vec![false; image.pixels.len()];
    let mut queue = VecDeque::from([start]);
    visited[start_index] = true;
    while let Some([x, y]) = queue.pop_front() {
        let index = y as usize * image.width as usize + x as usize;
        image.pixels[index] = value;
        for (nx, ny) in [
            (x.wrapping_sub(1), y),
            (x.saturating_add(1), y),
            (x, y.wrapping_sub(1)),
            (x, y.saturating_add(1)),
        ] {
            if nx >= image.width || ny >= image.height {
                continue;
            }
            let index = ny as usize * image.width as usize + nx as usize;
            if !visited[index] && image.pixels[index] == original {
                visited[index] = true;
                queue.push_back([nx, ny]);
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumislice_core::LayerParams;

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
            modified_timestamp_minutes: 1,
            layers: vec![
                Layer {
                    image: LayerImage::new(8, 6),
                    z_mm: 0.05,
                    params: LayerParams::default(),
                },
                Layer {
                    image: LayerImage::new(8, 6),
                    z_mm: 0.1,
                    params: LayerParams::default(),
                },
            ],
        }
    }

    #[test]
    fn numeric_zoom_pan_and_pixel_mapping_use_native_coordinates() {
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200.0, 100.0));
        let mut view = LayerView::default();
        view.set_zoom_percent(200.0);
        view.pan = egui::vec2(10.0, -5.0);
        let image = image_rect(area, 100, 50, &view);
        assert_eq!(image.size(), egui::vec2(400.0, 200.0));
        assert_eq!(image.center(), egui::pos2(110.0, 45.0));
        assert_eq!(pixel_at(image, image.left_top(), 100, 50), Some([0, 0]));
        assert_eq!(pixel_at(image, image.center(), 100, 50), Some([50, 25]));
        assert_eq!(pixel_at(image, image.right_bottom(), 100, 50), None);
    }

    #[test]
    fn brush_erase_fill_and_undo_are_independent_per_layer() {
        let mut job = job();
        let mut editor = LayerEditor::default();
        editor.begin_stroke(&mut job, 0, [1, 1], 0, 255).unwrap();
        editor.continue_stroke(&mut job, [3, 1]).unwrap();
        assert!(editor.end_stroke(&mut job));
        assert_eq!(job.layers[0].image.nonzero(), 3);
        assert_eq!(job.layers[1].image.nonzero(), 0);

        editor.begin_stroke(&mut job, 0, [2, 1], 0, 0).unwrap();
        assert!(editor.end_stroke(&mut job));
        assert_eq!(job.layers[0].image.nonzero(), 2);
        editor.fill(&mut job, 1, [4, 4], 128).unwrap();
        assert_eq!(job.layers[1].image.nonzero(), 48);
        assert!(editor.can_undo(0));
        assert!(editor.can_undo(1));

        assert!(editor.undo(&mut job, 0));
        assert_eq!(job.layers[0].image.nonzero(), 3);
        assert_eq!(job.layers[1].image.nonzero(), 48);
        assert!(editor.undo(&mut job, 0));
        assert_eq!(job.layers[0].image.nonzero(), 0);
        assert!(editor.undo(&mut job, 1));
        assert_eq!(job.layers[1].image.nonzero(), 0);
    }

    #[test]
    fn line_rectangle_and_range_replacement_are_undoable() {
        let mut job = job();
        let mut editor = LayerEditor::default();
        editor
            .begin_shape(&mut job, 0, [1, 1], 0, 200, LayerShape::Line)
            .unwrap();
        editor.continue_stroke(&mut job, [5, 1]).unwrap();
        assert_eq!(job.layers[0].image.nonzero(), 1);
        assert!(editor.end_stroke(&mut job));
        assert_eq!(job.layers[0].image.nonzero(), 5);

        editor
            .begin_shape(&mut job, 1, [1, 1], 0, 255, LayerShape::Rectangle)
            .unwrap();
        editor.continue_stroke(&mut job, [4, 3]).unwrap();
        assert!(editor.end_stroke(&mut job));
        assert_eq!(job.layers[1].image.nonzero(), 10);

        let imported = vec![LayerImage::new(8, 6), LayerImage::new(8, 6)];
        assert!(editor.replace_range(&mut job, 0, &imported).unwrap());
        assert_eq!(job.layers[0].image.nonzero(), 0);
        assert_eq!(job.layers[1].image.nonzero(), 0);
        assert!(editor.undo(&mut job, 0));
        assert_eq!(job.layers[0].image.nonzero(), 5);
        assert!(editor.undo(&mut job, 1));
        assert_eq!(job.layers[1].image.nonzero(), 10);
    }

    #[test]
    fn freehand_replay_covers_an_inclusive_range_and_undoes_atomically() {
        let mut job = job();
        job.layers.push(Layer {
            image: LayerImage::new(8, 6),
            z_mm: 0.15,
            params: LayerParams::default(),
        });
        let mut editor = LayerEditor::default();
        editor.fill(&mut job, 2, [4, 4], 77).unwrap();
        editor.begin_stroke(&mut job, 0, [1, 1], 0, 210).unwrap();
        editor.continue_stroke(&mut job, [3, 1]).unwrap();
        editor.continue_stroke(&mut job, [3, 3]).unwrap();
        assert!(editor.end_stroke_range(&mut job, 0, 1).unwrap());
        assert_eq!(job.layers[0].image.pixels, job.layers[1].image.pixels);
        assert_eq!(job.layers[0].image.nonzero(), 5);
        assert_eq!(job.layers[2].image.nonzero(), 48);

        assert!(editor.can_undo(0));
        assert!(editor.can_undo(1));
        assert!(editor.undo(&mut job, 0));
        assert_eq!(job.layers[0].image.nonzero(), 0);
        assert_eq!(job.layers[1].image.nonzero(), 0);
        assert_eq!(job.layers[2].image.nonzero(), 48);
        assert!(!editor.can_undo(1));
        assert!(editor.undo(&mut job, 2));
        assert_eq!(job.layers[2].image.nonzero(), 0);
    }

    #[test]
    fn fill_changes_only_the_connected_region() {
        let mut job = job();
        job.layers[0].image.pixels[2 * 8 + 2] = 255;
        let mut editor = LayerEditor::default();
        editor.fill(&mut job, 0, [0, 0], 100).unwrap();
        let pixels = job.layers[0].image.pixels.to_vec();
        assert_eq!(pixels[0], 100);
        assert_eq!(pixels[2 * 8 + 2], 255);
        assert_eq!(pixels.iter().filter(|&&pixel| pixel == 100).count(), 47);
    }

    #[test]
    fn edited_job_recalculates_volume_and_exports_with_detected_source_format() {
        let mut job = job();
        job.anti_alias_level = 2;
        let before = lumislice_core::PrintEstimate::from_job(&job);
        let mut editor = LayerEditor::default();
        editor.fill(&mut job, 0, [2, 2], 100).unwrap();
        let after = lumislice_core::PrintEstimate::from_job(&job);
        assert!(after.resin_volume_ml > before.resin_volume_ml);

        let format =
            lumislice_fileformats::output::OutputFormat::for_profile("ctb", Some(4), Some(false));
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("edited.ctb");
        let database = lumislice_core::PrinterDatabase::built_in().unwrap();
        let printer = database.get("elegoo-mars-3-pro").unwrap();
        crate::engine::export_with_options(&job, printer, &path, &format, None).unwrap();
        let decoded = lumislice_fileformats::inspect::read_path(&path).unwrap();
        assert_eq!(decoded.job.layers[0].image.width, 8);
        assert_eq!(decoded.job.layers[0].image.height, 6);
        assert_eq!(decoded.job.layers[0].image.pixels[2 * 8 + 2], 101);
        assert_eq!(decoded.job.layers[1].image.nonzero(), 0);
    }

    #[test]
    fn magnifier_reads_full_resolution_pixels_and_reference_difference() {
        let mut job = job();
        job.layers[0].image.width = 2200;
        job.layers[0].image.height = 3;
        job.layers[0].image.pixels = vec![0; 6600].into();
        job.layers[0].image.pixels[2199] = 17;
        let mut reference = job.layers[0].clone();
        reference.image.pixels[2199] = 200;
        let image = magnifier_image(
            &job.layers[0],
            Some(&reference),
            ReferenceMode::Difference,
            [2199, 0],
            0,
        )
        .unwrap();
        assert_eq!(image.resolution(), [1, 1]);
        assert_eq!(
            image.pixels()[0],
            comparison_color(17, Some(200), ReferenceMode::Difference)
        );
    }
}
