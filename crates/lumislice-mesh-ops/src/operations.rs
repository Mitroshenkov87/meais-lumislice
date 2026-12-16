use crate::{check_manifold, from_manifold, to_manifold};
use lumislice_core::{Error, Result};
use lumislice_slice::Mesh;
use manifold_rust::linalg::Vec3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BooleanOperation {
    Union,
    Difference,
    Intersection,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane {
    pub point: [f32; 3],
    pub normal: [f32; 3],
}

impl Plane {
    pub fn new(point: [f32; 3], normal: [f32; 3]) -> Self {
        Self { point, normal }
    }

    fn normal_and_offset(self) -> Result<(Vec3, f64)> {
        if !self
            .point
            .iter()
            .chain(self.normal.iter())
            .all(|value| value.is_finite())
        {
            return Err(Error::Invalid(
                "plane point and normal must be finite".into(),
            ));
        }
        let length = self
            .normal
            .iter()
            .map(|value| f64::from(*value) * f64::from(*value))
            .sum::<f64>()
            .sqrt();
        if length <= f64::EPSILON {
            return Err(Error::Invalid("plane normal must not be zero".into()));
        }
        let normal = self.normal.map(|value| f64::from(value) / length);
        let offset = (0..3)
            .map(|axis| normal[axis] * f64::from(self.point[axis]))
            .sum();
        Ok((Vec3::new(normal[0], normal[1], normal[2]), offset))
    }
}

#[derive(Clone, Debug)]
pub struct SplitMesh {
    pub positive: Mesh,
    pub negative: Mesh,
}

pub fn boolean(mesh: &Mesh, operand: &Mesh, operation: BooleanOperation) -> Result<Mesh> {
    let mesh = to_manifold(mesh)?;
    let operand = to_manifold(operand)?;
    let label = match operation {
        BooleanOperation::Union => "union",
        BooleanOperation::Difference => "difference",
        BooleanOperation::Intersection => "intersection",
    };
    let result = match operation {
        BooleanOperation::Union => mesh.union(&operand),
        BooleanOperation::Difference => mesh.difference(&operand),
        BooleanOperation::Intersection => mesh.intersection(&operand),
    };
    check_manifold(&result, label)?;
    from_manifold(&result, label)
}

pub fn cut(mesh: &Mesh, plane: Plane) -> Result<Mesh> {
    let (normal, offset) = plane.normal_and_offset()?;
    let mesh = to_manifold(mesh)?;
    let result = mesh.trim_by_plane(normal, offset);
    check_manifold(&result, "plane cut")?;
    from_manifold(&result, "plane cut")
}

pub fn split(mesh: &Mesh, plane: Plane) -> Result<SplitMesh> {
    let (normal, offset) = plane.normal_and_offset()?;
    let mesh = to_manifold(mesh)?;
    let (positive, negative) = mesh.split_by_plane(normal, offset);
    check_manifold(&positive, "positive plane split")?;
    check_manifold(&negative, "negative plane split")?;
    Ok(SplitMesh {
        positive: from_manifold(&positive, "positive plane split")?,
        negative: from_manifold(&negative, "negative plane split")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(size: f32, offset: [f32; 3]) -> Mesh {
        let point = |x: f32, y: f32, z: f32| {
            [
                x * size + offset[0],
                y * size + offset[1],
                z * size + offset[2],
            ]
        };
        let a = point(0.0, 0.0, 0.0);
        let b = point(1.0, 0.0, 0.0);
        let c = point(1.0, 1.0, 0.0);
        let d = point(0.0, 1.0, 0.0);
        let e = point(0.0, 0.0, 1.0);
        let f = point(1.0, 0.0, 1.0);
        let g = point(1.0, 1.0, 1.0);
        let h = point(0.0, 1.0, 1.0);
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

    fn volume(mesh: &Mesh) -> f64 {
        to_manifold(mesh).unwrap().volume()
    }

    #[test]
    fn boolean_volumes_match_overlapping_cubes() {
        let a = cube(10.0, [0.0; 3]);
        let b = cube(10.0, [5.0, 0.0, 0.0]);
        for (operation, expected) in [
            (BooleanOperation::Union, 1500.0),
            (BooleanOperation::Difference, 500.0),
            (BooleanOperation::Intersection, 500.0),
        ] {
            let result = boolean(&a, &b, operation).unwrap();
            assert!((volume(&result) - expected).abs() < 0.001, "{operation:?}");
        }
    }

    #[test]
    fn arbitrary_plane_splits_volume_and_cut_keeps_the_normal_side() {
        let mesh = cube(10.0, [0.0; 3]);
        let plane = Plane::new([5.0, 5.0, 2.0], [1.0, 1.0, 0.0]);
        let parts = split(&mesh, plane).unwrap();
        assert!((volume(&parts.positive) - 500.0).abs() < 0.001);
        assert!((volume(&parts.negative) - 500.0).abs() < 0.001);
        assert!((volume(&parts.positive) + volume(&parts.negative) - 1000.0).abs() < 0.001);
        let kept = cut(&mesh, plane).unwrap();
        assert!((volume(&kept) - 500.0).abs() < 0.001);
        assert!(kept
            .tris
            .iter()
            .flatten()
            .all(|point| point[0] + point[1] >= 9.999));
    }

    #[test]
    fn empty_and_non_intersecting_results_are_errors() {
        let a = cube(2.0, [0.0; 3]);
        let b = cube(2.0, [5.0, 0.0, 0.0]);
        assert!(boolean(&a, &b, BooleanOperation::Intersection).is_err());
        assert!(cut(&a, Plane::new([10.0, 0.0, 0.0], [1.0, 0.0, 0.0])).is_err());
        assert!(split(&a, Plane::new([10.0, 0.0, 0.0], [1.0, 0.0, 0.0])).is_err());
    }

    #[test]
    fn malformed_open_and_invalid_plane_inputs_are_rejected() {
        let mut open = cube(2.0, [0.0; 3]);
        open.tris.pop();
        let valid = cube(2.0, [0.0; 3]);
        assert!(boolean(&open, &valid, BooleanOperation::Union).is_err());
        assert!(boolean(&valid, &open, BooleanOperation::Union).is_err());
        assert!(cut(&open, Plane::new([1.0; 3], [0.0, 0.0, 1.0])).is_err());
        assert!(split(&open, Plane::new([1.0; 3], [0.0, 0.0, 1.0])).is_err());
        assert!(cut(&valid, Plane::new([0.0; 3], [0.0; 3])).is_err());
        assert!(cut(&valid, Plane::new([f32::NAN; 3], [0.0, 0.0, 1.0])).is_err());
    }
}
