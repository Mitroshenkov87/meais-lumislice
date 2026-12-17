#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeasurementKind {
    PointPoint,
    PointPlane,
    PlanePlane,
}

impl MeasurementKind {
    pub const ALL: [Self; 3] = [Self::PointPoint, Self::PointPlane, Self::PlanePlane];
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceSample {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub model_id: Option<crate::scene::ModelId>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MeasurementValue {
    PointPoint {
        distance_mm: f32,
        delta: [f32; 3],
    },
    PointPlane {
        distance_mm: f32,
        projected: [f32; 3],
    },
    PlanePlane {
        angle_degrees: f32,
        distance_mm: Option<f32>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeasurementResult {
    pub value: MeasurementValue,
    pub ruler: Option<([f32; 3], [f32; 3])>,
}

#[derive(Clone, Debug, Default)]
pub struct Measurement {
    kind: Option<MeasurementKind>,
    samples: Vec<SurfaceSample>,
}

impl Measurement {
    pub fn kind(&self) -> Option<MeasurementKind> {
        self.kind
    }

    pub fn set_kind(&mut self, kind: Option<MeasurementKind>) {
        if self.kind != kind {
            self.kind = kind;
            self.samples.clear();
        }
    }

    pub fn active(&self) -> bool {
        self.kind.is_some()
    }

    pub fn samples(&self) -> &[SurfaceSample] {
        &self.samples
    }

    pub fn push(&mut self, sample: SurfaceSample) -> bool {
        if self.kind.is_none()
            || self.samples.len() >= 2
            || !sample
                .position
                .iter()
                .chain(sample.normal.iter())
                .all(|value| value.is_finite())
            || length(sample.normal) <= f32::EPSILON
        {
            return false;
        }
        self.samples.push(SurfaceSample {
            position: sample.position,
            normal: normalize(sample.normal),
            model_id: sample.model_id,
        });
        true
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }

    pub fn result(&self) -> Option<MeasurementResult> {
        let [first, second] = self.samples.as_slice() else {
            return None;
        };
        match self.kind? {
            MeasurementKind::PointPoint => {
                let delta = sub(second.position, first.position);
                Some(MeasurementResult {
                    value: MeasurementValue::PointPoint {
                        distance_mm: length(delta),
                        delta,
                    },
                    ruler: Some((first.position, second.position)),
                })
            }
            MeasurementKind::PointPlane => {
                let normal = normalize(second.normal);
                let signed = dot(sub(first.position, second.position), normal);
                let projected = sub(first.position, scale(normal, signed));
                Some(MeasurementResult {
                    value: MeasurementValue::PointPlane {
                        distance_mm: signed.abs(),
                        projected,
                    },
                    ruler: Some((first.position, projected)),
                })
            }
            MeasurementKind::PlanePlane => {
                let first_normal = normalize(first.normal);
                let second_normal = normalize(second.normal);
                let alignment = dot(first_normal, second_normal).abs().clamp(0.0, 1.0);
                let angle_degrees = alignment.acos().to_degrees();
                let signed = dot(sub(second.position, first.position), first_normal);
                let parallel = angle_degrees <= 0.1;
                Some(MeasurementResult {
                    value: MeasurementValue::PlanePlane {
                        angle_degrees,
                        distance_mm: parallel.then_some(signed.abs()),
                    },
                    ruler: parallel.then_some((
                        first.position,
                        add(first.position, scale(first_normal, signed)),
                    )),
                })
            }
        }
    }
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|axis| a[axis] + b[axis])
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|axis| a[axis] - b[axis])
}

fn scale(value: [f32; 3], factor: f32) -> [f32; 3] {
    value.map(|component| component * factor)
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|axis| a[axis] * b[axis]).sum()
}

fn length(value: [f32; 3]) -> f32 {
    dot(value, value).sqrt()
}

fn normalize(value: [f32; 3]) -> [f32; 3] {
    scale(value, 1.0 / length(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(position: [f32; 3], normal: [f32; 3]) -> SurfaceSample {
        SurfaceSample {
            position,
            normal,
            model_id: None,
        }
    }

    fn measured(kind: MeasurementKind, samples: &[SurfaceSample]) -> MeasurementResult {
        let mut measurement = Measurement::default();
        measurement.set_kind(Some(kind));
        for sample in samples {
            assert!(measurement.push(*sample));
        }
        measurement.result().unwrap()
    }

    #[test]
    fn point_point_distance_and_delta_use_world_coordinates() {
        let result = measured(
            MeasurementKind::PointPoint,
            &[
                sample([2.0, 3.0, 5.0], [0.0, 0.0, 1.0]),
                sample([5.0, 7.0, 17.0], [1.0, 0.0, 0.0]),
            ],
        );
        assert_eq!(
            result.value,
            MeasurementValue::PointPoint {
                distance_mm: 13.0,
                delta: [3.0, 4.0, 12.0]
            }
        );
        assert_eq!(result.ruler, Some(([2.0, 3.0, 5.0], [5.0, 7.0, 17.0])));
    }

    #[test]
    fn point_plane_returns_perpendicular_distance_and_projection() {
        let result = measured(
            MeasurementKind::PointPlane,
            &[
                sample([2.0, 3.0, 8.0], [0.0; 3].map(|_| 1.0)),
                sample([0.0, 0.0, 2.0], [0.0, 0.0, 2.0]),
            ],
        );
        let MeasurementValue::PointPlane {
            distance_mm,
            projected,
        } = result.value
        else {
            panic!("wrong result")
        };
        assert!((distance_mm - 6.0).abs() < 1.0e-5);
        assert_eq!(projected, [2.0, 3.0, 2.0]);
        assert_eq!(result.ruler, Some(([2.0, 3.0, 8.0], projected)));
    }

    #[test]
    fn plane_plane_reports_angle_and_parallel_separation() {
        let parallel = measured(
            MeasurementKind::PlanePlane,
            &[
                sample([0.0, 0.0, 2.0], [0.0, 0.0, 1.0]),
                sample([5.0, 3.0, 9.0], [0.0, 0.0, -1.0]),
            ],
        );
        assert_eq!(
            parallel.value,
            MeasurementValue::PlanePlane {
                angle_degrees: 0.0,
                distance_mm: Some(7.0)
            }
        );
        assert_eq!(parallel.ruler, Some(([0.0, 0.0, 2.0], [0.0, 0.0, 9.0])));

        let angled = measured(
            MeasurementKind::PlanePlane,
            &[
                sample([0.0; 3], [1.0, 0.0, 0.0]),
                sample([0.0; 3], [0.0, 1.0, 0.0]),
            ],
        );
        assert_eq!(
            angled.value,
            MeasurementValue::PlanePlane {
                angle_degrees: 90.0,
                distance_mm: None
            }
        );
        assert_eq!(angled.ruler, None);
    }

    #[test]
    fn changing_mode_or_clearing_discards_old_picks() {
        let mut measurement = Measurement::default();
        measurement.set_kind(Some(MeasurementKind::PointPoint));
        assert!(measurement.push(sample([0.0; 3], [0.0, 0.0, 1.0])));
        assert_eq!(measurement.samples().len(), 1);
        assert!(measurement.result().is_none());
        measurement.set_kind(Some(MeasurementKind::PlanePlane));
        assert!(measurement.samples().is_empty());
        measurement.push(sample([0.0; 3], [0.0, 0.0, 1.0]));
        measurement.clear();
        assert!(measurement.samples().is_empty());
        assert!(!measurement.push(sample([0.0; 3], [0.0; 3])));
    }
}
