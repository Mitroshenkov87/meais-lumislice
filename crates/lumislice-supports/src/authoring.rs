use crate::ContactPoint;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymmetryAxis {
    X,
    Y,
}

pub fn resample_stroke(
    points: &[[f32; 3]],
    spacing_mm: f32,
    existing: &[[f32; 3]],
) -> Vec<[f32; 3]> {
    if points.is_empty()
        || !spacing_mm.is_finite()
        || spacing_mm <= 0.0
        || points.iter().flatten().any(|value| !value.is_finite())
    {
        return Vec::new();
    }
    let mut accepted = existing.to_vec();
    let mut output = Vec::new();
    let mut last = points[0];
    push_deduped(last, &mut accepted, &mut output, spacing_mm);
    for &end in &points[1..] {
        loop {
            let delta = [end[0] - last[0], end[1] - last[1], end[2] - last[2]];
            let distance = delta.iter().map(|value| value * value).sum::<f32>().sqrt();
            if distance < spacing_mm || distance <= f32::EPSILON {
                break;
            }
            let t = spacing_mm / distance;
            last = [
                last[0] + delta[0] * t,
                last[1] + delta[1] * t,
                last[2] + delta[2] * t,
            ];
            push_deduped(last, &mut accepted, &mut output, spacing_mm);
        }
    }
    output
}

fn push_deduped(
    point: [f32; 3],
    accepted: &mut Vec<[f32; 3]>,
    output: &mut Vec<[f32; 3]>,
    spacing_mm: f32,
) {
    if accepted
        .iter()
        .all(|other| xy_distance_squared(*other, point) >= spacing_mm * spacing_mm * 0.9999)
    {
        accepted.push(point);
        output.push(point);
    }
}

fn xy_distance_squared(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
}

pub fn point_in_contour(point: [f32; 3], contour: &[[f32; 3]]) -> bool {
    if contour.len() < 3 {
        return false;
    }
    let mut inside = false;
    for index in 0..contour.len() {
        let a = contour[index];
        let b = contour[(index + 1) % contour.len()];
        if point_on_segment_xy(point, a, b) {
            return true;
        }
        let crosses = (a[1] > point[1]) != (b[1] > point[1]);
        if crosses {
            let x = (b[0] - a[0]) * (point[1] - a[1]) / (b[1] - a[1]) + a[0];
            if point[0] < x {
                inside = !inside;
            }
        }
    }
    inside
}

fn point_on_segment_xy(point: [f32; 3], a: [f32; 3], b: [f32; 3]) -> bool {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let ap = [point[0] - a[0], point[1] - a[1]];
    let cross = ab[0] * ap[1] - ab[1] * ap[0];
    if cross.abs() > 1.0e-4 {
        return false;
    }
    let dot = ap[0] * ab[0] + ap[1] * ab[1];
    dot >= 0.0 && dot <= ab[0] * ab[0] + ab[1] * ab[1]
}

pub fn contacts_in_contour(
    contacts: impl IntoIterator<Item = ContactPoint>,
    contour: &[[f32; 3]],
) -> Vec<ContactPoint> {
    contacts
        .into_iter()
        .filter(|contact| point_in_contour(contact.position, contour))
        .collect()
}

pub fn mirrored_positions(
    points: &[[f32; 3]],
    axis: SymmetryAxis,
    center_mm: [f32; 2],
) -> Vec<[f32; 3]> {
    let mut output = Vec::with_capacity(points.len() * 2);
    for &point in points {
        push_unique(point, &mut output);
        let mut mirror = point;
        let component = match axis {
            SymmetryAxis::X => 0,
            SymmetryAxis::Y => 1,
        };
        mirror[component] = 2.0 * center_mm[component] - point[component];
        push_unique(mirror, &mut output);
    }
    output
}

fn push_unique(point: [f32; 3], output: &mut Vec<[f32; 3]>) {
    if output
        .iter()
        .all(|other| xy_distance_squared(*other, point) > 1.0e-8)
    {
        output.push(point);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ContactKind;

    #[test]
    fn freehand_spacing_and_existing_contact_dedup_are_stable() {
        let stroke = [[0.0, 0.0, 4.0], [5.0, 0.0, 4.0], [5.0, 5.0, 4.0]];
        let points = resample_stroke(&stroke, 1.0, &[[0.2, 0.0, 8.0]]);
        assert_eq!(points.first(), Some(&[2.0, 0.0, 4.0]));
        assert_eq!(points.len(), 9);
        for pair in points.windows(2) {
            assert!(xy_distance_squared(pair[0], pair[1]) >= 0.999);
        }
        let mut used = vec![[0.2, 0.0, 8.0]];
        used.extend(points.iter().copied());
        assert!(resample_stroke(&stroke, 1.0, &used).is_empty());
    }

    #[test]
    fn contour_includes_boundary_and_interior_but_excludes_outside() {
        let contour = [
            [0.0, 0.0, 3.0],
            [4.0, 0.0, 3.0],
            [4.0, 4.0, 3.0],
            [0.0, 4.0, 3.0],
        ];
        let contact = |x, y| ContactPoint {
            position: [x, y, 3.0],
            kind: ContactKind::Overhang,
        };
        let included = contacts_in_contour(
            [contact(2.0, 2.0), contact(0.0, 2.0), contact(5.0, 2.0)],
            &contour,
        );
        assert_eq!(included.len(), 2);
        assert!(point_in_contour([2.0, 2.0, 9.0], &contour));
        assert!(!point_in_contour([-0.1, 2.0, 3.0], &contour));
    }

    #[test]
    fn symmetry_reflects_the_requested_axis_and_deduplicates_the_plane() {
        let points = [[2.0, 3.0, 4.0], [5.0, 3.0, 4.0]];
        let mirrored = mirrored_positions(&points, SymmetryAxis::X, [5.0, 0.0]);
        assert_eq!(
            mirrored,
            vec![[2.0, 3.0, 4.0], [8.0, 3.0, 4.0], [5.0, 3.0, 4.0]]
        );
        let mirrored_y = mirrored_positions(&points[..1], SymmetryAxis::Y, [0.0, 5.0]);
        assert_eq!(mirrored_y, vec![[2.0, 3.0, 4.0], [2.0, 7.0, 4.0]]);
    }
}
