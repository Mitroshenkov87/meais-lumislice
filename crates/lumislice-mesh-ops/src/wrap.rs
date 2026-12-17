use lumislice_core::{Error, Result};
use lumislice_slice::Mesh;
use std::collections::VecDeque;

const MAX_VOXELS: usize = 64 * 1024 * 1024;

pub(crate) fn outer_shell(mesh: &Mesh, resolution: u32) -> Result<Mesh> {
    if !(8..=256).contains(&resolution) {
        return Err(Error::Invalid(
            "outer wrapping resolution must be from 8 to 256 cells".into(),
        ));
    }
    if mesh.tris.is_empty()
        || mesh
            .tris
            .iter()
            .flatten()
            .flatten()
            .any(|coordinate| !coordinate.is_finite())
    {
        return Err(Error::Invalid(
            "outer wrapping requires a nonempty finite mesh".into(),
        ));
    }
    let (lo, hi) = mesh.bounds();
    let extents = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
    let longest = extents.iter().copied().fold(0.0_f32, f32::max);
    if longest <= 0.0 {
        return Err(Error::Invalid(
            "outer wrapping requires nonzero mesh bounds".into(),
        ));
    }
    let voxel = longest / resolution as f32;
    let origin = lo.map(|value| value - 2.0 * voxel);
    let dimensions = std::array::from_fn(|axis| (extents[axis] / voxel).ceil() as usize + 5);
    let cell_count = dimensions.iter().product::<usize>();
    if cell_count > MAX_VOXELS {
        return Err(Error::Invalid(format!(
            "outer wrapping grid needs {cell_count} cells; reduce resolution"
        )));
    }
    let grid = Grid {
        dimensions,
        origin,
        voxel,
    };
    let mut surface = vec![false; cell_count];
    let threshold = f64::from(voxel) * 0.75;
    let threshold_squared = threshold * threshold;
    for triangle in &mesh.tris {
        let tri_lo: [f32; 3] = std::array::from_fn(|axis| {
            triangle[0][axis]
                .min(triangle[1][axis])
                .min(triangle[2][axis])
        });
        let tri_hi: [f32; 3] = std::array::from_fn(|axis| {
            triangle[0][axis]
                .max(triangle[1][axis])
                .max(triangle[2][axis])
        });
        let start: [usize; 3] = std::array::from_fn(|axis| {
            (((tri_lo[axis] - origin[axis]) / voxel).floor() as isize - 1).max(0) as usize
        });
        let end: [usize; 3] = std::array::from_fn(|axis| {
            ((((tri_hi[axis] - origin[axis]) / voxel).ceil() as isize) + 1)
                .clamp(0, dimensions[axis] as isize - 1) as usize
        });
        for z in start[2]..=end[2] {
            for y in start[1]..=end[1] {
                for x in start[0]..=end[0] {
                    let point = grid.center([x, y, z]);
                    if point_triangle_distance_squared(point, *triangle) <= threshold_squared {
                        surface[grid.index([x, y, z])] = true;
                    }
                }
            }
        }
    }
    if surface.iter().all(|occupied| !occupied) {
        return Err(Error::Invalid(
            "outer wrapping did not find any surface cells".into(),
        ));
    }
    let closed = grid.erode(&grid.dilate(&surface));
    let outside = grid.flood_outside(&closed);
    let solid: Vec<bool> = closed
        .iter()
        .zip(outside)
        .map(|(surface, outside)| *surface || !outside)
        .collect();
    if solid.iter().all(|occupied| !occupied) {
        return Err(Error::Invalid(
            "outer wrapping produced an empty shell".into(),
        ));
    }
    let solid = grid.resolve_contacts(solid);
    Ok(grid.boundary_mesh(&solid))
}

#[derive(Clone, Copy)]
struct Grid {
    dimensions: [usize; 3],
    origin: [f32; 3],
    voxel: f32,
}

impl Grid {
    fn index(&self, cell: [usize; 3]) -> usize {
        cell[0] + self.dimensions[0] * (cell[1] + self.dimensions[1] * cell[2])
    }

    fn center(&self, cell: [usize; 3]) -> [f64; 3] {
        std::array::from_fn(|axis| {
            f64::from(self.origin[axis] + (cell[axis] as f32 + 0.5) * self.voxel)
        })
    }

    fn dilate(&self, input: &[bool]) -> Vec<bool> {
        let mut output = input.to_vec();
        for z in 0..self.dimensions[2] {
            for y in 0..self.dimensions[1] {
                for x in 0..self.dimensions[0] {
                    let cell = [x, y, z];
                    if input[self.index(cell)] {
                        continue;
                    }
                    if self
                        .neighbors(cell)
                        .iter()
                        .flatten()
                        .any(|neighbor| input[self.index(*neighbor)])
                    {
                        output[self.index(cell)] = true;
                    }
                }
            }
        }
        output
    }

    fn erode(&self, input: &[bool]) -> Vec<bool> {
        let mut output = vec![false; input.len()];
        for z in 0..self.dimensions[2] {
            for y in 0..self.dimensions[1] {
                for x in 0..self.dimensions[0] {
                    let cell = [x, y, z];
                    let index = self.index(cell);
                    if input[index]
                        && self
                            .neighbors(cell)
                            .iter()
                            .all(|neighbor| neighbor.is_some_and(|cell| input[self.index(cell)]))
                    {
                        output[index] = true;
                    }
                }
            }
        }
        output
    }

    fn flood_outside(&self, solid: &[bool]) -> Vec<bool> {
        let mut outside = vec![false; solid.len()];
        let mut queue = VecDeque::new();
        for z in 0..self.dimensions[2] {
            for y in 0..self.dimensions[1] {
                for x in 0..self.dimensions[0] {
                    let cell = [x, y, z];
                    if (0..3).any(|axis| cell[axis] == 0 || cell[axis] + 1 == self.dimensions[axis])
                    {
                        let index = self.index(cell);
                        if !solid[index] {
                            outside[index] = true;
                            queue.push_back(cell);
                        }
                    }
                }
            }
        }
        while let Some(cell) = queue.pop_front() {
            for neighbor in self.neighbors(cell).iter().flatten() {
                let index = self.index(*neighbor);
                if !solid[index] && !outside[index] {
                    outside[index] = true;
                    queue.push_back(*neighbor);
                }
            }
        }
        outside
    }

    fn neighbors(&self, cell: [usize; 3]) -> [Option<[usize; 3]>; 6] {
        let mut neighbors = [None; 6];
        for axis in 0..3 {
            if cell[axis] > 0 {
                let mut neighbor = cell;
                neighbor[axis] -= 1;
                neighbors[axis * 2] = Some(neighbor);
            }
            if cell[axis] + 1 < self.dimensions[axis] {
                let mut neighbor = cell;
                neighbor[axis] += 1;
                neighbors[axis * 2 + 1] = Some(neighbor);
            }
        }
        neighbors
    }

    fn resolve_contacts(&self, mut solid: Vec<bool>) -> Vec<bool> {
        for _ in 0..8 {
            let original = solid.clone();
            for z in 0..self.dimensions[2] - 1 {
                for y in 0..self.dimensions[1] - 1 {
                    for x in 0..self.dimensions[0] - 1 {
                        let mut cells = [0_usize; 8];
                        for corner in 0..8 {
                            cells[corner] = self.index([
                                x + (corner & 1),
                                y + ((corner >> 1) & 1),
                                z + ((corner >> 2) & 1),
                            ]);
                        }
                        for [a, b, c, d] in [
                            [0, 1, 2, 3],
                            [0, 1, 4, 5],
                            [0, 2, 4, 6],
                            [2, 3, 6, 7],
                            [1, 3, 5, 7],
                            [4, 5, 6, 7],
                        ] {
                            if (original[cells[a]]
                                && original[cells[d]]
                                && !original[cells[b]]
                                && !original[cells[c]])
                                || (original[cells[b]]
                                    && original[cells[c]]
                                    && !original[cells[a]]
                                    && !original[cells[d]])
                            {
                                solid[cells[b]] = true;
                            }
                        }
                        for a in 0..4 {
                            let b = 7 - a;
                            let bridges = [a ^ 1, a ^ 2, a ^ 4];
                            if original[cells[a]]
                                && original[cells[b]]
                                && bridges.iter().all(|bridge| !original[cells[*bridge]])
                            {
                                solid[cells[bridges[0]]] = true;
                            }
                        }
                    }
                }
            }
            if solid == original {
                break;
            }
        }
        solid
    }

    fn boundary_mesh(&self, solid: &[bool]) -> Mesh {
        let mut tris = Vec::new();
        for z in 0..self.dimensions[2] {
            for y in 0..self.dimensions[1] {
                for x in 0..self.dimensions[0] {
                    let cell = [x, y, z];
                    if !solid[self.index(cell)] {
                        continue;
                    }
                    let vertices = voxel_vertices(self.origin, self.voxel, cell);
                    for (neighbor, face) in self.neighbors(cell).iter().zip(face_indices()) {
                        if neighbor.is_none_or(|neighbor| !solid[self.index(neighbor)]) {
                            tris.push([vertices[face[0]], vertices[face[1]], vertices[face[2]]]);
                            tris.push([vertices[face[0]], vertices[face[2]], vertices[face[3]]]);
                        }
                    }
                }
            }
        }
        Mesh { tris }
    }
}

fn face_indices() -> [[usize; 4]; 6] {
    [
        [3, 0, 4, 7],
        [1, 2, 6, 5],
        [0, 1, 5, 4],
        [2, 3, 7, 6],
        [0, 3, 2, 1],
        [4, 5, 6, 7],
    ]
}

fn voxel_vertices(origin: [f32; 3], voxel: f32, cell: [usize; 3]) -> [[f32; 3]; 8] {
    let lo: [f32; 3] = std::array::from_fn(|axis| origin[axis] + cell[axis] as f32 * voxel);
    let hi: [f32; 3] = std::array::from_fn(|axis| origin[axis] + (cell[axis] + 1) as f32 * voxel);
    [
        [lo[0], lo[1], lo[2]],
        [hi[0], lo[1], lo[2]],
        [hi[0], hi[1], lo[2]],
        [lo[0], hi[1], lo[2]],
        [lo[0], lo[1], hi[2]],
        [hi[0], lo[1], hi[2]],
        [hi[0], hi[1], hi[2]],
        [lo[0], hi[1], hi[2]],
    ]
}

fn point_triangle_distance_squared(point: [f64; 3], triangle: [[f32; 3]; 3]) -> f64 {
    let a = triangle[0].map(f64::from);
    let b = triangle[1].map(f64::from);
    let c = triangle[2].map(f64::from);
    let ab = sub(b, a);
    let ac = sub(c, a);
    let ap = sub(point, a);
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return distance_squared(point, a);
    }
    let bp = sub(point, b);
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return distance_squared(point, b);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let factor = d1 / (d1 - d3);
        return distance_squared(point, add(a, scale(ab, factor)));
    }
    let cp = sub(point, c);
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return distance_squared(point, c);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let factor = d2 / (d2 - d6);
        return distance_squared(point, add(a, scale(ac, factor)));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let factor = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return distance_squared(point, add(b, scale(sub(c, b), factor)));
    }
    let denominator = 1.0 / (va + vb + vc);
    let v = vb * denominator;
    let w = vc * denominator;
    let closest = add(a, add(scale(ab, v), scale(ac, w)));
    distance_squared(point, closest)
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|axis| a[axis] - b[axis])
}

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|axis| a[axis] + b[axis])
}

fn scale(a: [f64; 3], factor: f64) -> [f64; 3] {
    a.map(|value| value * factor)
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|axis| a[axis] * b[axis]).sum()
}

fn distance_squared(a: [f64; 3], b: [f64; 3]) -> f64 {
    dot(sub(a, b), sub(a, b))
}
