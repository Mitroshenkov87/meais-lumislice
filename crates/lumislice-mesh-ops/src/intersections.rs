use crate::topology::{cross, sub, triangle_double_area};
use crate::IndexedMesh;

#[derive(Clone, Copy)]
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

    fn overlaps(self, other: Self) -> bool {
        (0..3).all(|axis| self.min[axis] <= other.max[axis] && other.min[axis] <= self.max[axis])
    }
}

struct Node {
    bounds: Bounds,
    left: Option<usize>,
    right: Option<usize>,
    faces: Vec<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshIntersection {
    pub triangle_indices: [usize; 2],
    pub position: [f32; 3],
}

pub(crate) fn self_intersections(mesh: &IndexedMesh) -> Vec<MeshIntersection> {
    let faces: Vec<usize> = (0..mesh.faces.len())
        .filter(|index| {
            let face = mesh.faces[*index].map(|vertex| mesh.vertices[vertex as usize]);
            triangle_double_area(face[0], face[1], face[2]) > 1e-12
        })
        .collect();
    if faces.len() < 2 {
        return Vec::new();
    }
    let bounds: Vec<Bounds> = (0..mesh.faces.len())
        .map(|index| {
            let mut bounds = Bounds::empty();
            for vertex in mesh.faces[index] {
                bounds.include(mesh.vertices[vertex as usize]);
            }
            bounds
        })
        .collect();
    let mut nodes = Vec::new();
    build_node(mesh, faces, &bounds, &mut nodes);
    let mut intersections = Vec::new();
    for first in 0..mesh.faces.len() {
        let first_face = mesh.faces[first].map(|vertex| mesh.vertices[vertex as usize]);
        if triangle_double_area(first_face[0], first_face[1], first_face[2]) <= 1e-12 {
            continue;
        }
        let mut stack = vec![0];
        while let Some(node_index) = stack.pop() {
            let node = &nodes[node_index];
            if !bounds[first].overlaps(node.bounds) {
                continue;
            }
            if let Some(left) = node.left {
                stack.push(left);
            }
            if let Some(right) = node.right {
                stack.push(right);
            }
            for &second in &node.faces {
                if second <= first || shares_vertex(mesh.faces[first], mesh.faces[second]) {
                    continue;
                }
                let second_face = mesh.faces[second].map(|vertex| mesh.vertices[vertex as usize]);
                if triangles_intersect(first_face, second_face) {
                    let center = |triangle: [[f32; 3]; 3]| {
                        [
                            (triangle[0][0] + triangle[1][0] + triangle[2][0]) / 3.0,
                            (triangle[0][1] + triangle[1][1] + triangle[2][1]) / 3.0,
                            (triangle[0][2] + triangle[1][2] + triangle[2][2]) / 3.0,
                        ]
                    };
                    let a = center(first_face);
                    let b = center(second_face);
                    intersections.push(MeshIntersection {
                        triangle_indices: [first, second],
                        position: [
                            (a[0] + b[0]) * 0.5,
                            (a[1] + b[1]) * 0.5,
                            (a[2] + b[2]) * 0.5,
                        ],
                    });
                }
            }
        }
    }
    intersections
}

fn build_node(
    mesh: &IndexedMesh,
    mut faces: Vec<usize>,
    bounds: &[Bounds],
    nodes: &mut Vec<Node>,
) -> usize {
    let mut node_bounds = Bounds::empty();
    for &face in &faces {
        for axis in 0..3 {
            node_bounds.min[axis] = node_bounds.min[axis].min(bounds[face].min[axis]);
            node_bounds.max[axis] = node_bounds.max[axis].max(bounds[face].max[axis]);
        }
    }
    let index = nodes.len();
    nodes.push(Node {
        bounds: node_bounds,
        left: None,
        right: None,
        faces: Vec::new(),
    });
    if faces.len() <= 8 {
        nodes[index].faces = faces;
        return index;
    }
    let extent = [
        node_bounds.max[0] - node_bounds.min[0],
        node_bounds.max[1] - node_bounds.min[1],
        node_bounds.max[2] - node_bounds.min[2],
    ];
    let axis = (0..3)
        .max_by(|a, b| extent[*a].total_cmp(&extent[*b]).then_with(|| b.cmp(a)))
        .unwrap();
    faces.sort_by(|a, b| {
        let a_face = mesh.faces[*a];
        let b_face = mesh.faces[*b];
        let a_center = (0..3)
            .map(|corner| mesh.vertices[a_face[corner] as usize][axis])
            .sum::<f32>();
        let b_center = (0..3)
            .map(|corner| mesh.vertices[b_face[corner] as usize][axis])
            .sum::<f32>();
        a_center.total_cmp(&b_center).then_with(|| a.cmp(b))
    });
    let right = faces.split_off(faces.len() / 2);
    let left = build_node(mesh, faces, bounds, nodes);
    let right = build_node(mesh, right, bounds, nodes);
    nodes[index].left = Some(left);
    nodes[index].right = Some(right);
    index
}

fn shares_vertex(a: [u32; 3], b: [u32; 3]) -> bool {
    a.into_iter().any(|vertex| b.contains(&vertex))
}

fn triangles_intersect(a: [[f32; 3]; 3], b: [[f32; 3]; 3]) -> bool {
    let normal_a = cross(sub(a[1], a[0]), sub(a[2], a[0]));
    let normal_b = cross(sub(b[1], b[0]), sub(b[2], b[0]));
    let parallel = cross(normal_a, normal_b);
    let parallel_length = dot(parallel, parallel).sqrt();
    let scale = dot(normal_a, normal_a).sqrt() * dot(normal_b, normal_b).sqrt();
    if parallel_length <= scale * 1e-7 {
        let distance = dot(normal_a, sub(b[0], a[0])).abs() / dot(normal_a, normal_a).sqrt();
        return distance <= 1e-5 && coplanar_triangles_intersect(a, b, normal_a);
    }
    for edge in 0..3 {
        if segment_triangle(a[edge], a[(edge + 1) % 3], b)
            || segment_triangle(b[edge], b[(edge + 1) % 3], a)
        {
            return true;
        }
    }
    false
}

fn segment_triangle(start: [f32; 3], end: [f32; 3], triangle: [[f32; 3]; 3]) -> bool {
    let direction = sub(end, start).map(f64::from);
    let start = start.map(f64::from);
    let triangle = triangle.map(|vertex| vertex.map(f64::from));
    let edge1 = sub64(triangle[1], triangle[0]);
    let edge2 = sub64(triangle[2], triangle[0]);
    let p = cross64(direction, edge2);
    let determinant = dot64(edge1, p);
    let scale = dot64(edge1, edge1).sqrt() * dot64(p, p).sqrt();
    if determinant.abs() <= scale.max(1e-30) * 1e-9 {
        return false;
    }
    let inverse = 1.0 / determinant;
    let t = sub64(start, triangle[0]);
    let u = dot64(t, p) * inverse;
    if !(-1e-7..=1.0000001).contains(&u) {
        return false;
    }
    let q = cross64(t, edge1);
    let v = dot64(direction, q) * inverse;
    if v < -1e-7 || u + v > 1.0000001 {
        return false;
    }
    let distance = dot64(edge2, q) * inverse;
    (1e-7..0.9999999).contains(&distance)
}

fn coplanar_triangles_intersect(a: [[f32; 3]; 3], b: [[f32; 3]; 3], normal: [f32; 3]) -> bool {
    let drop = (0..3)
        .max_by(|first, second| {
            normal[*first]
                .abs()
                .total_cmp(&normal[*second].abs())
                .then_with(|| second.cmp(first))
        })
        .unwrap();
    let axes: Vec<usize> = (0..3).filter(|axis| *axis != drop).collect();
    let project = |point: [f32; 3]| [point[axes[0]], point[axes[1]]];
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

fn segments_intersect(a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2]) -> bool {
    let ab_c = orient2(a, b, c);
    let ab_d = orient2(a, b, d);
    let cd_a = orient2(c, d, a);
    let cd_b = orient2(c, d, b);
    ab_c * ab_d < -1e-12 && cd_a * cd_b < -1e-12
}

fn point_in_triangle(point: [f32; 2], triangle: [[f32; 2]; 3]) -> bool {
    let values = [
        orient2(triangle[0], triangle[1], point),
        orient2(triangle[1], triangle[2], point),
        orient2(triangle[2], triangle[0], point),
    ];
    values.iter().all(|value| *value > 1e-7) || values.iter().all(|value| *value < -1e-7)
}

fn orient2(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub64(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross64(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot64(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
