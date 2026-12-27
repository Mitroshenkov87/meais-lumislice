use crate::{
    automatic_drain_holes, check_manifold, directed_drain_cylinder, drain_holes, from_manifold,
    to_manifold, DirectedDrainHole,
};
use lumislice_core::{Error, Result};
use lumislice_slice::Mesh;
use manifold_rust::{linalg::Vec3, manifold::Manifold, types::OpType};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HollowingOptions {
    pub wall_thickness_mm: f32,
    pub infill_density_percent: f32,
    pub infill_pattern: lumislice_core::LatticePattern,
    /// Zero selects automatic spacing from density and the geometry budget.
    pub infill_cell_size_mm: f32,
    pub drain: bool,
    pub drain_hole_diameter_mm: f32,
}

impl Default for HollowingOptions {
    fn default() -> Self {
        Self {
            wall_thickness_mm: crate::DEFAULT_WALL_THICKNESS_MM,
            infill_density_percent: 0.0,
            infill_pattern: lumislice_core::LatticePattern::ThreeAxis,
            infill_cell_size_mm: 0.0,
            drain: false,
            drain_hole_diameter_mm: crate::DEFAULT_DRAIN_HOLE_DIAMETER_MM,
        }
    }
}

pub fn hollow_with_options(mesh: &Mesh, options: HollowingOptions) -> Result<Mesh> {
    if !options.wall_thickness_mm.is_finite() || options.wall_thickness_mm <= 0.0 {
        return Err(Error::Invalid(
            "wall thickness must be a finite number greater than zero".into(),
        ));
    }
    if !options.infill_density_percent.is_finite()
        || !(0.0..=100.0).contains(&options.infill_density_percent)
    {
        return Err(Error::Invalid(
            "infill density must be between 0 and 100 percent".into(),
        ));
    }

    if !options.infill_cell_size_mm.is_finite() || options.infill_cell_size_mm < 0.0 {
        return Err(Error::Invalid(
            "infill cell size must be zero for automatic spacing or a positive finite value".into(),
        ));
    }

    let original = to_manifold(mesh)?;
    let inner = inner_offset(&original, mesh, f64::from(options.wall_thickness_mm))?;
    let shell = original.difference(&inner);
    check_manifold(&shell, "hollowing")?;
    let shell_mesh = from_manifold(&shell, "hollowing")?;
    let holes = if options.drain {
        automatic_drain_holes(&shell_mesh, options.drain_hole_diameter_mm)
    } else {
        Vec::new()
    };
    let directed: Vec<_> = holes
        .iter()
        .map(|hole| {
            DirectedDrainHole::new(
                [
                    hole.center_xy[0],
                    hole.center_xy[1],
                    (hole.z_min + hole.z_max) * 0.5,
                ],
                [0.0, 0.0, 1.0],
                hole.z_max - hole.z_min,
            )
        })
        .collect();
    let mut result = if options.drain {
        to_manifold(&drain_holes(
            &shell_mesh,
            options.drain_hole_diameter_mm,
            &holes,
        )?)?
    } else {
        shell
    };

    if options.infill_density_percent > 0.0 {
        let mut lattice = lattice(
            mesh,
            options.infill_density_percent,
            options.infill_pattern,
            options.infill_cell_size_mm,
        )?
        .intersection(&original);
        for hole in &directed {
            lattice = lattice.difference(&directed_drain_cylinder(
                hole,
                options.drain_hole_diameter_mm,
            )?);
        }
        check_manifold(&lattice, "lattice infill")?;
        if !lattice.is_empty() {
            result = result.union(&lattice);
            check_manifold(&result, "hollow shell and lattice union")?;
        }
    }
    from_manifold(&result, "hollowing and infill")
}

const LARGE_MESH_TRIANGLE_THRESHOLD: usize = 100_000;

pub(crate) fn inner_offset(
    original: &Manifold,
    mesh: &Mesh,
    wall_thickness_mm: f64,
) -> Result<Manifold> {
    if mesh.tris.len() <= LARGE_MESH_TRIANGLE_THRESHOLD {
        let inner = original.minkowski_difference(&Manifold::sphere(wall_thickness_mm, 32));
        check_manifold(&inner, "inner offset")?;
        return Ok(inner);
    }
    large_mesh_inner_offset(original, mesh, wall_thickness_mm)
}

fn large_mesh_inner_offset(
    original: &Manifold,
    mesh: &Mesh,
    wall_thickness_mm: f64,
) -> Result<Manifold> {
    match simplified_inner_offset(original, wall_thickness_mm) {
        Ok(inner) => Ok(inner),
        Err(fast_error) => {
            crate::voxel_offset::voxel_inner_offset(mesh, wall_thickness_mm).map_err(
                |voxel_error| {
                    Error::Invalid(format!(
                        "large-mesh inner offset failed for wall of {wall_thickness_mm} mm: simplified offset failed ({fast_error}); voxel fallback failed ({voxel_error})"
                    ))
                },
            )
        }
    }
}

fn simplified_inner_offset(original: &Manifold, wall_thickness_mm: f64) -> Result<Manifold> {
    let tolerance = wall_thickness_mm * 0.1;
    let simplified = original.simplify(tolerance);
    check_manifold(&simplified, "simplified inner offset source")?;
    let erode_radius = wall_thickness_mm + tolerance;
    let segments = 12;
    let unit_mesh = from_manifold(&Manifold::sphere(1.0, segments), "offset sphere")?;
    let inradius = unit_mesh
        .tris
        .iter()
        .map(|triangle| {
            let a = triangle[0].map(f64::from);
            let b = triangle[1].map(f64::from);
            let c = triangle[2].map(f64::from);
            let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let normal = [
                ab[1] * ac[2] - ab[2] * ac[1],
                ab[2] * ac[0] - ab[0] * ac[2],
                ab[0] * ac[1] - ab[1] * ac[0],
            ];
            let length = normal.iter().map(|value| value * value).sum::<f64>().sqrt();
            ((normal[0] * a[0] + normal[1] * a[1] + normal[2] * a[2]) / length).abs()
        })
        .fold(f64::INFINITY, f64::min);
    if !inradius.is_finite() || inradius <= 0.0 {
        return Err(Error::Invalid(
            "offset sphere inradius must be positive and finite".into(),
        ));
    }
    let sphere_radius = erode_radius / inradius * (1.0 + 1.0e-4);
    let inner = simplified.minkowski_difference(&Manifold::sphere(sphere_radius, segments));
    check_manifold(&inner, "inner offset")?;
    if inner.is_empty() || inner.volume() <= 0.0 {
        return Err(Error::Invalid(format!(
            "inner offset produced an empty solid for a wall of {wall_thickness_mm} mm"
        )));
    }
    Ok(inner)
}

fn lattice(
    mesh: &Mesh,
    density_percent: f32,
    pattern: lumislice_core::LatticePattern,
    cell_size_mm: f32,
) -> Result<Manifold> {
    let (lo, hi) = mesh.bounds();
    let size = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
    if size.iter().any(|value| !value.is_finite() || *value <= 0.0) {
        return Err(Error::Invalid(
            "lattice infill requires finite, nonempty model bounds".into(),
        ));
    }
    if cell_size_mm > 0.0 && cell_size_mm < 0.5 {
        return Err(Error::Invalid(
            "explicit infill cell size must be at least 0.5 mm".into(),
        ));
    }
    let base_radius = 0.35_f32;
    let fraction = density_percent / 100.0;
    let density_spacing = base_radius * (3.0 * std::f32::consts::PI / fraction.max(0.01)).sqrt();
    let footprint = size[0] * size[1] + size[0] * size[2] + size[1] * size[2];
    let budget_spacing = (3.0 * footprint / 2400.0).sqrt();
    let (radius, spacing) = if cell_size_mm > 0.0 {
        (
            (base_radius * (fraction / 0.3).sqrt()).clamp(0.02, cell_size_mm / 2.1),
            cell_size_mm,
        )
    } else if budget_spacing > density_spacing {
        (
            budget_spacing * (fraction / (3.0 * std::f32::consts::PI)).sqrt(),
            budget_spacing,
        )
    } else {
        (base_radius, density_spacing)
    };
    let spacing = spacing.max(radius * 2.1);
    let xs = grid_positions(lo[0], hi[0], spacing);
    let ys = grid_positions(lo[1], hi[1], spacing);
    let zs = grid_positions(lo[2], hi[2], spacing);
    let cells = xs.len().saturating_mul(ys.len()).saturating_mul(zs.len());
    if cells > 2_000 {
        return Err(Error::Invalid(
            "infill cell size produces too many cells; increase the cell size".into(),
        ));
    }
    let struts = match pattern {
        lumislice_core::LatticePattern::ThreeAxis => {
            three_axis_struts(lo, hi, &xs, &ys, &zs, radius)
        }
        lumislice_core::LatticePattern::Bcc => bcc_struts(lo, hi, &xs, &ys, &zs, spacing, radius),
        lumislice_core::LatticePattern::Fcc => fcc_struts(lo, hi, &xs, &ys, &zs, spacing, radius),
    };
    if struts.is_empty() {
        return Err(Error::Invalid("lattice infill produced no struts".into()));
    }
    Ok(Manifold::batch_boolean(&struts, OpType::Add))
}

fn three_axis_struts(
    lo: [f32; 3],
    hi: [f32; 3],
    xs: &[f32],
    ys: &[f32],
    zs: &[f32],
    radius: f32,
) -> Vec<Manifold> {
    let mut struts =
        Vec::with_capacity(xs.len() * ys.len() + xs.len() * zs.len() + ys.len() * zs.len());
    for &x in xs {
        for &y in ys {
            struts.push(strut([x, y, lo[2]], [x, y, hi[2]], radius));
        }
    }
    for &x in xs {
        for &z in zs {
            struts.push(strut([x, lo[1], z], [x, hi[1], z], radius));
        }
    }
    for &y in ys {
        for &z in zs {
            struts.push(strut([lo[0], y, z], [hi[0], y, z], radius));
        }
    }
    struts
}

fn bcc_struts(
    lo: [f32; 3],
    hi: [f32; 3],
    xs: &[f32],
    ys: &[f32],
    zs: &[f32],
    spacing: f32,
    radius: f32,
) -> Vec<Manifold> {
    let mut struts = Vec::with_capacity(xs.len() * ys.len() * zs.len() * 8);
    for &x in xs {
        for &y in ys {
            for &z in zs {
                for sx in [-0.5, 0.5] {
                    for sy in [-0.5, 0.5] {
                        for sz in [-0.5, 0.5] {
                            let end = [
                                (x + sx * spacing).clamp(lo[0], hi[0]),
                                (y + sy * spacing).clamp(lo[1], hi[1]),
                                (z + sz * spacing).clamp(lo[2], hi[2]),
                            ];
                            struts.push(strut([x, y, z], end, radius));
                        }
                    }
                }
            }
        }
    }
    struts
}

fn fcc_struts(
    lo: [f32; 3],
    hi: [f32; 3],
    xs: &[f32],
    ys: &[f32],
    zs: &[f32],
    spacing: f32,
    radius: f32,
) -> Vec<Manifold> {
    let mut struts = Vec::with_capacity(xs.len() * ys.len() * zs.len() * 24);
    for &x in xs {
        for &y in ys {
            for &z in zs {
                let corner = [
                    (x - spacing * 0.5).clamp(lo[0], hi[0]),
                    (y - spacing * 0.5).clamp(lo[1], hi[1]),
                    (z - spacing * 0.5).clamp(lo[2], hi[2]),
                ];
                let opposite = [
                    (x + spacing * 0.5).clamp(lo[0], hi[0]),
                    (y + spacing * 0.5).clamp(lo[1], hi[1]),
                    (z + spacing * 0.5).clamp(lo[2], hi[2]),
                ];
                for axis in 0..3 {
                    for fixed in [corner, opposite] {
                        let mut center = corner;
                        center[axis] = fixed[axis];
                        center[(axis + 1) % 3] =
                            (corner[(axis + 1) % 3] + opposite[(axis + 1) % 3]) * 0.5;
                        center[(axis + 2) % 3] =
                            (corner[(axis + 2) % 3] + opposite[(axis + 2) % 3]) * 0.5;
                        for flip_first in [false, true] {
                            for flip_second in [false, true] {
                                let mut end = center;
                                end[(axis + 1) % 3] = if flip_first {
                                    opposite[(axis + 1) % 3]
                                } else {
                                    corner[(axis + 1) % 3]
                                };
                                end[(axis + 2) % 3] = if flip_second {
                                    opposite[(axis + 2) % 3]
                                } else {
                                    corner[(axis + 2) % 3]
                                };
                                struts.push(strut(center, end, radius));
                            }
                        }
                    }
                }
            }
        }
    }
    struts
}

fn grid_positions(lo: f32, hi: f32, spacing: f32) -> Vec<f32> {
    let count = ((hi - lo) / spacing).floor().max(1.0) as usize;
    (0..count)
        .map(|index| lo + (index as f32 + 0.5) * (hi - lo) / count as f32)
        .collect()
}

fn strut(start: [f32; 3], end: [f32; 3], radius: f32) -> Manifold {
    let length = (0..3)
        .map(|axis| (end[axis] - start[axis]).powi(2))
        .sum::<f32>()
        .sqrt();
    let direction = end.map(f64::from);
    let delta = [
        direction[0] - f64::from(start[0]),
        direction[1] - f64::from(start[1]),
        direction[2] - f64::from(start[2]),
    ];
    let yaw = delta[1].atan2(delta[0]).to_degrees();
    let pitch = (delta[2] / f64::from(length))
        .clamp(-1.0, 1.0)
        .acos()
        .to_degrees();
    Manifold::cylinder_centered(
        f64::from(length),
        f64::from(radius),
        f64::from(radius),
        16,
        true,
    )
    .rotate(0.0, pitch, yaw)
    .translate(Vec3::new(
        f64::from((start[0] + end[0]) * 0.5),
        f64::from((start[1] + end[1]) * 0.5),
        f64::from((start[2] + end[2]) * 0.5),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{analyze_suction, drain_holes_directed};

    fn cube(size: f32) -> Mesh {
        let v = [
            [0.0, 0.0, 0.0],
            [size, 0.0, 0.0],
            [size, size, 0.0],
            [0.0, size, 0.0],
            [0.0, 0.0, size],
            [size, 0.0, size],
            [size, size, size],
            [0.0, size, size],
        ];
        let quad =
            |a: usize, b: usize, c: usize, d: usize| vec![[v[a], v[b], v[c]], [v[a], v[c], v[d]]];
        let mut tris = Vec::new();
        tris.extend(quad(0, 3, 2, 1));
        tris.extend(quad(4, 5, 6, 7));
        tris.extend(quad(0, 1, 5, 4));
        tris.extend(quad(1, 2, 6, 5));
        tris.extend(quad(2, 3, 7, 6));
        tris.extend(quad(3, 0, 4, 7));
        Mesh { tris }
    }

    #[test]
    fn large_mesh_inner_offset_keeps_at_least_requested_wall() {
        let mesh = cube(10.0);
        let original = to_manifold(&mesh).unwrap();
        let wall = 2.0_f64;
        let inner = large_mesh_inner_offset(&original, &mesh, wall).unwrap();
        let inner_mesh = from_manifold(&inner, "test inner offset").unwrap();
        let (lo, hi) = inner_mesh.bounds();
        for axis in 0..3 {
            assert!(lo[axis] >= wall as f32 - 1.0e-3, "inner lo {lo:?}");
            assert!(hi[axis] <= 10.0 - wall as f32 + 1.0e-3, "inner hi {hi:?}");
        }
        let inner_volume = inner.volume();
        assert!(
            inner_volume > 1.0 && inner_volume < 6.0_f64.powi(3),
            "{inner_volume}"
        );
        let shell = original.difference(&inner);
        check_manifold(&shell, "test large-mesh shell").unwrap();
        let shell_volume = shell.volume();
        assert!(shell_volume > original.volume() - 6.0_f64.powi(3) - 1.0);
        assert!(shell_volume < original.volume());
    }

    #[test]
    fn large_mesh_inner_offset_falls_back_when_simplify_breaks_normals() {
        let original = Manifold::sphere(20.0, 256);
        let mesh = from_manifold(&original, "test sphere").unwrap();
        assert_eq!(mesh.tris.len(), 32_768);
        let simplified = original.simplify(0.2);
        assert!(
            check_manifold(&simplified, "simplified source").is_err(),
            "sphere simplify(0.2) must reproduce the broken-normals source"
        );

        let inner = large_mesh_inner_offset(&original, &mesh, 2.0).unwrap();
        check_manifold(&inner, "fallback inner").unwrap();
        let shell = original.difference(&inner);
        check_manifold(&shell, "fallback shell").unwrap();
        let original_volume = original.volume();
        let inner_volume = inner.volume();
        assert!(inner_volume > 0.0 && inner_volume < original_volume);
        let inner_sphere_volume = 4.0 / 3.0 * std::f64::consts::PI * 18.0_f64.powi(3);
        let shell_volume = shell.volume();
        assert!(shell_volume < original_volume);
        assert!(
            shell_volume > original_volume - inner_sphere_volume - 20.0,
            "shell_volume={shell_volume}, lower_bound={}",
            original_volume - inner_sphere_volume
        );
        let ideal_shell_volume =
            4.0 / 3.0 * std::f64::consts::PI * (20.0_f64.powi(3) - 18.0_f64.powi(3));
        assert!(
            shell_volume >= ideal_shell_volume - 150.0,
            "shell_volume={shell_volume}, ideal_shell_volume={ideal_shell_volume}"
        );
    }

    #[test]
    fn large_mesh_inner_offset_fails_loudly_when_model_is_too_thin() {
        let original = Manifold::sphere(1.5, 64);
        let mesh = from_manifold(&original, "thin sphere").unwrap();
        let error = match large_mesh_inner_offset(&original, &mesh, 5.0) {
            Err(error) => error.to_string(),
            Ok(_) => panic!("too-thin model unexpectedly produced an inner offset"),
        };
        assert!(error.contains("too thin"), "{error}");
        assert!(error.contains("voxel fallback failed"), "{error}");
    }

    #[test]
    fn nonempty_infill_adds_volume_and_density_changes_it() {
        let cube = cube(10.0);
        let empty = hollow_with_options(&cube, HollowingOptions::default()).unwrap();
        let light = hollow_with_options(
            &cube,
            HollowingOptions {
                infill_density_percent: 15.0,
                ..HollowingOptions::default()
            },
        )
        .unwrap();
        let dense = hollow_with_options(
            &cube,
            HollowingOptions {
                infill_density_percent: 55.0,
                ..HollowingOptions::default()
            },
        )
        .unwrap();
        let empty_volume = to_manifold(&empty).unwrap().volume();
        let light_volume = to_manifold(&light).unwrap().volume();
        let dense_volume = to_manifold(&dense).unwrap().volume();
        assert!(light_volume > empty_volume);
        assert!(dense_volume > light_volume);
        assert!(light.tris.len() > empty.tris.len());
    }

    #[test]
    fn bcc_and_fcc_patterns_add_open_infill_and_validate_cell_size() {
        let cube = cube(10.0);
        let empty = hollow_with_options(
            &cube,
            HollowingOptions {
                drain: true,
                ..HollowingOptions::default()
            },
        )
        .unwrap();
        let empty_volume = to_manifold(&empty).unwrap().volume();
        for pattern in [
            lumislice_core::LatticePattern::Bcc,
            lumislice_core::LatticePattern::Fcc,
        ] {
            let infill = hollow_with_options(
                &cube,
                HollowingOptions {
                    infill_density_percent: 20.0,
                    infill_pattern: pattern,
                    infill_cell_size_mm: 4.0,
                    drain: true,
                    ..HollowingOptions::default()
                },
            )
            .unwrap();
            assert!(to_manifold(&infill).unwrap().volume() > empty_volume);
            assert!(!analyze_suction(&infill).has_suction_risk());
        }
        assert!(hollow_with_options(
            &cube,
            HollowingOptions {
                infill_density_percent: 20.0,
                infill_cell_size_mm: 0.1,
                ..HollowingOptions::default()
            }
        )
        .is_err());
    }

    #[test]
    fn drained_infill_preserves_the_vertical_channel() {
        let cube = cube(10.0);
        let shell = hollow_with_options(
            &cube,
            HollowingOptions {
                drain: true,
                ..HollowingOptions::default()
            },
        )
        .unwrap();
        let drained = hollow_with_options(
            &cube,
            HollowingOptions {
                infill_density_percent: 30.0,
                drain: true,
                ..HollowingOptions::default()
            },
        )
        .unwrap();
        assert!(!analyze_suction(&drained).has_suction_risk());
        let shell_volume = to_manifold(&shell).unwrap().volume();
        let infill_volume = to_manifold(&drained).unwrap().volume();
        assert!(infill_volume > shell_volume);
        assert!(infill_volume < to_manifold(&cube).unwrap().volume());
    }

    #[test]
    fn arbitrary_direction_drain_reopens_a_sealed_cavity() {
        let shell = hollow_with_options(&cube(10.0), HollowingOptions::default()).unwrap();
        assert_eq!(analyze_suction(&shell).sealed_cavities.len(), 1);
        let drained = drain_holes_directed(
            &shell,
            3.0,
            &[DirectedDrainHole::new(
                [1.0, 5.0, 5.0],
                [1.0, 0.0, 0.0],
                6.0,
            )],
        )
        .unwrap();
        assert!(!analyze_suction(&drained).has_suction_risk());
        assert!(to_manifold(&drained).unwrap().volume() < to_manifold(&shell).unwrap().volume());
    }

    #[test]
    fn diagonal_drain_reopens_a_sealed_cavity() {
        let shell = hollow_with_options(&cube(10.0), HollowingOptions::default()).unwrap();
        let direction = [1.0, 0.0, -1.0];
        let drained = drain_holes_directed(
            &shell,
            3.0,
            &[DirectedDrainHole::new([1.0, 5.0, 5.0], direction, 8.0)],
        )
        .unwrap();
        assert!(!analyze_suction(&drained).has_suction_risk());
    }
}
