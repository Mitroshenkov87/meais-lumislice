use crate::scene::ModelId;
use lumislice_slice::{Mesh, Tri};
use lumislice_supports::{detect_islands, detect_overhangs, ContactPoint};
use std::collections::{BTreeMap, HashMap};

pub type HighlightMap = BTreeMap<ModelId, Vec<FaceHighlight>>;

#[derive(Clone, Debug)]
pub struct ThicknessHeatMap {
    pub model_id: ModelId,
    pub threshold_mm: f32,
    pub maximum_mm: f32,
    pub face_thickness_mm: Vec<Option<[f32; 3]>>,
}

impl ThicknessHeatMap {
    pub fn new(
        model_id: ModelId,
        report: &lumislice_mesh_ops::ThicknessReport,
        threshold_mm: f32,
    ) -> Self {
        let maximum_mm = report
            .p95_mm
            .unwrap_or(threshold_mm * 2.0)
            .max(threshold_mm * 2.0)
            .max(threshold_mm + 0.001);
        Self {
            model_id,
            threshold_mm,
            maximum_mm,
            face_thickness_mm: report.face_thickness_mm.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FaceHighlight {
    #[default]
    None,
    Overhang,
    Island,
    Suction,
}

pub fn highlight_faces(
    mesh: &Mesh,
    overhang_angle_degrees: f32,
    layer_height_mm: f32,
) -> Vec<FaceHighlight> {
    let mut highlights = vec![FaceHighlight::None; mesh.tris.len()];
    let centroid_indices = centroid_indices(&mesh.tris);
    for contact in detect_overhangs(mesh, overhang_angle_degrees) {
        for index in contact_indices(&centroid_indices, &contact) {
            highlights[*index] = FaceHighlight::Overhang;
        }
    }

    let islands = detect_islands(mesh, layer_height_mm);
    if !islands.is_empty() {
        let vertex_indices = vertex_indices(&mesh.tris);
        // Components are disjoint, so one visited set serves every island.
        let mut visited = vec![false; mesh.tris.len()];
        for contact in islands {
            if let Some(start) = contact_indices(&centroid_indices, &contact).first() {
                mark_connected_component(
                    &mesh.tris,
                    &vertex_indices,
                    *start,
                    &mut visited,
                    &mut highlights,
                );
            }
        }
    }
    let cavities = lumislice_mesh_ops::analyze_suction(mesh).sealed_cavities;
    if !cavities.is_empty() {
        for highlight in &mut highlights {
            if *highlight == FaceHighlight::None {
                *highlight = FaceHighlight::Suction;
            }
        }
    }
    for cavity in cavities {
        for index in cavity.triangle_indices {
            if let Some(highlight) = highlights.get_mut(index) {
                *highlight = FaceHighlight::Suction;
            }
        }
    }
    highlights
}

fn centroid_indices(triangles: &[Tri]) -> HashMap<[u32; 3], Vec<usize>> {
    let mut indices: HashMap<[u32; 3], Vec<usize>> = HashMap::new();
    for (index, triangle) in triangles.iter().enumerate() {
        indices
            .entry(position_key(centroid(triangle)))
            .or_default()
            .push(index);
    }
    indices
}

fn contact_indices<'a>(
    centroid_indices: &'a HashMap<[u32; 3], Vec<usize>>,
    contact: &ContactPoint,
) -> &'a [usize] {
    centroid_indices
        .get(&position_key(contact.position))
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn vertex_indices(triangles: &[Tri]) -> HashMap<[u32; 3], Vec<usize>> {
    let mut indices: HashMap<[u32; 3], Vec<usize>> = HashMap::new();
    for (index, triangle) in triangles.iter().enumerate() {
        for vertex in triangle {
            indices
                .entry(position_key(*vertex))
                .or_default()
                .push(index);
        }
    }
    indices
}

fn mark_connected_component(
    triangles: &[Tri],
    vertex_indices: &HashMap<[u32; 3], Vec<usize>>,
    start: usize,
    visited: &mut [bool],
    highlights: &mut [FaceHighlight],
) {
    let mut stack = vec![start];
    while let Some(index) = stack.pop() {
        if visited[index] {
            continue;
        }
        visited[index] = true;
        highlights[index] = FaceHighlight::Island;
        for vertex in triangles[index] {
            if let Some(neighbors) = vertex_indices.get(&position_key(vertex)) {
                stack.extend(neighbors.iter().copied().filter(|index| !visited[*index]));
            }
        }
    }
}

fn centroid(triangle: &Tri) -> [f32; 3] {
    [
        (triangle[0][0] + triangle[1][0] + triangle[2][0]) / 3.0,
        (triangle[0][1] + triangle[1][1] + triangle[2][1]) / 3.0,
        (triangle[0][2] + triangle[1][2] + triangle[2][2]) / 3.0,
    ]
}

fn position_key(position: [f32; 3]) -> [u32; 3] {
    position.map(f32::to_bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(size: f32, z: f32) -> Mesh {
        let a = [0.0, 0.0, z];
        let b = [size, 0.0, z];
        let c = [size, size, z];
        let d = [0.0, size, z];
        let e = [0.0, 0.0, z + size];
        let f = [size, 0.0, z + size];
        let g = [size, size, z + size];
        let h = [0.0, size, z + size];
        Mesh {
            tris: vec![
                [a, c, b],
                [a, d, c],
                [e, f, g],
                [e, g, h],
                [a, b, f],
                [a, f, e],
                [b, c, g],
                [b, g, f],
                [c, d, h],
                [c, h, g],
                [d, a, e],
                [d, e, h],
            ],
        }
    }

    #[test]
    fn overhanging_faces_are_marked_without_marking_upward_faces() {
        let mesh = Mesh {
            tris: vec![
                [[0.0, 0.0, 2.5], [0.0, 2.0, 2.0], [2.0, 0.0, 2.0]],
                [[0.0, 0.0, 2.0], [2.0, 0.0, 2.0], [0.0, 2.0, 2.0]],
            ],
        };
        let highlights = highlight_faces(&mesh, 45.0, 0.05);
        assert_eq!(highlights[0], FaceHighlight::Overhang);
        assert_eq!(highlights[1], FaceHighlight::None);
        assert_eq!(highlights.len(), mesh.tris.len());
    }

    #[test]
    fn island_highlight_covers_its_entire_connected_component() {
        let mut mesh = cube(4.0, 0.0);
        mesh.tris.extend(cube(1.0, 6.0).tris);
        let highlights = highlight_faces(&mesh, 45.0, 0.05);
        assert!(highlights[..12]
            .iter()
            .all(|highlight| *highlight == FaceHighlight::None));
        assert!(highlights[12..]
            .iter()
            .all(|highlight| *highlight == FaceHighlight::Island));
    }

    #[test]
    fn sealed_cavity_is_marked_for_suction_analysis() {
        let shell = lumislice_mesh_ops::hollow(&cube(10.0, 0.0), 2.0).unwrap();
        let highlights = highlight_faces(&shell, 45.0, 0.05);
        assert!(highlights
            .iter()
            .any(|highlight| *highlight == FaceHighlight::Suction));
        assert!(highlight_faces(&cube(10.0, 0.0), 45.0, 0.05)
            .iter()
            .all(|highlight| *highlight != FaceHighlight::Suction));
    }

    #[test]
    fn invalid_detection_parameters_leave_faces_unmarked() {
        let mesh = cube(4.0, 0.0);
        assert!(highlight_faces(&mesh, f32::NAN, 0.05)
            .iter()
            .all(|highlight| *highlight == FaceHighlight::None));
        assert!(highlight_faces(&mesh, 45.0, 0.0)
            .iter()
            .all(|highlight| *highlight == FaceHighlight::None));
    }
}
