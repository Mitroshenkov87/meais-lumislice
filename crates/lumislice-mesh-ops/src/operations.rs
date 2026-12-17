use crate::{check_manifold, from_manifold, to_manifold};
use lumislice_core::{Error, Result};
use lumislice_slice::Mesh;
use manifold_rust::{linalg::Vec3, manifold::Manifold};
use std::collections::BTreeMap;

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConnectorKind {
    #[default]
    Pin,
    Dowel,
    Plug,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConnectorOptions {
    pub kind: ConnectorKind,
    pub count: usize,
    pub diameter_mm: f32,
    pub depth_mm: f32,
    pub tolerance_mm: f32,
}

impl Default for ConnectorOptions {
    fn default() -> Self {
        Self {
            kind: ConnectorKind::Pin,
            count: 2,
            diameter_mm: 3.0,
            depth_mm: 4.0,
            tolerance_mm: 0.15,
        }
    }
}

impl ConnectorOptions {
    pub fn validate(self) -> Result<()> {
        if !(1..=16).contains(&self.count) {
            return Err(Error::Invalid(
                "connector count must be from 1 to 16".into(),
            ));
        }
        if !self.diameter_mm.is_finite() || !(0.5..=50.0).contains(&self.diameter_mm) {
            return Err(Error::Invalid(
                "connector diameter must be from 0.5 to 50 mm".into(),
            ));
        }
        if !self.depth_mm.is_finite() || !(0.5..=100.0).contains(&self.depth_mm) {
            return Err(Error::Invalid(
                "connector depth must be from 0.5 to 100 mm".into(),
            ));
        }
        if !self.tolerance_mm.is_finite() || !(0.0..=2.0).contains(&self.tolerance_mm) {
            return Err(Error::Invalid(
                "connector tolerance must be from 0 to 2 mm".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct ConnectedParts {
    pub positive: Mesh,
    pub negative: Mesh,
    pub dowels: Vec<Mesh>,
    pub positions: Vec<[f32; 3]>,
}

pub fn split_with_connectors(
    mesh: &Mesh,
    plane: Plane,
    options: ConnectorOptions,
) -> Result<ConnectedParts> {
    options.validate()?;
    let (normal, offset) = plane.normal_and_offset()?;
    let parts = split(mesh, plane)?;
    let positions = connector_positions(&parts.positive, normal, offset, options)?;
    let mut positive = to_manifold(&parts.positive)?;
    let mut negative = to_manifold(&parts.negative)?;
    let mut dowels = Vec::new();
    for position in positions.iter().copied() {
        let point = Vec3::new(
            f64::from(position[0]),
            f64::from(position[1]),
            f64::from(position[2]),
        );
        let direction = Vec3::new(normal[0], normal[1], normal[2]);
        let radius = f64::from(options.diameter_mm) * 0.5;
        let socket_radius = radius + f64::from(options.tolerance_mm);
        let depth = f64::from(options.depth_mm);
        let (pin, socket, dowel) = match options.kind {
            ConnectorKind::Pin => {
                let center = point - direction * (depth * 0.5);
                let pin = connector_cylinder(center, direction, depth + 1.0, radius, radius);
                let socket = connector_cylinder(
                    center,
                    direction,
                    depth + 2.0,
                    socket_radius,
                    socket_radius,
                );
                (Some(pin), Some(socket), None)
            }
            ConnectorKind::Plug => {
                let center = point - direction * (depth * 0.5);
                let pin = connector_cylinder(center, direction, depth + 1.0, radius * 0.7, radius);
                let socket = connector_cylinder(
                    center,
                    direction,
                    depth + 2.0,
                    socket_radius * 0.7,
                    socket_radius,
                );
                (Some(pin), Some(socket), None)
            }
            ConnectorKind::Dowel => {
                let dowel = connector_cylinder(point, direction, depth * 2.0, radius, radius);
                let socket = connector_cylinder(
                    point,
                    direction,
                    depth * 2.0 + 1.0,
                    socket_radius,
                    socket_radius,
                );
                (None, Some(socket), Some(dowel))
            }
        };
        if let Some(pin) = pin {
            positive = positive.union(&pin);
            check_manifold(&positive, "connector union")?;
        }
        if let Some(socket) = socket {
            negative = negative.difference(&socket);
            if options.kind == ConnectorKind::Dowel {
                positive = positive.difference(&socket);
                check_manifold(&positive, "dowel socket")?;
            }
            check_manifold(&negative, "connector socket")?;
        }
        if let Some(dowel) = dowel {
            dowels.push(from_manifold(&dowel, "dowel")?);
        }
    }
    Ok(ConnectedParts {
        positive: from_manifold(&positive, "connected positive part")?,
        negative: from_manifold(&negative, "connected negative part")?,
        dowels,
        positions,
    })
}

fn connector_cylinder(
    center: Vec3,
    direction: Vec3,
    length: f64,
    negative_radius: f64,
    positive_radius: f64,
) -> Manifold {
    let unit = direction;
    let yaw = unit.y.atan2(unit.x).to_degrees();
    let pitch = unit.z.clamp(-1.0, 1.0).acos().to_degrees();
    Manifold::cylinder_centered(length, negative_radius, positive_radius, 48, true)
        .rotate(0.0, pitch, yaw)
        .translate(center)
}

fn connector_positions(
    positive: &Mesh,
    normal: Vec3,
    offset: f64,
    options: ConnectorOptions,
) -> Result<Vec<[f32; 3]>> {
    let cap: Vec<_> = positive
        .tris
        .iter()
        .filter(|triangle| {
            triangle.iter().all(|point| {
                let distance = (0..3)
                    .map(|axis| normal[axis] * f64::from(point[axis]))
                    .sum::<f64>()
                    - offset;
                distance.abs() <= 0.001
            })
        })
        .collect();
    if cap.is_empty() {
        return Err(Error::Invalid(
            "the cut has no planar face for connectors".into(),
        ));
    }
    let mut edge_counts = BTreeMap::<([i64; 3], [i64; 3]), usize>::new();
    let mut candidates = Vec::with_capacity(cap.len());
    for triangle in cap {
        let center = std::array::from_fn(|axis| {
            (triangle[0][axis] + triangle[1][axis] + triangle[2][axis]) / 3.0
        });
        candidates.push(center);
        for edge in 0..3 {
            let a = position_key(triangle[edge]);
            let b = position_key(triangle[(edge + 1) % 3]);
            *edge_counts
                .entry(if a < b { (a, b) } else { (b, a) })
                .or_default() += 1;
        }
    }
    let boundary: Vec<_> = edge_counts
        .into_iter()
        .filter(|(_, count)| *count == 1)
        .map(|((a, b), _)| (key_position(a), key_position(b)))
        .collect();
    let required_clearance = options.diameter_mm * 0.5 + options.tolerance_mm + 0.1;
    candidates.retain(|candidate| {
        boundary.iter().all(|(start, end)| {
            point_segment_distance(*candidate, *start, *end) >= required_clearance
        })
    });
    if candidates.len() < options.count {
        return Err(Error::Invalid(format!(
            "only {} connector(s) fit the cut face with the requested diameter and tolerance",
            candidates.len()
        )));
    }
    let mut selected = Vec::<[f32; 3]>::new();
    while selected.len() < options.count {
        let next = candidates
            .iter()
            .copied()
            .filter(|candidate| {
                selected
                    .iter()
                    .all(|other| distance(*candidate, *other) >= required_clearance * 2.0)
            })
            .max_by(|left, right| {
                let clearance = |candidate: [f32; 3]| {
                    boundary
                        .iter()
                        .map(|(start, end)| point_segment_distance(candidate, *start, *end))
                        .fold(f32::INFINITY, f32::min)
                };
                clearance(*left)
                    .total_cmp(&clearance(*right))
                    .then_with(|| left[0].total_cmp(&right[0]))
                    .then_with(|| left[1].total_cmp(&right[1]))
                    .then_with(|| left[2].total_cmp(&right[2]))
            })
            .ok_or_else(|| {
                Error::Invalid(
                    "connector positions are too close; reduce count, diameter or tolerance".into(),
                )
            })?;
        selected.push(next);
    }
    Ok(selected)
}

fn position_key(point: [f32; 3]) -> [i64; 3] {
    point.map(|value| (value * 10_000.0).round() as i64)
}

fn key_position(key: [i64; 3]) -> [f32; 3] {
    key.map(|value| value as f32 / 10_000.0)
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3)
        .map(|axis| {
            let delta = a[axis] - b[axis];
            delta * delta
        })
        .sum::<f32>()
        .sqrt()
}

fn point_segment_distance(point: [f32; 3], start: [f32; 3], end: [f32; 3]) -> f32 {
    let segment: [f32; 3] = std::array::from_fn(|axis| end[axis] - start[axis]);
    let length_squared: f32 = segment.iter().map(|value| value * value).sum();
    if length_squared <= f32::EPSILON {
        return distance(point, start);
    }
    let fraction = ((0..3)
        .map(|axis| (point[axis] - start[axis]) * segment[axis])
        .sum::<f32>()
        / length_squared)
        .clamp(0.0, 1.0);
    distance(
        point,
        std::array::from_fn(|axis| start[axis] + segment[axis] * fraction),
    )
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
    fn pins_dowels_and_tapered_plugs_are_manifold_and_respect_fit() {
        for kind in [
            ConnectorKind::Pin,
            ConnectorKind::Dowel,
            ConnectorKind::Plug,
        ] {
            let parts = split_with_connectors(
                &cube(10.0, [0.0; 3]),
                Plane::new([0.0, 0.0, 5.0], [0.0, 0.0, 1.0]),
                ConnectorOptions {
                    kind,
                    count: 2,
                    diameter_mm: 2.0,
                    depth_mm: 3.0,
                    tolerance_mm: 0.1,
                },
            )
            .unwrap();
            assert_eq!(parts.positions.len(), 2);
            to_manifold(&parts.positive).unwrap();
            to_manifold(&parts.negative).unwrap();
            assert!(volume(&parts.negative) < 500.0);
            match kind {
                ConnectorKind::Pin | ConnectorKind::Plug => {
                    assert!(parts.dowels.is_empty());
                    assert!(volume(&parts.positive) > 500.0);
                }
                ConnectorKind::Dowel => {
                    assert_eq!(parts.dowels.len(), 2);
                    assert!(volume(&parts.positive) < 500.0);
                    for dowel in parts.dowels {
                        assert!((volume(&dowel) - std::f64::consts::PI * 6.0).abs() < 0.1);
                    }
                }
            }
        }
    }

    #[test]
    fn connectors_reject_insufficient_cap_clearance_and_bad_options() {
        let mesh = cube(4.0, [0.0; 3]);
        let plane = Plane::new([0.0, 0.0, 2.0], [0.0, 0.0, 1.0]);
        assert!(split_with_connectors(
            &mesh,
            plane,
            ConnectorOptions {
                diameter_mm: 4.0,
                ..ConnectorOptions::default()
            }
        )
        .is_err());
        assert!(split_with_connectors(
            &mesh,
            plane,
            ConnectorOptions {
                tolerance_mm: -0.1,
                ..ConnectorOptions::default()
            }
        )
        .is_err());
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
