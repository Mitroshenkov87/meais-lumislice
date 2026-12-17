use crate::scene::{ArrangeOptions, ModelId};
use lumislice_mesh_ops::{from_manifold, to_manifold};
use lumislice_slice::Mesh;
use manifold_rust::linalg::Vec3 as ManifoldVec3;
use manifold_rust::manifold::Manifold;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct StackOptions {
    pub arrange: ArrangeOptions,
    pub floor_gap_mm: f32,
    pub spacer_diameter_mm: f32,
    pub max_floors: u32,
}

impl Default for StackOptions {
    fn default() -> Self {
        Self {
            arrange: ArrangeOptions::default(),
            floor_gap_mm: 5.0,
            spacer_diameter_mm: 3.0,
            max_floors: 4,
        }
    }
}

impl StackOptions {
    pub fn validate(self) -> Result<(), String> {
        self.arrange.validate()?;
        if !self.floor_gap_mm.is_finite() || !(1.0..=100.0).contains(&self.floor_gap_mm) {
            return Err("Stack floor gap must be from 1 to 100 mm".into());
        }
        if !self.spacer_diameter_mm.is_finite() || !(0.5..=20.0).contains(&self.spacer_diameter_mm)
        {
            return Err("Stack spacer diameter must be from 0.5 to 20 mm".into());
        }
        if !(2..=16).contains(&self.max_floors) {
            return Err("Stack floor limit must be from 2 to 16".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct StackedModel {
    pub model_id: ModelId,
    pub floor: u32,
    pub bottom_z_mm: f32,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct StackReport {
    pub floor_count: u32,
    pub spacer_count: usize,
    pub models: Vec<StackedModel>,
}

pub(crate) fn spacer_mesh(
    name: &str,
    width_mm: f32,
    depth_mm: f32,
    top_z_mm: f32,
    diameter_mm: f32,
) -> Result<Mesh, String> {
    if !top_z_mm.is_finite() || top_z_mm <= 1.0 {
        return Err("Stack spacer height must be greater than 1 mm".into());
    }
    let radius = diameter_mm * 0.5;
    let plate_thickness = (top_z_mm * 0.1).clamp(0.3, 0.8);
    let spread = (width_mm.min(depth_mm) * 0.22).max(0.0);
    let offsets: Vec<[f32; 2]> = if spread >= diameter_mm * 1.5 {
        vec![
            [-spread, -spread],
            [spread, -spread],
            [spread, spread],
            [-spread, spread],
        ]
    } else {
        vec![[0.0, 0.0]]
    };
    let plate_width = (width_mm * 0.9).max(diameter_mm * 2.0);
    let plate_depth = (depth_mm * 0.9).max(diameter_mm * 2.0);
    let plate = Mesh {
        tris: cuboid(
            [plate_width, plate_depth, plate_thickness],
            [0.0, 0.0, top_z_mm - plate_thickness],
        ),
    };
    let mut solid = to_manifold(&plate).map_err(|error| error.to_string())?;
    for offset in offsets {
        let column = Manifold::cylinder_centered(
            f64::from(top_z_mm - plate_thickness + 0.05),
            f64::from(radius),
            f64::from(radius),
            20,
            true,
        )
        .translate(ManifoldVec3::new(
            f64::from(offset[0]),
            f64::from(offset[1]),
            f64::from((top_z_mm - plate_thickness + 0.05) * 0.5),
        ));
        let base = Manifold::cylinder_centered(
            f64::from(plate_thickness),
            f64::from(radius * 1.5),
            f64::from(radius * 1.5),
            20,
            true,
        )
        .translate(ManifoldVec3::new(
            f64::from(offset[0]),
            f64::from(offset[1]),
            f64::from(plate_thickness * 0.5),
        ));
        solid = solid.union(&column).union(&base);
    }
    let mesh = from_manifold(&solid, "stack spacer union").map_err(|error| error.to_string())?;
    let report = lumislice_mesh_ops::analyze_mesh(&mesh);
    if report.boundary_edge_count != 0 || report.non_manifold_edge_count != 0 {
        return Err(format!("Stack spacer for {name} is not watertight"));
    }
    Ok(mesh)
}

fn cuboid(size: [f32; 3], offset: [f32; 3]) -> Vec<[[f32; 3]; 3]> {
    let lo = [-size[0] * 0.5, -size[1] * 0.5, offset[2]];
    let hi = [size[0] * 0.5, size[1] * 0.5, offset[2] + size[2]];
    let v = [
        [lo[0], lo[1], lo[2]],
        [hi[0], lo[1], lo[2]],
        [hi[0], hi[1], lo[2]],
        [lo[0], hi[1], lo[2]],
        [lo[0], lo[1], hi[2]],
        [hi[0], lo[1], hi[2]],
        [hi[0], hi[1], hi[2]],
        [lo[0], hi[1], hi[2]],
    ];
    [
        [0, 3, 2, 1],
        [4, 5, 6, 7],
        [0, 1, 5, 4],
        [1, 2, 6, 5],
        [2, 3, 7, 6],
        [3, 0, 4, 7],
    ]
    .into_iter()
    .flat_map(|face| {
        [
            [v[face[0]], v[face[1]], v[face[2]]],
            [v[face[0]], v[face[2]], v[face[3]]],
        ]
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spacer_is_plate_anchored_and_watertight() {
        let mesh = spacer_mesh("model", 8.0, 6.0, 12.0, 2.0).unwrap();
        let (lo, hi) = mesh.bounds();
        assert_eq!(lo[2], 0.0);
        assert!(hi[2] >= 12.0);
        let report = lumislice_mesh_ops::analyze_mesh(&mesh);
        assert_eq!(report.boundary_edge_count, 0);
        assert_eq!(report.non_manifold_edge_count, 0);
        assert!(lumislice_mesh_ops::to_manifold(&mesh).is_ok());
    }
}
