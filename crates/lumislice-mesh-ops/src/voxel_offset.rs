use crate::{check_manifold, to_manifold};
use lumislice_core::{Error, Result};
use lumislice_slice::Mesh;
use manifold_rust::manifold::Manifold;
use std::collections::{HashMap, VecDeque};

const MAX_VOXELS: usize = 64_000_000;
const MAX_CONTACT_PASSES: usize = 512;
const EDT_INF: f64 = 1.0e12;

pub(crate) fn voxel_inner_offset(mesh: &Mesh, wall_thickness_mm: f64) -> Result<Manifold> {
    if !wall_thickness_mm.is_finite() || wall_thickness_mm <= 0.0 {
        return Err(Error::Invalid(format!(
            "voxel inner offset requires a positive finite wall thickness, got {wall_thickness_mm}"
        )));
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
            "voxel inner offset requires a nonempty finite mesh".into(),
        ));
    }

    let (lo, hi) = mesh.bounds();
    let extents = [
        f64::from(hi[0] - lo[0]),
        f64::from(hi[1] - lo[1]),
        f64::from(hi[2] - lo[2]),
    ];
    if extents.iter().any(|extent| *extent <= 0.0) {
        return Err(Error::Invalid(
            "voxel inner offset requires nonzero mesh bounds".into(),
        ));
    }

    let mut h = wall_thickness_mm * 0.15;
    let (dimensions, origin, h) = loop {
        let origin = [
            f64::from(lo[0]) - 2.0 * h,
            f64::from(lo[1]) - 2.0 * h,
            f64::from(lo[2]) - 2.0 * h,
        ];
        let dimensions: [usize; 3] =
            std::array::from_fn(|axis| (extents[axis] / h).ceil() as usize + 5);
        let cells = dimensions[0]
            .saturating_mul(dimensions[1])
            .saturating_mul(dimensions[2]);
        if cells <= MAX_VOXELS {
            break (dimensions, origin, h);
        }
        let growth = (cells as f64 / MAX_VOXELS as f64).cbrt() * 1.05;
        h *= growth.max(1.05);
    };
    let cell_count = dimensions[0] * dimensions[1] * dimensions[2];

    let triangles: Vec<[[f64; 3]; 3]> = mesh
        .tris
        .iter()
        .map(|triangle| triangle.map(|vertex| vertex.map(f64::from)))
        .collect();

    let mut surface = vec![0_u8; cell_count];
    for triangle in &triangles {
        let tri_lo: [f64; 3] = std::array::from_fn(|axis| {
            triangle[0][axis]
                .min(triangle[1][axis])
                .min(triangle[2][axis])
        });
        let tri_hi: [f64; 3] = std::array::from_fn(|axis| {
            triangle[0][axis]
                .max(triangle[1][axis])
                .max(triangle[2][axis])
        });
        let start: [usize; 3] = std::array::from_fn(|axis| {
            (((tri_lo[axis] - origin[axis]) / h).floor() as isize - 1)
                .clamp(0, dimensions[axis] as isize) as usize
        });
        let end: [usize; 3] = std::array::from_fn(|axis| {
            (((tri_hi[axis] - origin[axis]) / h).ceil() as isize + 2)
                .clamp(0, dimensions[axis] as isize) as usize
        });
        for z in start[2]..end[2] {
            for y in start[1]..end[1] {
                for x in start[0]..end[0] {
                    let index = linear_index(dimensions, [x, y, z]);
                    if surface[index] != 0 {
                        continue;
                    }
                    let center = [
                        origin[0] + (x as f64 + 0.5) * h,
                        origin[1] + (y as f64 + 0.5) * h,
                        origin[2] + (z as f64 + 0.5) * h,
                    ];
                    if triangle_box_intersects(*triangle, center, h * 0.5) {
                        surface[index] = 1;
                    }
                }
            }
        }
    }

    let outside = flood_outside(dimensions, &surface);
    let mut seed_distance = vec![EDT_INF as f32; cell_count];
    for (index, value) in seed_distance.iter_mut().enumerate() {
        if surface[index] != 0 {
            *value = 0.0;
        }
    }
    drop(surface);
    euclidean_distance_transform(dimensions, &mut seed_distance);

    let half_diagonal = h * 3.0_f64.sqrt() * 0.5;
    let threshold = wall_thickness_mm + half_diagonal + 1.0e-6;
    let threshold_squared = threshold * threshold;
    let mut hash: Option<TriangleHash> = None;
    let mut cavity = vec![0_u8; cell_count];
    let mut cavity_count = 0_usize;

    for z in 0..dimensions[2] {
        for y in 0..dimensions[1] {
            for x in 0..dimensions[0] {
                let index = linear_index(dimensions, [x, y, z]);
                if outside[index] != 0 {
                    continue;
                }
                let center_distance = f64::from(seed_distance[index]).sqrt() * h;
                if center_distance + half_diagonal < threshold {
                    continue;
                }
                let keep = if center_distance - half_diagonal >= threshold {
                    true
                } else {
                    let spatial_hash =
                        hash.get_or_insert_with(|| TriangleHash::build(&triangles, threshold));
                    let center = [
                        origin[0] + (x as f64 + 0.5) * h,
                        origin[1] + (y as f64 + 0.5) * h,
                        origin[2] + (z as f64 + 0.5) * h,
                    ];
                    !spatial_hash.has_surface_within(&triangles, center, threshold_squared)
                };
                if keep {
                    cavity[index] = 1;
                    cavity_count += 1;
                }
            }
        }
    }
    drop(outside);
    drop(seed_distance);
    drop(hash);

    if cavity_count == 0 {
        return Err(Error::Invalid(format!(
            "hollowing failed: the model is too thin for a wall of {wall_thickness_mm} mm (voxel cavity is empty)"
        )));
    }

    remove_nonmanifold_contacts(dimensions, &mut cavity);
    if !cavity.iter().any(|occupied| *occupied != 0) {
        return Err(Error::Invalid(format!(
            "hollowing failed: the model is too thin for a wall of {wall_thickness_mm} mm (voxel cavity vanished during manifold cleanup)"
        )));
    }

    let boundary = boundary_mesh(dimensions, origin, h, &cavity);
    if boundary.tris.is_empty() {
        return Err(Error::Invalid(format!(
            "hollowing failed: the model is too thin for a wall of {wall_thickness_mm} mm (empty cavity boundary)"
        )));
    }
    let inner = to_manifold(&boundary).map_err(|error| {
        Error::Invalid(format!(
            "voxel inner offset cavity failed manifold import for wall of {wall_thickness_mm} mm: {error}"
        ))
    })?;
    if inner.is_empty() || inner.volume() <= 0.0 {
        return Err(Error::Invalid(format!(
            "hollowing failed: voxel cavity is empty for a wall of {wall_thickness_mm} mm"
        )));
    }
    check_manifold(&inner, "voxel inner offset")?;
    Ok(inner)
}

fn linear_index(dimensions: [usize; 3], cell: [usize; 3]) -> usize {
    cell[0] + dimensions[0] * (cell[1] + dimensions[1] * cell[2])
}

fn flood_outside(dimensions: [usize; 3], solid: &[u8]) -> Vec<u8> {
    let cell_count = solid.len();
    let mut outside = vec![0_u8; cell_count];
    let mut queue = VecDeque::new();
    for z in 0..dimensions[2] {
        for y in 0..dimensions[1] {
            for x in 0..dimensions[0] {
                if x != 0
                    && y != 0
                    && z != 0
                    && x + 1 != dimensions[0]
                    && y + 1 != dimensions[1]
                    && z + 1 != dimensions[2]
                {
                    continue;
                }
                let index = linear_index(dimensions, [x, y, z]);
                if solid[index] == 0 && outside[index] == 0 {
                    outside[index] = 1;
                    queue.push_back(index);
                }
            }
        }
    }
    let strides = [1, dimensions[0], dimensions[0] * dimensions[1]];
    while let Some(index) = queue.pop_front() {
        let x = index % dimensions[0];
        let y = (index / dimensions[0]) % dimensions[1];
        let z = index / (dimensions[0] * dimensions[1]);
        if x > 0 {
            visit(index - strides[0], solid, &mut outside, &mut queue);
        }
        if x + 1 < dimensions[0] {
            visit(index + strides[0], solid, &mut outside, &mut queue);
        }
        if y > 0 {
            visit(index - strides[1], solid, &mut outside, &mut queue);
        }
        if y + 1 < dimensions[1] {
            visit(index + strides[1], solid, &mut outside, &mut queue);
        }
        if z > 0 {
            visit(index - strides[2], solid, &mut outside, &mut queue);
        }
        if z + 1 < dimensions[2] {
            visit(index + strides[2], solid, &mut outside, &mut queue);
        }
    }
    outside
}

fn visit(index: usize, solid: &[u8], outside: &mut [u8], queue: &mut VecDeque<usize>) {
    if solid[index] == 0 && outside[index] == 0 {
        outside[index] = 1;
        queue.push_back(index);
    }
}

fn euclidean_distance_transform(dimensions: [usize; 3], grid: &mut [f32]) {
    let max_dim = *dimensions.iter().max().unwrap_or(&1);
    let mut column = vec![0.0_f64; max_dim];
    let mut input = vec![0.0_f64; max_dim];
    let mut v = vec![0_usize; max_dim];
    let mut z_env = vec![0.0_f64; max_dim + 1];
    let ny = dimensions[1];
    let nz = dimensions[2];
    let nx = dimensions[0];
    let stride_y = nx;
    let stride_z = nx * ny;

    for z in 0..nz {
        for y in 0..ny {
            let start = z * stride_z + y * stride_y;
            let slice = &mut grid[start..start + nx];
            if slice.iter().all(|value| *value >= (EDT_INF * 0.5) as f32) {
                continue;
            }
            for (target, value) in column[..nx].iter_mut().zip(slice.iter()) {
                *target = f64::from(*value);
            }
            edt_1d(&mut column[..nx], &mut input, &mut v, &mut z_env);
            for (value, source) in slice.iter_mut().zip(column[..nx].iter()) {
                *value = *source as f32;
            }
        }
    }
    for z in 0..nz {
        for x in 0..nx {
            let start = z * stride_z + x;
            for y in 0..ny {
                column[y] = f64::from(grid[start + y * stride_y]);
            }
            edt_1d(&mut column[..ny], &mut input, &mut v, &mut z_env);
            for y in 0..ny {
                grid[start + y * stride_y] = column[y] as f32;
            }
        }
    }
    for y in 0..ny {
        for x in 0..nx {
            let start = y * stride_y + x;
            for z in 0..nz {
                column[z] = f64::from(grid[start + z * stride_z]);
            }
            edt_1d(&mut column[..nz], &mut input, &mut v, &mut z_env);
            for z in 0..nz {
                grid[start + z * stride_z] = column[z] as f32;
            }
        }
    }
}

fn edt_1d(f: &mut [f64], input: &mut [f64], v: &mut [usize], z: &mut [f64]) {
    let n = f.len();
    if n < 2 {
        return;
    }
    input[..n].copy_from_slice(f);
    let input = &input[..n];
    let mut k = 0_usize;
    v[0] = 0;
    z[0] = -EDT_INF;
    z[1] = EDT_INF;
    for q in 1..n {
        let mut s = ((input[q] + (q * q) as f64) - (input[v[k]] + (v[k] * v[k]) as f64))
            / (2.0 * (q as f64 - v[k] as f64));
        while k > 0 && s <= z[k] {
            k -= 1;
            s = ((input[q] + (q * q) as f64) - (input[v[k]] + (v[k] * v[k]) as f64))
                / (2.0 * (q as f64 - v[k] as f64));
        }
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = EDT_INF;
    }
    k = 0;
    for (q, value) in f.iter_mut().enumerate() {
        while z[k + 1] < q as f64 {
            k += 1;
        }
        let dx = q as f64 - v[k] as f64;
        *value = dx * dx + input[v[k]];
    }
}

struct TriangleHash {
    cell: f64,
    buckets: HashMap<[i64; 3], Vec<u32>>,
}

impl TriangleHash {
    fn build(triangles: &[[[f64; 3]; 3]], cell: f64) -> Self {
        let mut buckets: HashMap<[i64; 3], Vec<u32>> = HashMap::new();
        for (index, triangle) in triangles.iter().enumerate() {
            let mut lo = [0_i64; 3];
            let mut hi = [0_i64; 3];
            for axis in 0..3 {
                let min_coord = triangle[0][axis]
                    .min(triangle[1][axis])
                    .min(triangle[2][axis]);
                let max_coord = triangle[0][axis]
                    .max(triangle[1][axis])
                    .max(triangle[2][axis]);
                lo[axis] = (min_coord / cell).floor() as i64;
                hi[axis] = (max_coord / cell).floor() as i64;
            }
            for z in lo[2]..=hi[2] {
                for y in lo[1]..=hi[1] {
                    for x in lo[0]..=hi[0] {
                        buckets.entry([x, y, z]).or_default().push(index as u32);
                    }
                }
            }
        }
        Self { cell, buckets }
    }

    fn has_surface_within(
        &self,
        triangles: &[[[f64; 3]; 3]],
        point: [f64; 3],
        radius_squared: f64,
    ) -> bool {
        let base = [
            (point[0] / self.cell).floor() as i64,
            (point[1] / self.cell).floor() as i64,
            (point[2] / self.cell).floor() as i64,
        ];
        for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if let Some(indices) =
                        self.buckets
                            .get(&[base[0] + dx, base[1] + dy, base[2] + dz])
                    {
                        for &index in indices {
                            if point_triangle_distance_squared(point, triangles[index as usize])
                                < radius_squared
                            {
                                return true;
                            }
                        }
                    }
                }
            }
        }
        false
    }
}

fn remove_nonmanifold_contacts(dimensions: [usize; 3], solid: &mut [u8]) {
    const FACES: [[usize; 4]; 6] = [
        [0, 1, 2, 3],
        [0, 1, 4, 5],
        [0, 2, 4, 6],
        [2, 3, 6, 7],
        [1, 3, 5, 7],
        [4, 5, 6, 7],
    ];
    let nx = dimensions[0];
    let ny = dimensions[1];
    let stride_y = nx;
    let stride_z = nx * ny;
    let mut blocks = Vec::new();
    for _ in 0..MAX_CONTACT_PASSES {
        blocks.clear();
        let mut min_x = usize::MAX;
        let mut min_y = usize::MAX;
        let mut min_z = usize::MAX;
        let mut max_x = 0_usize;
        let mut max_y = 0_usize;
        let mut max_z = 0_usize;
        for (index, &occupied) in solid.iter().enumerate() {
            if occupied == 0 {
                continue;
            }
            let x = index % nx;
            let y = (index / stride_y) % ny;
            let z = index / stride_z;
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            min_z = min_z.min(z);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
            max_z = max_z.max(z);
        }
        if min_x == usize::MAX {
            return;
        }
        let end_x = max_x.min(dimensions[0] - 2);
        let end_y = max_y.min(dimensions[1] - 2);
        let end_z = max_z.min(dimensions[2] - 2);
        for bz in min_z.saturating_sub(1)..=end_z {
            for by in min_y.saturating_sub(1)..=end_y {
                for bx in min_x.saturating_sub(1)..=end_x {
                    let base = bx + by * stride_y + bz * stride_z;
                    let block = [
                        base,
                        base + 1,
                        base + stride_y,
                        base + stride_y + 1,
                        base + stride_z,
                        base + stride_z + 1,
                        base + stride_z + stride_y,
                        base + stride_z + stride_y + 1,
                    ];
                    let occupied_count = block.iter().filter(|&&i| solid[i] != 0).count();
                    if occupied_count < 2 || occupied_count == 8 {
                        continue;
                    }
                    blocks.push(block);
                }
            }
        }

        let mut changed = false;
        for cells in &blocks {
            let v = [
                solid[cells[0]] != 0,
                solid[cells[1]] != 0,
                solid[cells[2]] != 0,
                solid[cells[3]] != 0,
                solid[cells[4]] != 0,
                solid[cells[5]] != 0,
                solid[cells[6]] != 0,
                solid[cells[7]] != 0,
            ];
            for [a, b, c, d] in FACES {
                if v[a] && v[d] && !v[b] && !v[c] {
                    solid[cells[a]] = 0;
                    changed = true;
                } else if v[b] && v[c] && !v[a] && !v[d] {
                    solid[cells[b]] = 0;
                    changed = true;
                }
            }
            for a in 0..8 {
                let opposite = 7 - a;
                let bridges = [a ^ 1, a ^ 2, a ^ 4];
                if v[a] && v[opposite] && bridges.iter().all(|bridge| !v[*bridge]) {
                    solid[cells[a]] = 0;
                    changed = true;
                }
            }
        }
        if !changed {
            return;
        }
    }
}

fn boundary_mesh(dimensions: [usize; 3], origin: [f64; 3], h: f64, solid: &[u8]) -> Mesh {
    let coords: [Vec<f32>; 3] = std::array::from_fn(|axis| {
        (0..=dimensions[axis])
            .map(|k| (origin[axis] + k as f64 * h) as f32)
            .collect()
    });
    const FACE_INDICES: [[usize; 4]; 6] = [
        [3, 0, 4, 7],
        [1, 2, 6, 5],
        [0, 1, 5, 4],
        [2, 3, 7, 6],
        [0, 3, 2, 1],
        [4, 5, 6, 7],
    ];
    let mut tris = Vec::new();
    for z in 0..dimensions[2] {
        for y in 0..dimensions[1] {
            for x in 0..dimensions[0] {
                if solid[linear_index(dimensions, [x, y, z])] == 0 {
                    continue;
                }
                let x0 = coords[0][x];
                let x1 = coords[0][x + 1];
                let y0 = coords[1][y];
                let y1 = coords[1][y + 1];
                let z0 = coords[2][z];
                let z1 = coords[2][z + 1];
                let vertices = [
                    [x0, y0, z0],
                    [x1, y0, z0],
                    [x1, y1, z0],
                    [x0, y1, z0],
                    [x0, y0, z1],
                    [x1, y0, z1],
                    [x1, y1, z1],
                    [x0, y1, z1],
                ];
                let neighbors = [
                    (x > 0).then(|| linear_index(dimensions, [x - 1, y, z])),
                    (x + 1 < dimensions[0]).then(|| linear_index(dimensions, [x + 1, y, z])),
                    (y > 0).then(|| linear_index(dimensions, [x, y - 1, z])),
                    (y + 1 < dimensions[1]).then(|| linear_index(dimensions, [x, y + 1, z])),
                    (z > 0).then(|| linear_index(dimensions, [x, y, z - 1])),
                    (z + 1 < dimensions[2]).then(|| linear_index(dimensions, [x, y, z + 1])),
                ];
                for (neighbor, face) in neighbors.iter().zip(FACE_INDICES.iter()) {
                    if neighbor.is_none_or(|index| solid[index] == 0) {
                        tris.push([vertices[face[0]], vertices[face[1]], vertices[face[2]]]);
                        tris.push([vertices[face[0]], vertices[face[2]], vertices[face[3]]]);
                    }
                }
            }
        }
    }
    Mesh { tris }
}

fn triangle_box_intersects(tri: [[f64; 3]; 3], center: [f64; 3], half: f64) -> bool {
    let v = [
        sub(tri[0], center),
        sub(tri[1], center),
        sub(tri[2], center),
    ];
    for axis in 0..3 {
        if v[0][axis].min(v[1][axis]).min(v[2][axis]) > half
            || v[0][axis].max(v[1][axis]).max(v[2][axis]) < -half
        {
            return false;
        }
    }
    let edges = [sub(v[1], v[0]), sub(v[2], v[1]), sub(v[0], v[2])];
    for edge in edges {
        let axes = [
            [0.0, -edge[2], edge[1]],
            [edge[2], 0.0, -edge[0]],
            [-edge[1], edge[0], 0.0],
        ];
        for axis in axes {
            let p0 = dot(axis, v[0]);
            let p1 = dot(axis, v[1]);
            let p2 = dot(axis, v[2]);
            let r = half * (axis[0].abs() + axis[1].abs() + axis[2].abs());
            if p0.min(p1).min(p2) > r || p0.max(p1).max(p2) < -r {
                return false;
            }
        }
    }
    let normal = cross(edges[0], sub(v[2], v[0]));
    let r = half * (normal[0].abs() + normal[1].abs() + normal[2].abs());
    dot(normal, v[0]).abs() <= r
}

fn point_triangle_distance_squared(point: [f64; 3], triangle: [[f64; 3]; 3]) -> f64 {
    let a = triangle[0];
    let b = triangle[1];
    let c = triangle[2];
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
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn distance_squared(a: [f64; 3], b: [f64; 3]) -> f64 {
    dot(sub(a, b), sub(a, b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::from_manifold;

    #[test]
    fn voxel_fallback_produces_manifold_cavity_consistent_with_wall() {
        let original = Manifold::sphere(20.0, 256);
        let mesh = from_manifold(&original, "test sphere").unwrap();
        let inner = voxel_inner_offset(&mesh, 4.0).unwrap();
        check_manifold(&inner, "voxel inner").unwrap();
        let inner_volume = inner.volume();
        let min_expected = 4.0 / 3.0 * std::f64::consts::PI * 15.0_f64.powi(3);
        let max_expected = 4.0 / 3.0 * std::f64::consts::PI * 16.0_f64.powi(3);
        assert!(
            inner_volume > min_expected && inner_volume < max_expected,
            "inner_volume={inner_volume}, expected ({min_expected}, {max_expected})"
        );
        let mesh_gl = inner.get_mesh_glp::<f32, u32>(-1);
        for i in 0..mesh_gl.vert_properties.len() / 3 {
            let v = mesh_gl.get_vert_pos(i);
            let radius = f64::from(v[0])
                .hypot(f64::from(v[1]))
                .hypot(f64::from(v[2]));
            assert!(
                radius <= 16.05,
                "cavity vertex radius {radius} exceeds 16.05 mm"
            );
        }
    }

    #[test]
    fn voxel_fallback_rejects_model_thinner_than_wall() {
        let thin = from_manifold(&Manifold::sphere(1.0, 32), "thin sphere").unwrap();
        let error = match voxel_inner_offset(&thin, 2.0) {
            Err(error) => error,
            Ok(_) => panic!("thin sphere unexpectedly produced a cavity"),
        };
        let message = error.to_string();
        assert!(message.contains("too thin"), "{message}");
        assert!(message.contains('2'), "{message}");
    }
}
