use crate::image_labels::ImageLabelOptions;
use lumislice_mesh_ops::{check_manifold, from_manifold, to_manifold};
use lumislice_slice::{Mesh, Vec3};
use manifold_rust::cross_section::CrossSection;
use manifold_rust::linalg::Vec2;
use manifold_rust::manifold::Manifold;
use serde::{Deserialize, Serialize};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::OutlinePen;
use skrifa::{FontRef, MetadataProvider};

const SURFACE_OVERLAP_MM: f32 = 0.08;
const MAX_LABEL_CHARACTERS: usize = 128;
const CURVE_SEGMENTS: usize = 12;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LabelMode {
    Emboss,
    Engrave,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LabelFace {
    Top,
    Bottom,
    Front,
    Back,
    Left,
    Right,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LabelOptions {
    pub text: String,
    pub height_mm: f32,
    pub depth_mm: f32,
    pub mode: LabelMode,
    pub face: LabelFace,
    pub offset_mm: [f32; 2],
    pub rotation_deg: f32,
    #[serde(default)]
    pub image: Option<ImageLabelOptions>,
}

impl Default for LabelOptions {
    fn default() -> Self {
        Self {
            text: String::new(),
            height_mm: 5.0,
            depth_mm: 0.6,
            mode: LabelMode::Emboss,
            face: LabelFace::Top,
            offset_mm: [0.0; 2],
            rotation_deg: 0.0,
            image: None,
        }
    }
}

impl LabelOptions {
    pub fn validate(&self) -> Result<(), String> {
        if let Some(image) = &self.image {
            image.validate()?;
        } else {
            if self.text.trim().is_empty() {
                return Err("Enter text for the label".into());
            }
            if self.text.chars().count() > MAX_LABEL_CHARACTERS {
                return Err(format!(
                    "Labels are limited to {MAX_LABEL_CHARACTERS} characters"
                ));
            }
            if self.text.chars().any(char::is_control) {
                return Err("Label text must be a single line".into());
            }
            if !self.height_mm.is_finite() || !(0.5..=200.0).contains(&self.height_mm) {
                return Err("Text height must be from 0.5 to 200 mm".into());
            }
        }
        if !self.depth_mm.is_finite() || !(0.05..=20.0).contains(&self.depth_mm) {
            return Err("Label depth must be from 0.05 to 20 mm".into());
        }
        if !self
            .offset_mm
            .iter()
            .chain(std::iter::once(&self.rotation_deg))
            .all(|value| value.is_finite())
        {
            return Err("Label placement values must be finite".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LabelTransform {
    pub origin: Vec3,
    pub horizontal: Vec3,
    pub vertical: Vec3,
    pub normal: Vec3,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ModelLabel {
    pub id: u64,
    #[serde(flatten)]
    pub options: LabelOptions,
    pub transform: LabelTransform,
}

impl ModelLabel {
    pub fn new(id: u64, options: LabelOptions, base_mesh: &Mesh) -> Result<Self, String> {
        if id == 0 {
            return Err("Label IDs must be greater than zero".into());
        }
        options.validate()?;
        let transform = placement_transform(base_mesh.bounds(), &options);
        let label = Self {
            id,
            options,
            transform,
        };
        if label.options.image.is_none() {
            validate_text(&label.options.text, label.options.height_mm)?;
        }
        Ok(label)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.id == 0 {
            return Err("Label IDs must be greater than zero".into());
        }
        self.options.validate()?;
        let Self { transform, .. } = self;
        if transform
            .origin
            .iter()
            .chain(transform.horizontal.iter())
            .chain(transform.vertical.iter())
            .chain(transform.normal.iter())
            .any(|value| !value.is_finite())
        {
            return Err("Label transforms must be finite".into());
        }
        let dot = |a: Vec3, b: Vec3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let length = |a: Vec3| dot(a, a).sqrt();
        if (length(transform.horizontal) - 1.0).abs() > 0.0001
            || (length(transform.vertical) - 1.0).abs() > 0.0001
            || (length(transform.normal) - 1.0).abs() > 0.0001
            || dot(transform.horizontal, transform.vertical).abs() > 0.0001
            || dot(transform.horizontal, transform.normal).abs() > 0.0001
            || dot(transform.vertical, transform.normal).abs() > 0.0001
        {
            return Err("Label transform axes must be orthonormal".into());
        }
        if self.options.image.is_none() {
            validate_text(&self.options.text, self.options.height_mm)?;
        }
        Ok(())
    }

    pub fn display_name(&self) -> &str {
        self.options
            .image
            .as_ref()
            .map_or(&self.options.text, |image| &image.name)
    }
}

pub fn apply_label(mesh: &Mesh, label: &ModelLabel) -> Result<Mesh, String> {
    label.validate()?;
    let depth_with_overlap = label.options.depth_mm + SURFACE_OVERLAP_MM;
    let label_mesh = if let Some(image) = &label.options.image {
        image.mesh(depth_with_overlap)?
    } else {
        text_mesh(
            &label.options.text,
            label.options.height_mm,
            depth_with_overlap,
        )?
    };
    let start = match label.options.mode {
        LabelMode::Emboss => -SURFACE_OVERLAP_MM,
        LabelMode::Engrave => -label.options.depth_mm,
    };
    let label_mesh = place_text(
        label_mesh,
        label.transform,
        start,
        label.options.rotation_deg,
    );
    let original = to_manifold(mesh).map_err(|error| error.to_string())?;
    let tool = to_manifold(&label_mesh).map_err(|error| error.to_string())?;
    if original.intersection(&tool).volume() <= 1.0e-7 {
        return Err("The label does not intersect the selected model face".into());
    }
    let before_volume = original.volume();
    let result = match label.options.mode {
        LabelMode::Emboss => original.union(&tool),
        LabelMode::Engrave => original.difference(&tool),
    };
    check_manifold(&result, "mesh label").map_err(|error| error.to_string())?;
    let volume_change = (result.volume() - before_volume).abs();
    if volume_change <= 1.0e-7 {
        return Err("The label did not change the model; move it onto a solid area".into());
    }
    from_manifold(&result, "mesh label").map_err(|error| error.to_string())
}

pub fn rebuild_labels(base_mesh: &Mesh, labels: &[ModelLabel]) -> Result<Mesh, String> {
    let mut mesh = base_mesh.clone();
    for label in labels {
        mesh = apply_label(&mesh, label)?;
    }
    Ok(mesh)
}

fn placement_transform((lo, hi): (Vec3, Vec3), options: &LabelOptions) -> LabelTransform {
    let center = [
        (lo[0] + hi[0]) * 0.5,
        (lo[1] + hi[1]) * 0.5,
        (lo[2] + hi[2]) * 0.5,
    ];
    let (mut origin, horizontal, vertical, normal) = match options.face {
        LabelFace::Top => (
            [center[0], center[1], hi[2]],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ),
        LabelFace::Bottom => (
            [center[0], center[1], lo[2]],
            [1.0, 0.0, 0.0],
            [0.0, -1.0, 0.0],
            [0.0, 0.0, -1.0],
        ),
        LabelFace::Front => (
            [center[0], lo[1], center[2]],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, -1.0, 0.0],
        ),
        LabelFace::Back => (
            [center[0], hi[1], center[2]],
            [-1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 1.0, 0.0],
        ),
        LabelFace::Left => (
            [lo[0], center[1], center[2]],
            [0.0, -1.0, 0.0],
            [0.0, 0.0, 1.0],
            [-1.0, 0.0, 0.0],
        ),
        LabelFace::Right => (
            [hi[0], center[1], center[2]],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0],
        ),
    };
    for axis in 0..3 {
        origin[axis] +=
            horizontal[axis] * options.offset_mm[0] + vertical[axis] * options.offset_mm[1];
    }
    LabelTransform {
        origin,
        horizontal,
        vertical,
        normal,
    }
}

fn validate_text(text: &str, height_mm: f32) -> Result<(), String> {
    let font = FontRef::new(epaint_default_fonts::UBUNTU_LIGHT)
        .map_err(|error| format!("The built-in label font could not be read: {error}"))?;
    let charmap = font.charmap();
    for character in text.chars() {
        if charmap.map(character).is_none() {
            return Err(format!("The built-in font does not contain '{character}'"));
        }
    }
    if height_mm <= 0.0 {
        return Err("Text height must be positive".into());
    }
    Ok(())
}

fn text_mesh(text: &str, height_mm: f32, thickness_mm: f32) -> Result<Mesh, String> {
    validate_text(text, height_mm)?;
    let font = FontRef::new(epaint_default_fonts::UBUNTU_LIGHT)
        .map_err(|error| format!("The built-in label font could not be read: {error}"))?;
    let size = Size::new(height_mm);
    let location = LocationRef::default();
    let outlines = font.outline_glyphs();
    let metrics = font.glyph_metrics(size, location);
    let charmap = font.charmap();
    let mut polygons = Vec::new();
    let mut advance_mm = 0.0;
    for character in text.chars() {
        let glyph_id = charmap
            .map(character)
            .ok_or_else(|| format!("The built-in font does not contain '{character}'"))?;
        if let Some(glyph) = outlines.get(glyph_id) {
            let mut pen = ContourPen::new(advance_mm);
            glyph
                .draw(size, &mut pen)
                .map_err(|error| format!("Could not draw '{character}': {error}"))?;
            polygons.extend(pen.contours);
        }
        advance_mm += metrics.advance_width(glyph_id).unwrap_or(height_mm * 0.5);
    }
    if polygons.is_empty() {
        return Err("The label does not contain any visible glyphs".into());
    }
    let mut lo = [f32::INFINITY; 2];
    let mut hi = [f32::NEG_INFINITY; 2];
    for point in polygons.iter().flatten() {
        for axis in 0..2 {
            lo[axis] = lo[axis].min(point[axis]);
            hi[axis] = hi[axis].max(point[axis]);
        }
    }
    let center = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5];
    let mut polygons = polygons
        .into_iter()
        .map(|polygon| {
            polygon
                .into_iter()
                .map(|point| {
                    Vec2::new(
                        f64::from(point[0] - center[0]),
                        f64::from(point[1] - center[1]),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let signed_area = polygons
        .iter()
        .map(|polygon| {
            polygon
                .iter()
                .zip(polygon.iter().cycle().skip(1))
                .take(polygon.len())
                .map(|(a, b)| a.x * b.y - b.x * a.y)
                .sum::<f64>()
        })
        .sum::<f64>();
    if signed_area < 0.0 {
        for polygon in &mut polygons {
            polygon.reverse();
        }
    }
    let polygons = CrossSection::new(polygons).to_polygons();
    if polygons.is_empty() {
        return Err("The font outlines produced an empty label".into());
    }
    let solid = Manifold::extrude(
        &polygons,
        f64::from(thickness_mm),
        0,
        0.0,
        Vec2::new(1.0, 1.0),
    );
    from_manifold(&solid, "font outline tessellation").map_err(|error| error.to_string())
}

fn place_text(mesh: Mesh, transform: LabelTransform, start_mm: f32, rotation_deg: f32) -> Mesh {
    let (sin, cos) = rotation_deg.to_radians().sin_cos();
    let point = |point: Vec3| {
        let x = point[0] * cos - point[1] * sin;
        let y = point[0] * sin + point[1] * cos;
        let z = point[2] + start_mm;
        std::array::from_fn(|axis| {
            transform.origin[axis]
                + transform.horizontal[axis] * x
                + transform.vertical[axis] * y
                + transform.normal[axis] * z
        })
    };
    Mesh {
        tris: mesh
            .tris
            .into_iter()
            .map(|triangle| triangle.map(point))
            .collect(),
    }
}

#[derive(Default)]
struct ContourPen {
    contours: Vec<Vec<[f32; 2]>>,
    current: Vec<[f32; 2]>,
    position: [f32; 2],
    start: [f32; 2],
    offset_x: f32,
}

impl ContourPen {
    fn new(offset_x: f32) -> Self {
        Self {
            offset_x,
            ..Self::default()
        }
    }

    fn push(&mut self, point: [f32; 2]) {
        let point = [point[0] + self.offset_x, point[1]];
        if self.current.last().is_none_or(|previous| {
            (previous[0] - point[0]).abs() + (previous[1] - point[1]).abs() > 1.0e-6
        }) {
            self.current.push(point);
        }
        self.position = point;
    }

    fn finish(&mut self) {
        if self.current.len() > 1 && self.current.first() == self.current.last() {
            self.current.pop();
        }
        if self.current.len() >= 3 {
            self.contours.push(std::mem::take(&mut self.current));
        } else {
            self.current.clear();
        }
    }
}

impl OutlinePen for ContourPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.finish();
        self.start = [x + self.offset_x, y];
        self.position = self.start;
        self.push([x, y]);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.push([x, y]);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let start = [self.position[0] - self.offset_x, self.position[1]];
        for step in 1..=CURVE_SEGMENTS {
            let t = step as f32 / CURVE_SEGMENTS as f32;
            let u = 1.0 - t;
            self.push([
                u * u * start[0] + 2.0 * u * t * cx0 + t * t * x,
                u * u * start[1] + 2.0 * u * t * cy0 + t * t * y,
            ]);
        }
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let start = [self.position[0] - self.offset_x, self.position[1]];
        for step in 1..=CURVE_SEGMENTS {
            let t = step as f32 / CURVE_SEGMENTS as f32;
            let u = 1.0 - t;
            self.push([
                u * u * u * start[0]
                    + 3.0 * u * u * t * cx0
                    + 3.0 * u * t * t * cx1
                    + t * t * t * x,
                u * u * u * start[1]
                    + 3.0 * u * u * t * cy0
                    + 3.0 * u * t * t * cy1
                    + t * t * t * y,
            ]);
        }
    }

    fn close(&mut self) {
        self.position = self.start;
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube() -> Mesh {
        let v = [
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [10.0, 10.0, 0.0],
            [0.0, 10.0, 0.0],
            [0.0, 0.0, 10.0],
            [10.0, 0.0, 10.0],
            [10.0, 10.0, 10.0],
            [0.0, 10.0, 10.0],
        ];
        let faces = [
            [0, 3, 2, 1],
            [4, 5, 6, 7],
            [0, 1, 5, 4],
            [1, 2, 6, 5],
            [2, 3, 7, 6],
            [3, 0, 4, 7],
        ];
        Mesh {
            tris: faces
                .iter()
                .flat_map(|face| {
                    [
                        [v[face[0]], v[face[1]], v[face[2]]],
                        [v[face[0]], v[face[2]], v[face[3]]],
                    ]
                })
                .collect(),
        }
    }

    fn options(mode: LabelMode) -> LabelOptions {
        LabelOptions {
            text: "Деталь ЖЯ 01".into(),
            height_mm: 2.0,
            depth_mm: 0.4,
            mode,
            ..LabelOptions::default()
        }
    }

    #[test]
    fn cyrillic_emboss_and_engrave_create_closed_changed_geometry() {
        let base = cube();
        for mode in [LabelMode::Emboss, LabelMode::Engrave] {
            let label = ModelLabel::new(1, options(mode), &base).unwrap();
            let labeled = apply_label(&base, &label).unwrap();
            assert_ne!(labeled.tris, base.tris);
            let report = lumislice_mesh_ops::analyze_mesh(&labeled);
            assert_eq!(report.boundary_edge_count, 0, "{mode:?}");
            assert_eq!(report.non_manifold_edge_count, 0, "{mode:?}");
            if mode == LabelMode::Emboss {
                assert!(labeled.bounds().1[2] > 10.39);
            } else {
                assert_eq!(labeled.bounds(), base.bounds());
            }
        }
    }

    #[test]
    fn every_face_uses_an_outward_right_handed_text_transform() {
        let base = cube();
        for face in [
            LabelFace::Top,
            LabelFace::Bottom,
            LabelFace::Front,
            LabelFace::Back,
            LabelFace::Left,
            LabelFace::Right,
        ] {
            let label = ModelLabel::new(
                1,
                LabelOptions {
                    face,
                    ..options(LabelMode::Emboss)
                },
                &base,
            )
            .unwrap();
            let transform = label.transform;
            let cross = [
                transform.horizontal[1] * transform.vertical[2]
                    - transform.horizontal[2] * transform.vertical[1],
                transform.horizontal[2] * transform.vertical[0]
                    - transform.horizontal[0] * transform.vertical[2],
                transform.horizontal[0] * transform.vertical[1]
                    - transform.horizontal[1] * transform.vertical[0],
            ];
            assert_eq!(cross, transform.normal, "{face:?}");
            apply_label(&base, &label).unwrap();
        }
    }

    #[test]
    fn label_removal_rebuilds_from_the_unlabeled_mesh() {
        let base = cube();
        let first = ModelLabel::new(1, options(LabelMode::Emboss), &base).unwrap();
        let mut second_options = options(LabelMode::Engrave);
        second_options.text = "A".into();
        second_options.offset_mm = [3.0, 0.0];
        let second = ModelLabel::new(2, second_options, &base).unwrap();
        let both = rebuild_labels(&base, &[first.clone(), second.clone()]).unwrap();
        let restored = rebuild_labels(&base, std::slice::from_ref(&second)).unwrap();
        assert_ne!(both.tris, restored.tris);
        assert_eq!(restored.tris, apply_label(&base, &second).unwrap().tris);
    }

    #[test]
    fn image_labels_emboss_and_engrave_on_the_selected_face() {
        let base = cube();
        let image = crate::image_labels::ImageLabelOptions {
            name: "square.svg".into(),
            source: crate::image_labels::ImageLabelSource::Svg(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><path d="M0 0h4v4H0z"/></svg>"#.into(),
            ),
            size_mm: [4.0, 4.0],
            threshold: 128,
            invert: false,
        };
        for mode in [LabelMode::Emboss, LabelMode::Engrave] {
            let label = ModelLabel::new(
                1,
                LabelOptions {
                    text: String::new(),
                    mode,
                    image: Some(image.clone()),
                    ..LabelOptions::default()
                },
                &base,
            )
            .unwrap();
            assert_eq!(label.display_name(), "square.svg");
            let labeled = apply_label(&base, &label).unwrap();
            let report = lumislice_mesh_ops::analyze_mesh(&labeled);
            assert_eq!(report.boundary_edge_count, 0);
            assert_ne!(labeled.tris, base.tris);
        }
    }

    #[test]
    fn invalid_text_and_placement_leave_no_partial_mesh() {
        let base = cube();
        let mut invalid = options(LabelMode::Emboss);
        invalid.text = "Hello 🦀".into();
        assert!(ModelLabel::new(1, invalid, &base).is_err());
        let mut outside = options(LabelMode::Emboss);
        outside.offset_mm = [100.0, 0.0];
        let label = ModelLabel::new(1, outside, &base).unwrap();
        assert!(apply_label(&base, &label).is_err());
        let mut zero = options(LabelMode::Emboss);
        zero.depth_mm = 0.0;
        assert!(ModelLabel::new(1, zero, &base).is_err());
    }
}
