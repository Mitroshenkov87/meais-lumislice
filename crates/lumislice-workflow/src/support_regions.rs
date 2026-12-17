use lumislice_core::MachineProfile;
use lumislice_slice::{Mesh, Vec3};
use lumislice_supports::{ContactPoint, SupportProfile};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub type SupportRegionId = u64;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SupportRegionKind {
    #[default]
    Enforcer,
    Blocker,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SupportRegion {
    pub id: SupportRegionId,
    pub name: String,
    pub kind: SupportRegionKind,
    pub preset_name: String,
    pub profile: SupportProfile,
    #[serde(default)]
    pub triangles: Vec<u32>,
}

impl SupportRegion {
    pub fn validate(&self, triangle_count: usize) -> Result<(), String> {
        if self.id == 0 {
            return Err("Support region IDs must be nonzero".into());
        }
        if self.name.trim().is_empty() || self.name.chars().count() > 80 {
            return Err("Support region names must contain 1 to 80 characters".into());
        }
        if self.preset_name.trim().is_empty() || self.preset_name.chars().count() > 80 {
            return Err("Support region preset names must contain 1 to 80 characters".into());
        }
        self.profile.validate().map_err(|error| error.to_string())?;
        let mut unique = HashSet::new();
        if self
            .triangles
            .iter()
            .any(|index| *index as usize >= triangle_count || !unique.insert(*index))
        {
            return Err("Support region triangles must be unique and inside the mesh".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct RegionalContact {
    pub contact: ContactPoint,
    pub parameters: Option<SupportProfile>,
}

pub fn triangles_in_brush(mesh: &Mesh, center: Vec3, radius_mm: f32) -> Result<Vec<u32>, String> {
    if !center.iter().all(|value| value.is_finite()) || !radius_mm.is_finite() || radius_mm <= 0.0 {
        return Err(
            "Support brush center and radius must be finite; radius must be positive".into(),
        );
    }
    let radius_squared = radius_mm * radius_mm;
    Ok(mesh
        .tris
        .iter()
        .enumerate()
        .filter(|(_, triangle)| {
            let centroid = [
                (triangle[0][0] + triangle[1][0] + triangle[2][0]) / 3.0,
                (triangle[0][1] + triangle[1][1] + triangle[2][1]) / 3.0,
                (triangle[0][2] + triangle[1][2] + triangle[2][2]) / 3.0,
            ];
            distance_squared(centroid, center) <= radius_squared
        })
        .map(|(index, _)| index as u32)
        .collect())
}

pub fn automatic_supports_with_regions(
    mesh: &Mesh,
    regions: &[SupportRegion],
    profile: SupportProfile,
    machine: &MachineProfile,
    layer_height_mm: f32,
) -> Result<Vec<RegionalContact>, String> {
    automatic_supports_with_regions_control(
        mesh,
        regions,
        profile,
        machine,
        layer_height_mm,
        |_, _| {},
        || false,
    )
}

pub fn automatic_supports_with_regions_control(
    mesh: &Mesh,
    regions: &[SupportRegion],
    profile: SupportProfile,
    machine: &MachineProfile,
    layer_height_mm: f32,
    progress: impl Fn(u32, u32) + Sync,
    cancelled: impl Fn() -> bool + Sync,
) -> Result<Vec<RegionalContact>, String> {
    let global = crate::engine::automatic_supports_with_profile_and_machine_control(
        mesh,
        profile,
        machine,
        layer_height_mm,
        &progress,
        &cancelled,
    )?;
    let blocker_triangles: Vec<_> = regions
        .iter()
        .filter(|region| region.kind == SupportRegionKind::Blocker)
        .flat_map(|region| region.triangles.iter())
        .filter_map(|index| mesh.tris.get(*index as usize))
        .collect();
    let blocker_tolerance = (profile.xy_contact_spacing_mm * 0.25).max(0.05);
    let mut contacts: Vec<RegionalContact> = global
        .into_iter()
        .filter(|contact| {
            !blocker_triangles.iter().any(|triangle| {
                point_triangle_distance(contact.position, triangle) <= blocker_tolerance
            })
        })
        .map(|contact| RegionalContact {
            contact,
            parameters: None,
        })
        .collect();

    for region in regions
        .iter()
        .filter(|region| region.kind == SupportRegionKind::Enforcer)
    {
        if region.triangles.is_empty() {
            continue;
        }
        region
            .profile
            .validate()
            .map_err(|error| error.to_string())?;
        let regional_mesh = Mesh {
            tris: region
                .triangles
                .iter()
                .filter_map(|index| mesh.tris.get(*index as usize).copied())
                .collect(),
        };
        let enforced = crate::engine::automatic_supports_with_profile_and_machine_control(
            &regional_mesh,
            region.profile,
            machine,
            layer_height_mm,
            &progress,
            &cancelled,
        )?;
        for contact in enforced {
            if let Some(existing) = contacts.iter_mut().find(|existing| {
                distance_squared(existing.contact.position, contact.position) < 0.000001
            }) {
                existing.parameters = Some(region.profile);
            } else {
                contacts.push(RegionalContact {
                    contact,
                    parameters: Some(region.profile),
                });
            }
        }
    }
    Ok(contacts)
}

fn distance_squared(left: Vec3, right: Vec3) -> f32 {
    (0..3).map(|axis| (left[axis] - right[axis]).powi(2)).sum()
}

fn point_triangle_distance(point: Vec3, triangle: &[[f32; 3]; 3]) -> f32 {
    let a = triangle[0];
    let b = triangle[1];
    let c = triangle[2];
    let ab = sub(b, a);
    let ac = sub(c, a);
    let ap = sub(point, a);
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return distance_squared(point, a).sqrt();
    }
    let bp = sub(point, b);
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return distance_squared(point, b).sqrt();
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return distance_squared(point, add(a, scale(ab, d1 / (d1 - d3)))).sqrt();
    }
    let cp = sub(point, c);
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return distance_squared(point, c).sqrt();
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return distance_squared(point, add(a, scale(ac, d2 / (d2 - d6)))).sqrt();
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        return distance_squared(
            point,
            add(b, scale(sub(c, b), (d4 - d3) / (d4 - d3 + d5 - d6))),
        )
        .sqrt();
    }
    let normal = cross(ab, ac);
    let length = dot(normal, normal).sqrt();
    if length <= f32::EPSILON {
        return distance_squared(point, a).sqrt();
    }
    dot(ap, normal).abs() / length
}

fn add(left: Vec3, right: Vec3) -> Vec3 {
    [left[0] + right[0], left[1] + right[1], left[2] + right[2]]
}

fn sub(left: Vec3, right: Vec3) -> Vec3 {
    [left[0] - right[0], left[1] - right[1], left[2] - right[2]]
}

fn scale(vector: Vec3, value: f32) -> Vec3 {
    [vector[0] * value, vector[1] * value, vector[2] * value]
}

fn dot(left: Vec3, right: Vec3) -> f32 {
    left[0] * right[0] + left[1] * right[1] + left[2] * right[2]
}

fn cross(left: Vec3, right: Vec3) -> Vec3 {
    [
        left[1] * right[2] - left[2] * right[1],
        left[2] * right[0] - left[0] * right[2],
        left[0] * right[1] - left[1] * right[0],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(id: u64, kind: SupportRegionKind) -> SupportRegion {
        SupportRegion {
            id,
            name: format!("Region {id}"),
            kind,
            preset_name: "Medium".into(),
            profile: SupportProfile::default(),
            triangles: vec![0],
        }
    }

    #[test]
    fn brush_selects_triangle_centroids_and_validates_input() {
        let mesh = Mesh {
            tris: vec![
                [[0.0, 0.0, 0.0], [3.0, 0.0, 0.0], [0.0, 3.0, 0.0]],
                [[20.0, 0.0, 0.0], [23.0, 0.0, 0.0], [20.0, 3.0, 0.0]],
            ],
        };
        assert_eq!(
            triangles_in_brush(&mesh, [1.0, 1.0, 0.0], 1.0).unwrap(),
            vec![0]
        );
        assert!(triangles_in_brush(&mesh, [0.0; 3], 0.0).is_err());
    }

    #[test]
    fn region_validation_covers_ids_names_profiles_and_triangle_bounds() {
        let mut value = region(1, SupportRegionKind::Enforcer);
        assert!(value.validate(1).is_ok());
        value.id = 0;
        assert!(value.validate(1).is_err());
        value.id = 1;
        value.triangles.push(0);
        assert!(value.validate(1).is_err());
        value.triangles = vec![1];
        assert!(value.validate(1).is_err());
        value.triangles = vec![0];
        value.profile.contact_diameter_mm = f32::NAN;
        assert!(value.validate(1).is_err());
    }

    #[test]
    fn point_triangle_distance_includes_faces_edges_and_vertices() {
        let triangle = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 2.0, 0.0]];
        assert!((point_triangle_distance([0.5, 0.5, 2.0], &triangle) - 2.0).abs() < 0.0001);
        assert!(
            (point_triangle_distance([2.0, 2.0, 0.0], &triangle) - 2.0_f32.sqrt()).abs() < 0.0001
        );
        assert_eq!(point_triangle_distance([0.0, 0.0, 0.0], &triangle), 0.0);
    }
}
