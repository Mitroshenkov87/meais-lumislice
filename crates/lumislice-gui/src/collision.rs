use crate::scene::{ModelId, SceneModel};
use lumislice_slice::{Mesh, Tri};
use std::collections::{BTreeMap, BTreeSet};

pub type CollisionHighlightMap = BTreeMap<ModelId, Vec<bool>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollisionKind {
    Surface,
    Containment,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollisionPair {
    pub first: ModelId,
    pub second: ModelId,
    pub kind: CollisionKind,
    pub triangle_pairs: usize,
    pub contained: Option<ModelId>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CollisionReport {
    pub pairs: Vec<CollisionPair>,
    pub highlights: CollisionHighlightMap,
}

pub fn detect_collisions(models: &[SceneModel]) -> CollisionReport {
    let meshes: Vec<_> = models
        .iter()
        .map(|model| AcceleratedMesh::new(model.world_mesh()))
        .collect();
    let mut report = CollisionReport::default();
    for first in 0..models.len() {
        for second in first + 1..models.len() {
            if !meshes[first].bounds().overlaps(meshes[second].bounds()) {
                continue;
            }
            let triangle_pairs = meshes[first].intersections(&meshes[second]);
            let mut highlights = (BTreeSet::new(), BTreeSet::new());
            for (a, b) in &triangle_pairs {
                highlights.0.insert(*a);
                highlights.1.insert(*b);
            }
            let (kind, contained) = if triangle_pairs.is_empty() {
                let first_inside =
                    meshes[second].contains_representative_point(&meshes[first].mesh);
                let second_inside =
                    meshes[first].contains_representative_point(&meshes[second].mesh);
                if first_inside {
                    highlights.0.extend(0..meshes[first].mesh.tris.len());
                    highlights.1.extend(0..meshes[second].mesh.tris.len());
                    (CollisionKind::Containment, Some(models[first].id))
                } else if second_inside {
                    highlights.0.extend(0..meshes[first].mesh.tris.len());
                    highlights.1.extend(0..meshes[second].mesh.tris.len());
                    (CollisionKind::Containment, Some(models[second].id))
                } else {
                    continue;
                }
            } else {
                (CollisionKind::Surface, None)
            };
            report.pairs.push(CollisionPair {
                first: models[first].id,
                second: models[second].id,
                kind,
                triangle_pairs: triangle_pairs.len(),
                contained,
            });
            for (model, mesh, indices) in [
                (models[first].id, &meshes[first], highlights.0),
                (models[second].id, &meshes[second], highlights.1),
            ] {
                let faces = report
                    .highlights
                    .entry(model)
                    .or_insert_with(|| vec![false; mesh.mesh.tris.len()]);
                for index in indices {
                    faces[index] = true;
                }
            }
        }
    }
    report
}

#[derive(Clone, Copy, Debug)]
struct Bounds {
    min: [f32; 3],
    max: [f32; 3],
}

impl Bounds {
    fn empty() -> Self {
        Self {
            min: [f32::INFINITY; 3],
            max: [f32::NEG_INFINITY; 3],
        }
    }

    fn from_triangle(triangle: &Tri) -> Self {
        let mut bounds = Self::empty();
        for point in triangle {
            bounds.include(*point);
        }
        bounds
    }

    fn include(&mut self, point: [f32; 3]) {
        for axis in 0..3 {
            self.min[axis] = self.min[axis].min(point[axis]);
            self.max[axis] = self.max[axis].max(point[axis]);
        }
    }

    fn union(self, other: Self) -> Self {
        Self {
            min: std::array::from_fn(|axis| self.min[axis].min(other.min[axis])),
            max: std::array::from_fn(|axis| self.max[axis].max(other.max[axis])),
        }
    }

    fn overlaps(self, other: Self) -> bool {
        (0..3).all(|axis| self.min[axis] <= other.max[axis] && other.min[axis] <= self.max[axis])
    }
}

#[derive(Debug)]
struct Node {
    bounds: Bounds,
    children: Option<(usize, usize)>,
    faces: Vec<usize>,
}

struct AcceleratedMesh {
    mesh: Mesh,
    triangle_bounds: Vec<Bounds>,
    nodes: Vec<Node>,
    closed: bool,
}

impl AcceleratedMesh {
    fn new(mesh: Mesh) -> Self {
        let triangle_bounds: Vec<_> = mesh.tris.iter().map(Bounds::from_triangle).collect();
        let closed = is_closed(&mesh);
        let mut accelerated = Self {
            mesh,
            triangle_bounds,
            nodes: Vec::new(),
            closed,
        };
        if !accelerated.mesh.tris.is_empty() {
            let faces = (0..accelerated.mesh.tris.len()).collect();
            accelerated.build_node(faces);
        }
        accelerated
    }

    fn bounds(&self) -> Bounds {
        self.nodes
            .first()
            .map_or_else(Bounds::empty, |node| node.bounds)
    }

    fn build_node(&mut self, mut faces: Vec<usize>) -> usize {
        let bounds = faces
            .iter()
            .map(|index| self.triangle_bounds[*index])
            .reduce(Bounds::union)
            .unwrap_or_else(Bounds::empty);
        let index = self.nodes.len();
        self.nodes.push(Node {
            bounds,
            children: None,
            faces: Vec::new(),
        });
        if faces.len() <= 12 {
            self.nodes[index].faces = faces;
            return index;
        }
        let extent: [f32; 3] = std::array::from_fn(|axis| bounds.max[axis] - bounds.min[axis]);
        let axis = (0..3)
            .max_by(|first, second| extent[*first].total_cmp(&extent[*second]))
            .unwrap_or(0);
        faces.sort_by(|first, second| {
            let center = |index: usize| {
                self.mesh.tris[index]
                    .iter()
                    .map(|point| point[axis])
                    .sum::<f32>()
            };
            center(*first).total_cmp(&center(*second))
        });
        let right = faces.split_off(faces.len() / 2);
        let left = self.build_node(faces);
        let right = self.build_node(right);
        self.nodes[index].children = Some((left, right));
        index
    }

    fn intersections(&self, other: &Self) -> Vec<(usize, usize)> {
        if self.nodes.is_empty() || other.nodes.is_empty() {
            return Vec::new();
        }
        let mut output = Vec::new();
        let mut stack = vec![(0, 0)];
        while let Some((a_index, b_index)) = stack.pop() {
            let a = &self.nodes[a_index];
            let b = &other.nodes[b_index];
            if !a.bounds.overlaps(b.bounds) {
                continue;
            }
            match (a.children, b.children) {
                (Some((a_left, a_right)), Some((b_left, b_right))) => {
                    stack.extend([
                        (a_left, b_left),
                        (a_left, b_right),
                        (a_right, b_left),
                        (a_right, b_right),
                    ]);
                }
                (Some((left, right)), None) => {
                    stack.extend([(left, b_index), (right, b_index)]);
                }
                (None, Some((left, right))) => {
                    stack.extend([(a_index, left), (a_index, right)]);
                }
                (None, None) => {
                    for &a_face in &a.faces {
                        for &b_face in &b.faces {
                            if self.triangle_bounds[a_face].overlaps(other.triangle_bounds[b_face])
                                && triangles_intersect(
                                    self.mesh.tris[a_face],
                                    other.mesh.tris[b_face],
                                )
                            {
                                output.push((a_face, b_face));
                            }
                        }
                    }
                }
            }
        }
        output
    }

    fn contains_representative_point(&self, other: &Mesh) -> bool {
        self.closed
            && other
                .tris
                .first()
                .is_some_and(|triangle| self.contains_point(triangle[0]))
    }

    fn contains_point(&self, point: [f32; 3]) -> bool {
        let direction = normalize([1.0, 0.371_390_7, 0.173_205_1]);
        let mut distances = Vec::new();
        for triangle in &self.mesh.tris {
            if let Some(distance) = ray_triangle(point, direction, *triangle) {
                if distance > 1.0e-6 {
                    distances.push(distance);
                }
            }
        }
        distances.sort_by(f64::total_cmp);
        distances.dedup_by(|left, right| (*left - *right).abs() <= 1.0e-7 * left.abs().max(1.0));
        distances.len() % 2 == 1
    }
}

fn is_closed(mesh: &Mesh) -> bool {
    let mut edges = BTreeMap::<([u32; 3], [u32; 3]), usize>::new();
    for triangle in &mesh.tris {
        let keys = triangle.map(|point| point.map(f32::to_bits));
        for corner in 0..3 {
            let a = keys[corner];
            let b = keys[(corner + 1) % 3];
            let edge = if a <= b { (a, b) } else { (b, a) };
            *edges.entry(edge).or_default() += 1;
        }
    }
    !edges.is_empty() && edges.values().all(|count| *count == 2)
}

fn triangles_intersect(a: Tri, b: Tri) -> bool {
    let normal_a = cross(sub(a[1], a[0]), sub(a[2], a[0]));
    let normal_b = cross(sub(b[1], b[0]), sub(b[2], b[0]));
    let parallel = cross(normal_a, normal_b);
    let scale = length(normal_a) * length(normal_b);
    if scale <= 1.0e-20 {
        return false;
    }
    if length(parallel) <= scale * 1.0e-7 {
        let distance = dot(normal_a, sub(b[0], a[0])).abs() / length(normal_a).max(1.0e-20);
        return distance <= 1.0e-5 && coplanar_triangles_intersect(a, b, normal_a);
    }
    (0..3).any(|edge| {
        segment_triangle(a[edge], a[(edge + 1) % 3], b)
            || segment_triangle(b[edge], b[(edge + 1) % 3], a)
    })
}

fn segment_triangle(start: [f32; 3], end: [f32; 3], triangle: Tri) -> bool {
    let direction = std::array::from_fn(|axis| end[axis] - start[axis]);
    ray_triangle(start, direction, triangle)
        .is_some_and(|distance| (-1.0e-7..=1.000_000_1).contains(&distance))
}

fn coplanar_triangles_intersect(a: Tri, b: Tri, normal: [f64; 3]) -> bool {
    let drop = (0..3)
        .max_by(|first, second| normal[*first].abs().total_cmp(&normal[*second].abs()))
        .unwrap_or(2);
    let axes: Vec<_> = (0..3).filter(|axis| *axis != drop).collect();
    let project = |point: [f32; 3]| {
        let point = point.map(f64::from);
        [point[axes[0]], point[axes[1]]]
    };
    let a = a.map(project);
    let b = b.map(project);
    for first in 0..3 {
        for second in 0..3 {
            if segments_intersect(a[first], a[(first + 1) % 3], b[second], b[(second + 1) % 3]) {
                return true;
            }
        }
    }
    point_in_triangle(a[0], b) || point_in_triangle(b[0], a)
}

fn segments_intersect(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let ab_c = orient2(a, b, c);
    let ab_d = orient2(a, b, d);
    let cd_a = orient2(c, d, a);
    let cd_b = orient2(c, d, b);
    if ab_c * ab_d < -1.0e-12 && cd_a * cd_b < -1.0e-12 {
        return true;
    }
    (ab_c.abs() <= 1.0e-9 && on_segment(a, b, c))
        || (ab_d.abs() <= 1.0e-9 && on_segment(a, b, d))
        || (cd_a.abs() <= 1.0e-9 && on_segment(c, d, a))
        || (cd_b.abs() <= 1.0e-9 && on_segment(c, d, b))
}

fn on_segment(a: [f64; 2], b: [f64; 2], point: [f64; 2]) -> bool {
    (0..2).all(|axis| {
        point[axis] >= a[axis].min(b[axis]) - 1.0e-9 && point[axis] <= a[axis].max(b[axis]) + 1.0e-9
    })
}

fn point_in_triangle(point: [f64; 2], triangle: [[f64; 2]; 3]) -> bool {
    let values = [
        orient2(triangle[0], triangle[1], point),
        orient2(triangle[1], triangle[2], point),
        orient2(triangle[2], triangle[0], point),
    ];
    values.iter().all(|value| *value >= -1.0e-9) || values.iter().all(|value| *value <= 1.0e-9)
}

fn orient2(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn ray_triangle(origin: [f32; 3], direction: [f32; 3], triangle: Tri) -> Option<f64> {
    let origin = origin.map(f64::from);
    let direction = direction.map(f64::from);
    let triangle = triangle.map(|point| point.map(f64::from));
    let edge_a = sub64(triangle[1], triangle[0]);
    let edge_b = sub64(triangle[2], triangle[0]);
    let p = cross64(direction, edge_b);
    let determinant = dot64(edge_a, p);
    if determinant.abs() <= 1.0e-12 {
        return None;
    }
    let inverse = 1.0 / determinant;
    let t = sub64(origin, triangle[0]);
    let u = dot64(t, p) * inverse;
    if !(-1.0e-9..=1.000_000_001).contains(&u) {
        return None;
    }
    let q = cross64(t, edge_a);
    let v = dot64(direction, q) * inverse;
    if v < -1.0e-9 || u + v > 1.000_000_001 {
        return None;
    }
    let distance = dot64(edge_b, q) * inverse;
    (distance >= 0.0).then_some(distance)
}

fn normalize(value: [f32; 3]) -> [f32; 3] {
    let length = value.iter().map(|value| value * value).sum::<f32>().sqrt();
    value.map(|component| component / length)
}

fn length(value: [f64; 3]) -> f64 {
    dot64(value, value).sqrt()
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f64; 3] {
    std::array::from_fn(|axis| f64::from(a[axis] - b[axis]))
}

fn sub64(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|axis| a[axis] - b[axis])
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    cross64(a, b)
}

fn cross64(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    dot64(a, b)
}

fn dot64(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Scene;
    use std::sync::Arc;

    fn cube(size: f32) -> Mesh {
        let a = [0.0, 0.0, 0.0];
        let b = [size, 0.0, 0.0];
        let c = [size, size, 0.0];
        let d = [0.0, size, 0.0];
        let e = [0.0, 0.0, size];
        let f = [size, 0.0, size];
        let g = [size, size, size];
        let h = [0.0, size, size];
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

    fn scene_with_two_cubes() -> (Scene, ModelId, ModelId) {
        let mut scene = Scene::default();
        let first = scene.add_model("First".into(), None, Arc::new(cube(10.0)), [100.0, 100.0]);
        let second = scene.add_model("Second".into(), None, Arc::new(cube(10.0)), [100.0, 100.0]);
        (scene, first, second)
    }

    #[test]
    fn surface_intersections_report_faces_and_ignore_separated_models() {
        let (mut scene, first, second) = scene_with_two_cubes();
        let mut transform = scene.model(second).unwrap().transform;
        transform.position[0] += 30.0;
        scene.set_transform(second, transform).unwrap();
        assert!(detect_collisions(scene.models()).pairs.is_empty());

        transform.position[0] -= 25.0;
        scene.set_transform(second, transform).unwrap();
        let report = detect_collisions(scene.models());
        assert_eq!(report.pairs.len(), 1);
        assert_eq!(report.pairs[0].first, first);
        assert_eq!(report.pairs[0].second, second);
        assert_eq!(report.pairs[0].kind, CollisionKind::Surface);
        assert!(report.pairs[0].triangle_pairs > 0);
        assert!(report.highlights[&first].iter().any(|face| *face));
        assert!(report.highlights[&second].iter().any(|face| *face));
        assert!(report.highlights[&first].iter().any(|face| !*face));
    }

    #[test]
    fn touching_model_surfaces_are_reported_as_intersections() {
        let (mut scene, _, second) = scene_with_two_cubes();
        let mut transform = scene.model(second).unwrap().transform;
        transform.position[0] += 10.0;
        scene.set_transform(second, transform).unwrap();
        let report = detect_collisions(scene.models());
        assert_eq!(report.pairs.len(), 1);
        assert_eq!(report.pairs[0].kind, CollisionKind::Surface);
        assert!(report.pairs[0].triangle_pairs > 0);
    }

    #[test]
    fn containment_is_detected_without_surface_crossings() {
        let (mut scene, first, second) = scene_with_two_cubes();
        let mut outer = scene.model(first).unwrap().transform;
        outer.scale_percent = [200.0; 3];
        outer.position[2] = -5.0;
        scene.set_transform(first, outer).unwrap();
        let report = detect_collisions(scene.models());
        assert_eq!(report.pairs.len(), 1);
        assert_eq!(report.pairs[0].kind, CollisionKind::Containment);
        assert_eq!(report.pairs[0].triangle_pairs, 0);
        assert_eq!(report.pairs[0].contained, Some(second));
        assert!(report.highlights[&first].iter().all(|face| *face));
        assert!(report.highlights[&second].iter().all(|face| *face));
    }

    #[test]
    fn open_meshes_are_not_classified_as_containment_volumes() {
        let (mut scene, first, second) = scene_with_two_cubes();
        let mut open = cube(20.0);
        open.tris.pop();
        scene.replace_mesh(first, Arc::new(open));
        let mut transform = scene.model(first).unwrap().transform;
        transform.position = [50.0, 50.0, -5.0];
        scene.set_transform(first, transform).unwrap();
        let mut inner = scene.model(second).unwrap().transform;
        inner.position = [50.0, 50.0, 0.0];
        scene.set_transform(second, inner).unwrap();
        assert!(detect_collisions(scene.models()).pairs.is_empty());
    }

    #[test]
    fn containment_parity_handles_transformed_world_coordinates() {
        let (mut scene, first, second) = scene_with_two_cubes();
        let mut outer = scene.model(first).unwrap().transform;
        outer.scale_percent = [300.0; 3];
        outer.rotation_deg = [0.0, 0.0, 45.0];
        outer.position = [50.0, 50.0, -5.0];
        scene.set_transform(first, outer).unwrap();
        let mut inner = scene.model(second).unwrap().transform;
        inner.scale_percent = [50.0; 3];
        inner.position = [52.0, 49.0, 0.0];
        scene.set_transform(second, inner).unwrap();
        let report = detect_collisions(scene.models());
        assert_eq!(report.pairs[0].contained, Some(second));
        assert_eq!(report.highlights[&second].len(), 12);
        assert_eq!(outer.position, [50.0, 50.0, -5.0]);
    }
}
