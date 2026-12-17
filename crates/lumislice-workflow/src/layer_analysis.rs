use lumislice_core::{LayerImage, PrintJob};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LayerIssueKind {
    Island,
    ResinTrap,
    EmptyLayer,
    BuildAreaEdge,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct LayerIssue {
    pub layer: u32,
    pub kind: LayerIssueKind,
    pub bounds_px: [u32; 4],
    pub center_px: [f32; 2],
    pub area_px: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct LayerIssueReport {
    pub analyzed_layers: u32,
    pub issues: Vec<LayerIssue>,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct LayerAnalysisOptions {
    pub minimum_area_px: u32,
    pub maximum_issues: usize,
}

impl Default for LayerAnalysisOptions {
    fn default() -> Self {
        Self {
            minimum_area_px: 4,
            maximum_issues: 10_000,
        }
    }
}

pub fn analyze_layers(
    job: &PrintJob,
    options: LayerAnalysisOptions,
) -> Result<LayerIssueReport, String> {
    if options.maximum_issues == 0 {
        return Err("The layer issue limit must be greater than zero".into());
    }
    let mut report = LayerIssueReport {
        analyzed_layers: u32::try_from(job.layers.len()).map_err(|_| "Too many layers")?,
        ..LayerIssueReport::default()
    };
    let mut previous: Option<Vec<u8>> = None;
    for (layer_index, layer) in job.layers.iter().enumerate() {
        layer.image.validate().map_err(|error| error.to_string())?;
        if let Some(previous) = &previous {
            if previous.len() != layer.image.pixels.len() {
                return Err("All analyzed layers must have the same resolution".into());
            }
        }
        let pixels = layer.image.pixels.to_vec();
        analyze_layer(
            &layer.image,
            &pixels,
            previous.as_deref(),
            layer_index,
            options,
            &mut report,
        );
        previous = Some(pixels);
        if report.truncated {
            report.analyzed_layers = layer_index as u32 + 1;
            break;
        }
    }
    Ok(report)
}

#[derive(Default)]
struct Component {
    area: u64,
    bounds: [u32; 4],
    sum_x: u64,
    sum_y: u64,
    touches_edge: bool,
    supported: bool,
}

impl Component {
    fn new(width: u32, height: u32) -> Self {
        Self {
            bounds: [width, height, 0, 0],
            ..Self::default()
        }
    }

    fn add(&mut self, x: u32, y: u32, supported: bool) {
        self.area += 1;
        self.sum_x += u64::from(x);
        self.sum_y += u64::from(y);
        self.bounds[0] = self.bounds[0].min(x);
        self.bounds[1] = self.bounds[1].min(y);
        self.bounds[2] = self.bounds[2].max(x);
        self.bounds[3] = self.bounds[3].max(y);
        self.supported |= supported;
    }

    fn issue(&self, layer: usize, kind: LayerIssueKind) -> LayerIssue {
        LayerIssue {
            layer: layer as u32 + 1,
            kind,
            bounds_px: self.bounds,
            center_px: [
                self.sum_x as f32 / self.area.max(1) as f32,
                self.sum_y as f32 / self.area.max(1) as f32,
            ],
            area_px: self.area,
        }
    }
}

fn analyze_layer(
    image: &LayerImage,
    pixels: &[u8],
    previous: Option<&[u8]>,
    layer: usize,
    options: LayerAnalysisOptions,
    report: &mut LayerIssueReport,
) {
    let width = image.width;
    let height = image.height;
    if width == 0 || height == 0 {
        return;
    }
    if !pixels.iter().any(|pixel| *pixel != 0) {
        push_issue(
            report,
            LayerIssue {
                layer: layer as u32 + 1,
                kind: LayerIssueKind::EmptyLayer,
                bounds_px: [0, 0, width - 1, height - 1],
                center_px: [(width - 1) as f32 * 0.5, (height - 1) as f32 * 0.5],
                area_px: 0,
            },
            options,
        );
        return;
    }

    let mut visited = vec![false; pixels.len()];
    let mut edge_reported = false;
    for start in 0..pixels.len() {
        if visited[start] || pixels[start] == 0 {
            continue;
        }
        let mut component = Component::new(width, height);
        let mut queue = VecDeque::from([start]);
        visited[start] = true;
        while let Some(index) = queue.pop_front() {
            let x = index as u32 % width;
            let y = index as u32 / width;
            let supported = previous.is_some_and(|previous| {
                neighborhood(x, y, width, height)
                    .into_iter()
                    .flatten()
                    .any(|neighbor| previous[neighbor] != 0)
            });
            component.add(x, y, supported);
            component.touches_edge |= x == 0 || y == 0 || x + 1 == width || y + 1 == height;
            for neighbor in neighborhood(x, y, width, height).into_iter().flatten() {
                if !visited[neighbor] && pixels[neighbor] != 0 {
                    visited[neighbor] = true;
                    queue.push_back(neighbor);
                }
            }
        }
        if layer > 0 && !component.supported && component.area >= u64::from(options.minimum_area_px)
        {
            push_issue(
                report,
                component.issue(layer, LayerIssueKind::Island),
                options,
            );
        }
        if component.touches_edge && !edge_reported {
            push_issue(
                report,
                component.issue(layer, LayerIssueKind::BuildAreaEdge),
                options,
            );
            edge_reported = true;
        }
    }

    visited.fill(false);
    for start in 0..pixels.len() {
        if visited[start] || pixels[start] != 0 {
            continue;
        }
        let mut component = Component::new(width, height);
        let mut queue = VecDeque::from([start]);
        visited[start] = true;
        while let Some(index) = queue.pop_front() {
            let x = index as u32 % width;
            let y = index as u32 / width;
            component.add(x, y, false);
            component.touches_edge |= x == 0 || y == 0 || x + 1 == width || y + 1 == height;
            for neighbor in neighborhood(x, y, width, height).into_iter().flatten() {
                if !visited[neighbor] && pixels[neighbor] == 0 {
                    visited[neighbor] = true;
                    queue.push_back(neighbor);
                }
            }
        }
        if !component.touches_edge && component.area >= u64::from(options.minimum_area_px) {
            push_issue(
                report,
                component.issue(layer, LayerIssueKind::ResinTrap),
                options,
            );
        }
    }
}

fn neighborhood(x: u32, y: u32, width: u32, height: u32) -> [Option<usize>; 9] {
    let at = |x: u32, y: u32| (y * width + x) as usize;
    let left = x.checked_sub(1);
    let right = (x + 1 < width).then_some(x + 1);
    let up = y.checked_sub(1);
    let down = (y + 1 < height).then_some(y + 1);
    [
        Some(at(x, y)),
        left.map(|x| at(x, y)),
        right.map(|x| at(x, y)),
        up.map(|y| at(x, y)),
        down.map(|y| at(x, y)),
        left.zip(up).map(|(x, y)| at(x, y)),
        right.zip(up).map(|(x, y)| at(x, y)),
        left.zip(down).map(|(x, y)| at(x, y)),
        right.zip(down).map(|(x, y)| at(x, y)),
    ]
}

fn push_issue(report: &mut LayerIssueReport, issue: LayerIssue, options: LayerAnalysisOptions) {
    if report.issues.len() < options.maximum_issues {
        report.issues.push(issue);
    } else {
        report.truncated = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumislice_core::{Layer, LayerParams};

    fn job() -> PrintJob {
        PrintJob {
            machine_name: "Test".into(),
            resolution: (8, 8),
            display_mm: (8.0, 8.0),
            machine_z_mm: 1.0,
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
            layers: (0..4)
                .map(|index| Layer {
                    image: LayerImage::new(8, 8),
                    z_mm: (index + 1) as f32 * 0.05,
                    params: LayerParams::default(),
                })
                .collect(),
        }
    }

    fn options() -> LayerAnalysisOptions {
        LayerAnalysisOptions {
            minimum_area_px: 1,
            maximum_issues: 100,
        }
    }

    #[test]
    fn detects_islands_traps_empty_layers_and_build_area_contact() {
        let mut job = job();
        for y in 2..6 {
            for x in 2..6 {
                job.layers[0].image.pixels[y * 8 + x] = 255;
                job.layers[1].image.pixels[y * 8 + x] = 255;
            }
        }
        job.layers[0].image.pixels[3 * 8 + 3] = 0;
        job.layers[1].image.pixels[7 * 8 + 7] = 255;
        job.layers[3].image.pixels[7] = 255;

        let report = analyze_layers(&job, options()).unwrap();
        assert_eq!(report.analyzed_layers, 4);
        assert!(report.issues.iter().any(|issue| {
            issue.layer == 1 && issue.kind == LayerIssueKind::ResinTrap && issue.area_px == 1
        }));
        assert!(report.issues.iter().any(|issue| {
            issue.layer == 2 && issue.kind == LayerIssueKind::Island && issue.area_px == 1
        }));
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.layer == 3 && issue.kind == LayerIssueKind::EmptyLayer));
        assert!(report
            .issues
            .iter()
            .any(|issue| { issue.layer == 4 && issue.kind == LayerIssueKind::BuildAreaEdge }));
    }

    #[test]
    fn small_components_and_issue_overflow_are_bounded() {
        let mut job = job();
        job.layers.truncate(2);
        job.layers[0].image.pixels[3 * 8 + 3] = 255;
        job.layers[1].image.pixels[3 * 8 + 3] = 255;
        job.layers[1].image.pixels[8 + 1] = 255;
        job.layers[1].image.pixels[6 * 8 + 6] = 255;
        let report = analyze_layers(
            &job,
            LayerAnalysisOptions {
                minimum_area_px: 2,
                maximum_issues: 10,
            },
        )
        .unwrap();
        assert!(report.issues.is_empty());

        let report = analyze_layers(
            &job,
            LayerAnalysisOptions {
                minimum_area_px: 1,
                maximum_issues: 1,
            },
        )
        .unwrap();
        assert_eq!(report.issues.len(), 1);
        assert!(report.truncated);
    }

    #[test]
    fn malformed_or_mixed_resolution_layers_are_rejected() {
        let mut malformed = job();
        malformed.layers[0].image.pixels.pop();
        assert!(analyze_layers(&malformed, options()).is_err());
        let mut mixed = job();
        mixed.layers[1].image = LayerImage::new(4, 4);
        assert!(analyze_layers(&mixed, options()).is_err());
    }
}
