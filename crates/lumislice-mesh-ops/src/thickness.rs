use crate::topology::{cross, sub, triangle_double_area};
use lumislice_core::{Error, Result};
use lumislice_slice::Mesh;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThicknessOptions {
    pub minimum_thickness_mm: f32,
    pub sample_spacing_mm: f32,
    pub max_samples: usize,
    pub self_epsilon_mm: f32,
}

impl Default for ThicknessOptions {
    fn default() -> Self {
        Self {
            minimum_thickness_mm: 1.0,
            sample_spacing_mm: 2.0,
            max_samples: 20_000,
            self_epsilon_mm: 0.0001,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThicknessViolation {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub thickness_mm: f32,
    pub triangle_index: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ThicknessReport {
    pub minimum_mm: Option<f32>,
    pub p05_mm: Option<f32>,
    pub p50_mm: Option<f32>,
    pub p95_mm: Option<f32>,
    pub sample_count: usize,
    pub unhit_sample_count: usize,
    pub violation_count: usize,
    pub violations: Vec<ThicknessViolation>,
    pub face_thickness_mm: Vec<Option<[f32; 3]>>,
}

impl ThicknessReport {
    pub fn passes(&self) -> bool {
        self.sample_count > 0 && self.unhit_sample_count == 0 && self.violations.is_empty()
    }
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

    fn include(&mut self, point: [f32; 3]) {
        for axis in 0..3 {
            self.min[axis] = self.min[axis].min(point[axis]);
            self.max[axis] = self.max[axis].max(point[axis]);
        }
    }

    fn with(mut self, other: Self) -> Self {
        for axis in 0..3 {
            self.min[axis] = self.min[axis].min(other.min[axis]);
            self.max[axis] = self.max[axis].max(other.max[axis]);
        }
        self
    }
}

#[derive(Debug)]
struct BvhNode {
    bounds: Bounds,
    left: Option<usize>,
    right: Option<usize>,
    triangles: Vec<usize>,
}

#[derive(Debug)]
struct Bvh {
    nodes: Vec<BvhNode>,
}

impl Bvh {
    fn new(mesh: &Mesh) -> Self {
        let mut triangles = Vec::new();
        let mut bounds = Vec::new();
        for (index, triangle) in mesh.tris.iter().enumerate() {
            let mut triangle_bounds = Bounds::empty();
            for vertex in triangle {
                triangle_bounds.include(*vertex);
            }
            triangles.push(index);
            bounds.push(triangle_bounds);
        }
        let mut bvh = Self { nodes: Vec::new() };
        if !triangles.is_empty() {
            bvh.build(mesh, triangles, &bounds);
        }
        bvh
    }

    fn build(&mut self, mesh: &Mesh, mut triangles: Vec<usize>, bounds: &[Bounds]) -> usize {
        let mut node_bounds = Bounds::empty();
        for &triangle in &triangles {
            node_bounds = node_bounds.with(bounds[triangle]);
        }
        let node_index = self.nodes.len();
        self.nodes.push(BvhNode {
            bounds: node_bounds,
            left: None,
            right: None,
            triangles: Vec::new(),
        });
        if triangles.len() <= 8 {
            self.nodes[node_index].triangles = triangles;
            return node_index;
        }
        let extent = [
            node_bounds.max[0] - node_bounds.min[0],
            node_bounds.max[1] - node_bounds.min[1],
            node_bounds.max[2] - node_bounds.min[2],
        ];
        let axis = (0..3)
            .max_by(|a, b| extent[*a].total_cmp(&extent[*b]).then_with(|| b.cmp(a)))
            .unwrap();
        triangles.sort_by(|a, b| {
            centroid(&mesh.tris[*a], axis)
                .total_cmp(&centroid(&mesh.tris[*b], axis))
                .then_with(|| a.cmp(b))
        });
        let right_triangles = triangles.split_off(triangles.len() / 2);
        let left = self.build(mesh, triangles, bounds);
        let right = self.build(mesh, right_triangles, bounds);
        self.nodes[node_index].left = Some(left);
        self.nodes[node_index].right = Some(right);
        node_index
    }

    fn nearest_opposing_hit(
        &self,
        mesh: &Mesh,
        source_triangle: usize,
        origin: [f32; 3],
        direction: [f32; 3],
        normal: [f32; 3],
        epsilon: f32,
    ) -> Option<f32> {
        if self.nodes.is_empty() {
            return None;
        }
        let mut nearest = f32::INFINITY;
        let mut stack = vec![0_usize];
        while let Some(node_index) = stack.pop() {
            let node = &self.nodes[node_index];
            let Some(distance) = ray_bounds(origin, direction, node.bounds) else {
                continue;
            };
            if distance > nearest {
                continue;
            }
            if let (Some(left), Some(right)) = (node.left, node.right) {
                let left_distance = ray_bounds(origin, direction, self.nodes[left].bounds);
                let right_distance = ray_bounds(origin, direction, self.nodes[right].bounds);
                match (left_distance, right_distance) {
                    (Some(a), Some(b)) if a <= b => {
                        stack.push(right);
                        stack.push(left);
                    }
                    (Some(_), Some(_)) => {
                        stack.push(left);
                        stack.push(right);
                    }
                    (Some(_), None) => stack.push(left),
                    (None, Some(_)) => stack.push(right),
                    (None, None) => {}
                }
            }
            for &triangle_index in &node.triangles {
                if triangle_index == source_triangle {
                    continue;
                }
                let triangle = &mesh.tris[triangle_index];
                let triangle_normal =
                    cross(sub(triangle[1], triangle[0]), sub(triangle[2], triangle[0]));
                if dot(normal, triangle_normal) >= 0.0 {
                    continue;
                }
                if let Some(distance) = ray_triangle(origin, direction, triangle, epsilon) {
                    if distance < nearest {
                        nearest = distance;
                    }
                }
            }
        }
        nearest.is_finite().then_some(nearest)
    }
}

pub fn check_wall_thickness(mesh: &Mesh, options: ThicknessOptions) -> Result<ThicknessReport> {
    if !options.minimum_thickness_mm.is_finite() || options.minimum_thickness_mm < 0.0 {
        return Err(Error::Invalid(
            "minimum thickness must be finite and non-negative".into(),
        ));
    }
    if !options.sample_spacing_mm.is_finite() || options.sample_spacing_mm <= 0.0 {
        return Err(Error::Invalid(
            "thickness sample spacing must be finite and greater than zero".into(),
        ));
    }
    if !options.self_epsilon_mm.is_finite() || options.self_epsilon_mm <= 0.0 {
        return Err(Error::Invalid(
            "thickness self-intersection epsilon must be finite and greater than zero".into(),
        ));
    }
    if options.max_samples == 0 {
        return Err(Error::Invalid(
            "thickness maximum sample count must be at least one".into(),
        ));
    }
    if mesh
        .tris
        .iter()
        .flatten()
        .flatten()
        .any(|value| !value.is_finite())
    {
        return Err(Error::Invalid(
            "thickness analysis requires finite geometry".into(),
        ));
    }
    if mesh.tris.is_empty() {
        return Err(Error::Invalid(
            "thickness analysis requires at least one triangle".into(),
        ));
    }

    let bvh = Bvh::new(mesh);
    let epsilon = options.self_epsilon_mm;
    let mut distances = Vec::new();
    let mut violations = Vec::new();
    let mut face_thickness_mm = vec![None; mesh.tris.len()];
    let mut unhit_sample_count = 0;
    'faces: for (triangle_index, triangle) in mesh.tris.iter().enumerate() {
        let double_area = triangle_double_area(triangle[0], triangle[1], triangle[2]);
        if double_area <= 1e-12 {
            continue;
        }
        let area = double_area * 0.5;
        let cross = cross(sub(triangle[1], triangle[0]), sub(triangle[2], triangle[0]));
        let normal = cross.map(|value| value / double_area);
        let sample_count = (area / (options.sample_spacing_mm * options.sample_spacing_mm))
            .ceil()
            .clamp(4.0, 64.0) as usize;
        let mut face_samples = Vec::with_capacity(sample_count);
        for sample_index in 0..sample_count {
            if distances.len() + unhit_sample_count >= options.max_samples {
                break;
            }
            let (weights, position) = if sample_index == 0 {
                (
                    [1.0 / 3.0; 3],
                    [
                        (triangle[0][0] + triangle[1][0] + triangle[2][0]) / 3.0,
                        (triangle[0][1] + triangle[1][1] + triangle[2][1]) / 3.0,
                        (triangle[0][2] + triangle[1][2] + triangle[2][2]) / 3.0,
                    ],
                )
            } else {
                let weights = barycentric_weights(sample_index - 1);
                (weights, barycentric_position(triangle, weights))
            };
            let origin = add(position, normal.map(|value| -value * epsilon));
            let direction = normal.map(|value| -value);
            if let Some(distance) = bvh.nearest_opposing_hit(
                mesh,
                triangle_index,
                origin,
                direction,
                normal,
                epsilon * 0.1,
            ) {
                let thickness = (distance + epsilon).max(0.0);
                distances.push(thickness);
                face_samples.push((weights, thickness));
                if thickness + 1e-5 < options.minimum_thickness_mm {
                    violations.push(ThicknessViolation {
                        position,
                        normal,
                        thickness_mm: thickness,
                        triangle_index,
                    });
                }
            } else {
                unhit_sample_count += 1;
            }
        }
        face_thickness_mm[triangle_index] = fit_face_thickness(&face_samples);
        if distances.len() + unhit_sample_count >= options.max_samples {
            break 'faces;
        }
    }
    if distances.is_empty() {
        return Err(Error::Invalid(
            "thickness analysis found no opposing surfaces".into(),
        ));
    }
    distances.sort_by(f32::total_cmp);
    let minimum_mm = distances.first().copied();
    let p05_mm = percentile(&distances, 0.05);
    let p50_mm = percentile(&distances, 0.50);
    let p95_mm = percentile(&distances, 0.95);
    Ok(ThicknessReport {
        minimum_mm,
        p05_mm,
        p50_mm,
        p95_mm,
        sample_count: distances.len(),
        unhit_sample_count,
        violation_count: violations.len(),
        violations,
        face_thickness_mm,
    })
}

fn percentile(sorted: &[f32], fraction: f32) -> Option<f32> {
    if sorted.is_empty() {
        return None;
    }
    let index = ((sorted.len() - 1) as f32 * fraction).round() as usize;
    sorted.get(index).copied()
}

fn barycentric_weights(index: usize) -> [f32; 3] {
    let mut u = radical_inverse(index + 1, 2);
    let mut v = radical_inverse(index + 1, 3);
    if u + v > 1.0 {
        u = 1.0 - u;
        v = 1.0 - v;
    }
    [1.0 - u - v, u, v]
}

fn barycentric_position(triangle: &[[f32; 3]; 3], weights: [f32; 3]) -> [f32; 3] {
    let mut position = [0.0; 3];
    for axis in 0..3 {
        position[axis] = triangle[0][axis] * weights[0]
            + triangle[1][axis] * weights[1]
            + triangle[2][axis] * weights[2];
    }
    position
}

fn fit_face_thickness(samples: &[([f32; 3], f32)]) -> Option<[f32; 3]> {
    if samples.is_empty() {
        return None;
    }
    let average = samples.iter().map(|sample| sample.1).sum::<f32>() / samples.len() as f32;
    if samples.len() < 3 {
        return Some([average; 3]);
    }
    let mut matrix = [[0.0_f32; 3]; 3];
    let mut rhs = [0.0_f32; 3];
    for &(weights, thickness) in samples {
        let basis = [weights[1], weights[2], 1.0];
        for row in 0..3 {
            rhs[row] += basis[row] * thickness;
            for column in 0..3 {
                matrix[row][column] += basis[row] * basis[column];
            }
        }
    }
    let vertices = solve_3x3(matrix, rhs).map_or([average; 3], |[a, b, c]| [c, a + c, b + c]);
    Some(vertices.map(|value| {
        if value.is_finite() {
            value.max(0.0)
        } else {
            average
        }
    }))
}

fn solve_3x3(matrix: [[f32; 3]; 3], rhs: [f32; 3]) -> Option<[f32; 3]> {
    let mut augmented: [[f32; 4]; 3] =
        std::array::from_fn(|row| [matrix[row][0], matrix[row][1], matrix[row][2], rhs[row]]);
    for pivot in 0..3 {
        let best = (pivot..3).max_by(|left, right| {
            augmented[*left][pivot]
                .abs()
                .total_cmp(&augmented[*right][pivot].abs())
        })?;
        if augmented[best][pivot].abs() <= 1.0e-10 {
            return None;
        }
        augmented.swap(pivot, best);
        let divisor = augmented[pivot][pivot];
        for column in pivot..4 {
            augmented[pivot][column] /= divisor;
        }
        for row in 0..3 {
            if row == pivot {
                continue;
            }
            let factor = augmented[row][pivot];
            for column in pivot..4 {
                augmented[row][column] -= factor * augmented[pivot][column];
            }
        }
    }
    Some([augmented[0][3], augmented[1][3], augmented[2][3]])
}

fn radical_inverse(mut index: usize, base: usize) -> f32 {
    let mut result = 0.0_f64;
    let mut fraction = 1.0 / base as f64;
    while index > 0 {
        result += (index % base) as f64 * fraction;
        index /= base;
        fraction /= base as f64;
    }
    result as f32
}

fn centroid(triangle: &[[f32; 3]; 3], axis: usize) -> f32 {
    (triangle[0][axis] + triangle[1][axis] + triangle[2][axis]) / 3.0
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn ray_triangle(
    origin: [f32; 3],
    direction: [f32; 3],
    triangle: &[[f32; 3]; 3],
    epsilon: f32,
) -> Option<f32> {
    let edge1 = sub(triangle[1], triangle[0]);
    let edge2 = sub(triangle[2], triangle[0]);
    let p = cross(direction, edge2);
    let determinant = dot(edge1, p);
    if determinant.abs() < 1e-10 {
        return None;
    }
    let inverse = 1.0 / determinant;
    let t = sub(origin, triangle[0]);
    let u = dot(t, p) * inverse;
    if !(-1e-6..=1.000001).contains(&u) {
        return None;
    }
    let q = cross(t, edge1);
    let v = dot(direction, q) * inverse;
    if v < -1e-6 || u + v > 1.000001 {
        return None;
    }
    let distance = dot(edge2, q) * inverse;
    (distance > epsilon).then_some(distance)
}

fn ray_bounds(origin: [f32; 3], direction: [f32; 3], bounds: Bounds) -> Option<f32> {
    let mut near = 0.0_f32;
    let mut far = f32::INFINITY;
    for axis in 0..3 {
        if direction[axis].abs() < 1e-12 {
            if origin[axis] < bounds.min[axis] || origin[axis] > bounds.max[axis] {
                return None;
            }
            continue;
        }
        let inverse = 1.0 / direction[axis];
        let mut a = (bounds.min[axis] - origin[axis]) * inverse;
        let mut b = (bounds.max[axis] - origin[axis]) * inverse;
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        near = near.max(a);
        far = far.min(b);
        if near > far {
            return None;
        }
    }
    Some(near.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn face_fit_recovers_a_linear_vertex_gradient() {
        let samples = [
            ([1.0, 0.0, 0.0], 1.0),
            ([0.0, 1.0, 0.0], 2.0),
            ([0.0, 0.0, 1.0], 3.0),
            ([1.0 / 3.0; 3], 2.0),
        ];
        let vertices = fit_face_thickness(&samples).unwrap();
        for (actual, expected) in vertices.into_iter().zip([1.0, 2.0, 3.0]) {
            assert!((actual - expected).abs() < 1.0e-5, "{vertices:?}");
        }
    }

    #[test]
    fn face_fit_is_none_without_an_opposing_surface() {
        assert_eq!(fit_face_thickness(&[]), None);
        assert_eq!(
            fit_face_thickness(&[([1.0, 0.0, 0.0], 0.5)]),
            Some([0.5; 3])
        );
    }
}
