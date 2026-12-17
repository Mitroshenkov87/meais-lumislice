//! Fast, deterministic coarse support estimates for orientation search and UI previews.
//!
//! The estimate samples downward-facing triangle centroids and applies the profile's
//! XY spacing. It does not build connected overhang patches, detect layer islands,
//! collision-test support columns, or create solids. Consequently it is linear in the
//! number of input triangles apart from spatial-hash lookups, and its volume is an
//! approximation based on straight pillars, contact tips, and raft rings. Results are
//! ordered by position and do not depend on thread count. Use
//! [`estimate_supports_for_faces`] to restrict the estimate to a face region.

use crate::{
    select_spaced, triangle_centroid, triangle_normal, ContactKind, ContactPoint, SupportProfile,
};
use lumislice_core::{Error, Result};
use lumislice_slice::Mesh;
use rayon::prelude::*;

#[derive(Clone, Debug, PartialEq)]
pub struct SupportEstimate {
    pub contact_count: usize,
    pub support_volume_mm3: f64,
    pub contacts: Vec<ContactPoint>,
}

pub fn estimate_supports(mesh: &Mesh, profile: SupportProfile) -> Result<SupportEstimate> {
    estimate_filtered(mesh, profile, |_| true)
}

pub fn estimate_supports_for_faces(
    mesh: &Mesh,
    profile: SupportProfile,
    face_indices: &[usize],
) -> Result<SupportEstimate> {
    if face_indices.iter().any(|&index| index >= mesh.tris.len()) {
        return Err(Error::Invalid(
            "support estimate face index is outside the mesh".into(),
        ));
    }
    let faces: std::collections::HashSet<usize> = face_indices.iter().copied().collect();
    estimate_filtered(mesh, profile, |index| faces.contains(&index))
}

fn estimate_filtered(
    mesh: &Mesh,
    profile: SupportProfile,
    include: impl Fn(usize) -> bool + Sync,
) -> Result<SupportEstimate> {
    profile.validate()?;
    if mesh.tris.is_empty() || profile.density_percent <= 0.0 {
        return Ok(SupportEstimate {
            contact_count: 0,
            support_volume_mm3: 0.0,
            contacts: Vec::new(),
        });
    }
    let threshold = -profile.overhang_angle_degrees.to_radians().cos();
    let platform_z = mesh.bounds().0[2];
    let mut candidates: Vec<_> = mesh
        .tris
        .par_iter()
        .enumerate()
        .filter(|(index, _)| include(*index))
        .filter_map(|(_, triangle)| {
            let normal = triangle_normal(triangle)?;
            let position = triangle_centroid(triangle);
            (normal[2] < threshold && position[2] > platform_z + 0.05).then_some(ContactPoint {
                position,
                kind: ContactKind::Overhang,
            })
        })
        .collect();
    candidates.sort_by(|left, right| {
        left.position[0]
            .total_cmp(&right.position[0])
            .then_with(|| left.position[1].total_cmp(&right.position[1]))
            .then_with(|| left.position[2].total_cmp(&right.position[2]))
    });
    let spacing = profile.xy_contact_spacing_mm * (50.0 / profile.density_percent).sqrt();
    let contacts = select_spaced(Vec::new(), candidates, spacing);
    let support_volume_mm3 = contacts
        .iter()
        .map(|contact| approximate_column_volume(contact.position, platform_z, profile))
        .sum();
    Ok(SupportEstimate {
        contact_count: contacts.len(),
        support_volume_mm3,
        contacts,
    })
}

fn approximate_column_volume(position: [f32; 3], platform_z: f32, profile: SupportProfile) -> f64 {
    let height = (position[2] - platform_z).max(0.0);
    let tip_height = profile.contact_tip_length_mm.min(height);
    let body_height = height - tip_height;
    let pillar_radius = profile.pillar_diameter_mm * 0.5;
    let tip_radius = profile.contact_tip_diameter_mm * 0.5;
    let contact_radius = profile.contact_diameter_mm * 0.5;
    let frustum = std::f64::consts::PI
        * f64::from(tip_height)
        * f64::from(
            tip_radius * tip_radius + tip_radius * contact_radius + contact_radius * contact_radius,
        )
        / 3.0;
    let body = std::f64::consts::PI * f64::from(pillar_radius * pillar_radius * body_height);
    let raft_radius = pillar_radius * profile.raft_area_ratio_percent / 100.0;
    let inner_radius = raft_radius - profile.raft_thickness_mm;
    let raft = if raft_radius > 0.0 && inner_radius > 0.0 && profile.raft_height_mm > 0.0 {
        std::f64::consts::PI
            * f64::from(raft_radius * raft_radius - inner_radius * inner_radius)
            * f64::from(profile.raft_height_mm)
    } else {
        0.0
    };
    body + frustum + raft
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overhang(x: f32) -> [[f32; 3]; 3] {
        [[x, 0.0, 3.0], [x, 2.0, 2.0], [x + 2.0, 0.0, 2.0]]
    }

    #[test]
    fn estimate_is_repeatable_and_reports_contacts_and_volume() {
        let mesh = Mesh {
            tris: vec![overhang(0.0), overhang(5.0)],
        };
        let first = estimate_supports(&mesh, SupportProfile::default()).unwrap();
        let second = estimate_supports(&mesh, SupportProfile::default()).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.contact_count, first.contacts.len());
        assert_eq!(first.contact_count, 2);
        assert!(first.support_volume_mm3 > 0.0);
        assert!(first
            .contacts
            .iter()
            .all(|contact| contact.kind == ContactKind::Overhang));
    }

    #[test]
    fn face_region_limits_the_estimate_and_validates_indices() {
        let mesh = Mesh {
            tris: vec![overhang(0.0), overhang(5.0)],
        };
        let estimate = estimate_supports_for_faces(&mesh, SupportProfile::default(), &[1]).unwrap();
        assert_eq!(estimate.contact_count, 1);
        assert_eq!(
            estimate.contacts[0].position,
            triangle_centroid(&overhang(5.0))
        );
        assert!(estimate_supports_for_faces(&mesh, SupportProfile::default(), &[2]).is_err());
    }

    #[test]
    fn coincident_coarse_samples_use_xy_spacing() {
        let mesh = Mesh {
            tris: vec![overhang(0.0), overhang(0.0)],
        };
        let estimate = estimate_supports(&mesh, SupportProfile::default()).unwrap();
        assert_eq!(estimate.contact_count, 1);
    }
}
