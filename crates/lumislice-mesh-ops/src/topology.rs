use crate::{to_manifold, IndexedMesh};
use lumislice_core::{Error, Result};
use lumislice_slice::Mesh;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshBounds {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl MeshBounds {
    pub fn size(self) -> [f32; 3] {
        [
            self.max[0] - self.min[0],
            self.max[1] - self.min[1],
            self.max[2] - self.min[2],
        ]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MeshReport {
    pub vertex_count: usize,
    pub triangle_count: usize,
    pub component_count: usize,
    pub boundary_edge_count: usize,
    pub non_manifold_edge_count: usize,
    pub inconsistent_edge_count: usize,
    pub degenerate_face_count: usize,
    pub duplicate_face_count: usize,
    pub self_intersection_count: usize,
    pub self_intersection_locations: Vec<crate::MeshIntersection>,
    pub non_finite_vertex_count: usize,
    pub signed_volume_mm3: f64,
    pub component_volumes_mm3: Vec<f64>,
    pub consistent_normals: bool,
    pub bounds: Option<MeshBounds>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RepairOptions {
    pub weld_tolerance_mm: f32,
    pub min_component_triangles: usize,
}

impl Default for RepairOptions {
    fn default() -> Self {
        Self {
            weld_tolerance_mm: 0.00001,
            min_component_triangles: 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepairAction {
    VerticesWelded(usize),
    DegenerateFacesRemoved(usize),
    DuplicateFacesRemoved(usize),
    TinyComponentsRemoved { components: usize, triangles: usize },
    FacesReoriented(usize),
    ComponentsReoriented(usize),
    NonManifoldFansSplit(usize),
    BoundaryLoopsFilled { loops: usize, triangles: usize },
    ManifoldValidated,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RepairReport {
    pub before: MeshReport,
    pub after: MeshReport,
    pub actions: Vec<RepairAction>,
}

pub fn analyze_mesh(mesh: &Mesh) -> MeshReport {
    if mesh
        .tris
        .iter()
        .flatten()
        .flatten()
        .any(|value| !value.is_finite())
    {
        return analyze_non_finite(mesh);
    }
    let indexed = IndexedMesh::from_mesh(mesh, 0.0);
    analyze_indexed(&indexed)
}

fn analyze_non_finite(mesh: &Mesh) -> MeshReport {
    let non_finite_vertex_count = mesh
        .tris
        .iter()
        .flatten()
        .filter(|vertex| vertex.iter().any(|value| !value.is_finite()))
        .count();
    let bounds = finite_bounds(mesh);
    MeshReport {
        vertex_count: mesh.tris.len() * 3,
        triangle_count: mesh.tris.len(),
        component_count: 0,
        boundary_edge_count: 0,
        non_manifold_edge_count: 0,
        inconsistent_edge_count: 0,
        degenerate_face_count: 0,
        duplicate_face_count: 0,
        self_intersection_count: 0,
        self_intersection_locations: Vec::new(),
        non_finite_vertex_count,
        signed_volume_mm3: 0.0,
        component_volumes_mm3: Vec::new(),
        consistent_normals: false,
        bounds,
    }
}

fn finite_bounds(mesh: &Mesh) -> Option<MeshBounds> {
    let mut vertices = mesh
        .tris
        .iter()
        .flatten()
        .filter(|vertex| vertex.iter().all(|value| value.is_finite()));
    let first = *vertices.next()?;
    let mut bounds = MeshBounds {
        min: first,
        max: first,
    };
    for vertex in vertices {
        for axis in 0..3 {
            bounds.min[axis] = bounds.min[axis].min(vertex[axis]);
            bounds.max[axis] = bounds.max[axis].max(vertex[axis]);
        }
    }
    Some(bounds)
}

pub(crate) fn analyze_indexed(mesh: &IndexedMesh) -> MeshReport {
    let mut edges: BTreeMap<(u32, u32), (usize, i32)> = BTreeMap::new();
    let mut duplicate_faces = BTreeSet::new();
    let mut duplicate_face_count = 0;
    let mut degenerate_face_count = 0;
    let mut vertex_triangles = vec![Vec::new(); mesh.vertices.len()];
    for (face_index, face) in mesh.faces.iter().enumerate() {
        let mut sorted = *face;
        sorted.sort_unstable();
        if !duplicate_faces.insert(sorted) {
            duplicate_face_count += 1;
        }
        if face[0] == face[1]
            || face[1] == face[2]
            || face[2] == face[0]
            || triangle_double_area(
                mesh.vertices[face[0] as usize],
                mesh.vertices[face[1] as usize],
                mesh.vertices[face[2] as usize],
            ) <= 1e-20
        {
            degenerate_face_count += 1;
        }
        for corner in 0..3 {
            let a = face[corner];
            let b = face[(corner + 1) % 3];
            vertex_triangles[a as usize].push(face_index);
            let edge = (a.min(b), a.max(b));
            let entry = edges.entry(edge).or_insert((0, 0));
            entry.0 += 1;
            entry.1 += if a < b { 1 } else { -1 };
        }
    }
    for adjacent in &mut vertex_triangles {
        adjacent.sort_unstable();
        adjacent.dedup();
    }

    let mut visited = vec![false; mesh.faces.len()];
    let mut component_volumes_mm3 = Vec::new();
    for start in 0..mesh.faces.len() {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        let mut queue = VecDeque::from([start]);
        let mut signed_volume = 0.0;
        while let Some(face_index) = queue.pop_front() {
            let face = mesh.faces[face_index];
            signed_volume += signed_tetra_volume(
                mesh.vertices[face[0] as usize],
                mesh.vertices[face[1] as usize],
                mesh.vertices[face[2] as usize],
            );
            for vertex in face {
                for &adjacent in &vertex_triangles[vertex as usize] {
                    if !visited[adjacent] {
                        visited[adjacent] = true;
                        queue.push_back(adjacent);
                    }
                }
            }
        }
        component_volumes_mm3.push(signed_volume);
    }

    let bounds = mesh.vertices.first().copied().map(|first| {
        let mut bounds = MeshBounds {
            min: first,
            max: first,
        };
        for vertex in &mesh.vertices[1..] {
            for axis in 0..3 {
                bounds.min[axis] = bounds.min[axis].min(vertex[axis]);
                bounds.max[axis] = bounds.max[axis].max(vertex[axis]);
            }
        }
        bounds
    });
    let self_intersection_locations = crate::intersections::self_intersections(mesh);
    MeshReport {
        vertex_count: mesh.vertices.len(),
        triangle_count: mesh.faces.len(),
        component_count: component_volumes_mm3.len(),
        boundary_edge_count: edges.values().filter(|(count, _)| *count == 1).count(),
        non_manifold_edge_count: edges.values().filter(|(count, _)| *count > 2).count(),
        inconsistent_edge_count: edges
            .values()
            .filter(|(count, direction)| *count == 2 && *direction != 0)
            .count(),
        degenerate_face_count,
        duplicate_face_count,
        self_intersection_count: self_intersection_locations.len(),
        self_intersection_locations,
        non_finite_vertex_count: 0,
        signed_volume_mm3: component_volumes_mm3.iter().sum(),
        consistent_normals: edges
            .values()
            .all(|(count, direction)| *count != 2 || *direction == 0),
        component_volumes_mm3,
        bounds,
    }
}

pub fn repair_mesh(mesh: &Mesh, options: RepairOptions) -> Result<(Mesh, RepairReport)> {
    if !options.weld_tolerance_mm.is_finite() || options.weld_tolerance_mm < 0.0 {
        return Err(Error::Invalid(
            "weld tolerance must be finite and non-negative".into(),
        ));
    }
    if options.min_component_triangles == 0 {
        return Err(Error::Invalid(
            "minimum component triangle count must be at least one".into(),
        ));
    }
    let before = analyze_mesh(mesh);
    if before.non_finite_vertex_count > 0 {
        return Err(Error::Invalid(format!(
            "mesh repair rejected non-finite geometry: non-finite vertices={}, triangles={}",
            before.non_finite_vertex_count, before.triangle_count
        )));
    }
    if mesh.tris.is_empty() {
        return Err(Error::Invalid("the input mesh has no triangles".into()));
    }

    let original_vertices = mesh.tris.len() * 3;
    let mut indexed = IndexedMesh::from_mesh(mesh, options.weld_tolerance_mm);
    let mut actions = Vec::new();
    let welded = original_vertices.saturating_sub(indexed.vertices.len());
    if welded > 0 {
        actions.push(RepairAction::VerticesWelded(welded));
    }
    let removed = remove_degenerate_and_duplicate_faces(&mut indexed);
    if removed.0 > 0 {
        actions.push(RepairAction::DegenerateFacesRemoved(removed.0));
    }
    if removed.1 > 0 {
        actions.push(RepairAction::DuplicateFacesRemoved(removed.1));
    }

    let (components, triangles) =
        remove_tiny_components(&mut indexed, options.min_component_triangles);
    if components > 0 {
        actions.push(RepairAction::TinyComponentsRemoved {
            components,
            triangles,
        });
    }
    if indexed.faces.is_empty() {
        return Err(Error::Invalid(
            "mesh repair removed every degenerate or tiny component".into(),
        ));
    }

    let split = split_non_manifold_vertex_fans(&mut indexed);
    if split > 0 {
        actions.push(RepairAction::NonManifoldFansSplit(split));
    }
    let (faces_reoriented, components_reoriented) = orient_components(&mut indexed);
    if faces_reoriented > 0 {
        actions.push(RepairAction::FacesReoriented(faces_reoriented));
    }
    if components_reoriented > 0 {
        actions.push(RepairAction::ComponentsReoriented(components_reoriented));
    }
    let (loops, triangles) = fill_boundary_loops(&mut indexed, options.weld_tolerance_mm);
    if loops > 0 {
        actions.push(RepairAction::BoundaryLoopsFilled { loops, triangles });
        let (faces_reoriented, components_reoriented) = orient_components(&mut indexed);
        if faces_reoriented > 0 {
            actions.push(RepairAction::FacesReoriented(faces_reoriented));
        }
        if components_reoriented > 0 {
            actions.push(RepairAction::ComponentsReoriented(components_reoriented));
        }
    }

    let after = analyze_indexed(&indexed);
    validate_closed(&after)?;
    let non_positive = after
        .component_volumes_mm3
        .iter()
        .filter(|volume| **volume <= 1e-12)
        .count();
    if non_positive > 0 {
        return Err(Error::Invalid(format!(
            "mesh repair cannot establish positive component volumes: non-positive components={non_positive}, components={}",
            after.component_count
        )));
    }
    let repaired = indexed.to_mesh();
    to_manifold(&repaired).map_err(|error| {
        Error::Invalid(format!(
            "mesh repair failed manifold validation: boundary edges={}, non-manifold edges={}, inconsistent edges={}: {error}",
            after.boundary_edge_count, after.non_manifold_edge_count, after.inconsistent_edge_count
        ))
    })?;
    actions.push(RepairAction::ManifoldValidated);
    Ok((
        repaired,
        RepairReport {
            before,
            after,
            actions,
        },
    ))
}

pub(crate) fn validate_closed(report: &MeshReport) -> Result<()> {
    if report.triangle_count == 0 {
        return Err(Error::Invalid("the input mesh has no triangles".into()));
    }
    if report.non_finite_vertex_count > 0 {
        return Err(Error::Invalid(format!(
            "mesh validation rejected non-finite geometry: non-finite vertices={}",
            report.non_finite_vertex_count
        )));
    }
    if report.self_intersection_count > 0 {
        return Err(Error::Invalid(format!(
            "mesh validation failed: self-intersections={}",
            report.self_intersection_count
        )));
    }
    if report.boundary_edge_count != 0
        || report.non_manifold_edge_count != 0
        || report.inconsistent_edge_count != 0
        || report.degenerate_face_count != 0
        || report.duplicate_face_count != 0
    {
        return Err(Error::Invalid(format!(
            "mesh validation failed: boundary edges={}, non-manifold edges={}, inconsistent edges={}, degenerate faces={}, duplicate faces={}",
            report.boundary_edge_count,
            report.non_manifold_edge_count,
            report.inconsistent_edge_count,
            report.degenerate_face_count,
            report.duplicate_face_count
        )));
    }
    Ok(())
}

pub(crate) fn clean_kernel_mesh(mesh: Mesh) -> Mesh {
    let mut indexed = IndexedMesh::from_mesh(&mesh, RepairOptions::default().weld_tolerance_mm);
    remove_degenerate_and_duplicate_faces(&mut indexed);
    indexed.to_mesh()
}

fn remove_degenerate_and_duplicate_faces(mesh: &mut IndexedMesh) -> (usize, usize) {
    let mut seen = BTreeSet::new();
    let mut degenerate = 0;
    let mut duplicate = 0;
    mesh.faces.retain(|face| {
        let mut sorted = *face;
        sorted.sort_unstable();
        if face[0] == face[1]
            || face[1] == face[2]
            || face[2] == face[0]
            || triangle_double_area(
                mesh.vertices[face[0] as usize],
                mesh.vertices[face[1] as usize],
                mesh.vertices[face[2] as usize],
            ) <= 1e-20
        {
            degenerate += 1;
            return false;
        }
        if !seen.insert(sorted) {
            duplicate += 1;
            return false;
        }
        true
    });
    mesh.remove_unused_vertices();
    (degenerate, duplicate)
}

fn remove_tiny_components(mesh: &mut IndexedMesh, minimum: usize) -> (usize, usize) {
    if minimum <= 1 {
        return (0, 0);
    }
    let components = face_components(mesh);
    let mut removed_components = 0;
    let mut removed_triangles = 0;
    let mut remove = vec![false; mesh.faces.len()];
    for faces in components {
        if faces.len() < minimum {
            removed_components += 1;
            removed_triangles += faces.len();
            for face in faces {
                remove[face] = true;
            }
        }
    }
    let mut index = 0;
    mesh.faces.retain(|_| {
        let keep = !remove[index];
        index += 1;
        keep
    });
    mesh.remove_unused_vertices();
    (removed_components, removed_triangles)
}

fn face_components(mesh: &IndexedMesh) -> Vec<Vec<usize>> {
    let mut vertex_faces = vec![Vec::new(); mesh.vertices.len()];
    for (face_index, face) in mesh.faces.iter().enumerate() {
        for vertex in face {
            vertex_faces[*vertex as usize].push(face_index);
        }
    }
    let mut visited = vec![false; mesh.faces.len()];
    let mut components = Vec::new();
    for start in 0..mesh.faces.len() {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        let mut queue = VecDeque::from([start]);
        let mut component = Vec::new();
        while let Some(face_index) = queue.pop_front() {
            component.push(face_index);
            for vertex in mesh.faces[face_index] {
                for &adjacent in &vertex_faces[vertex as usize] {
                    if !visited[adjacent] {
                        visited[adjacent] = true;
                        queue.push_back(adjacent);
                    }
                }
            }
        }
        components.push(component);
    }
    components
}

fn split_non_manifold_vertex_fans(mesh: &mut IndexedMesh) -> usize {
    let mut incident = vec![Vec::<usize>::new(); mesh.vertices.len()];
    for (face_index, face) in mesh.faces.iter().enumerate() {
        for vertex in face {
            incident[*vertex as usize].push(face_index);
        }
    }
    let mut replacements: BTreeMap<(usize, u32), u32> = BTreeMap::new();
    let mut split = 0;
    for vertex in 0..mesh.vertices.len() {
        let faces = &incident[vertex];
        if faces.len() < 2 {
            continue;
        }
        let mut links: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &face_index in faces {
            let face = mesh.faces[face_index];
            let position = face
                .iter()
                .position(|index| *index == vertex as u32)
                .unwrap();
            let a = face[(position + 1) % 3] as usize;
            let b = face[(position + 2) % 3] as usize;
            links.entry(a).or_default().push(face_index);
            links.entry(b).or_default().push(face_index);
        }
        let mut owner = BTreeMap::<usize, usize>::new();
        let mut fan = 0;
        for &start in faces {
            if owner.contains_key(&start) {
                continue;
            }
            let mut queue = VecDeque::from([start]);
            owner.insert(start, fan);
            while let Some(face_index) = queue.pop_front() {
                let face = mesh.faces[face_index];
                for other in face {
                    if other == vertex as u32 {
                        continue;
                    }
                    if let Some(adjacent) = links.get(&(other as usize)) {
                        for &next in adjacent {
                            if let std::collections::btree_map::Entry::Vacant(entry) =
                                owner.entry(next)
                            {
                                entry.insert(fan);
                                queue.push_back(next);
                            }
                        }
                    }
                }
            }
            fan += 1;
        }
        if fan <= 1 {
            continue;
        }
        for (&face_index, &fan_index) in &owner {
            if fan_index > 0 {
                replacements.insert((face_index, vertex as u32), fan_index as u32);
            }
        }
        split += fan - 1;
    }
    if split == 0 {
        return 0;
    }
    let original_vertices = mesh.vertices.len();
    let mut assigned = BTreeMap::<(u32, u32), u32>::new();
    for ((face_index, vertex), fan) in replacements {
        let new_index = *assigned.entry((vertex, fan)).or_insert_with(|| {
            let index = mesh.vertices.len() as u32;
            mesh.vertices.push(mesh.vertices[vertex as usize]);
            index
        });
        debug_assert!(new_index as usize >= original_vertices);
        let face = &mut mesh.faces[face_index];
        let corner = face.iter_mut().find(|index| **index == vertex).unwrap();
        *corner = new_index;
    }
    split
}

fn orient_components(mesh: &mut IndexedMesh) -> (usize, usize) {
    let mut edge_faces: BTreeMap<(u32, u32), Vec<(usize, bool)>> = BTreeMap::new();
    for (face_index, face) in mesh.faces.iter().enumerate() {
        for corner in 0..3 {
            let a = face[corner];
            let b = face[(corner + 1) % 3];
            edge_faces
                .entry((a.min(b), a.max(b)))
                .or_default()
                .push((face_index, a < b));
        }
    }
    let components = face_components(mesh);
    let mut flipped_total = 0;
    let mut flipped_faces = 0;
    for component in components {
        let component_set: BTreeSet<usize> = component.iter().copied().collect();
        let mut visited = BTreeSet::new();
        let mut flip = BTreeSet::new();
        let mut queue = VecDeque::from([component[0]]);
        visited.insert(component[0]);
        while let Some(face_index) = queue.pop_front() {
            let face = oriented_face(mesh.faces[face_index], flip.contains(&face_index));
            for corner in 0..3 {
                let a = face[corner];
                let b = face[(corner + 1) % 3];
                if let Some(adjacent) = edge_faces.get(&(a.min(b), a.max(b))) {
                    if adjacent.len() != 2 {
                        continue;
                    }
                    for &(other, original_direction) in adjacent {
                        if other == face_index || !component_set.contains(&other) {
                            continue;
                        }
                        let current_direction = a < b;
                        let must_flip = original_direction == current_direction;
                        if visited.insert(other) {
                            if must_flip {
                                flip.insert(other);
                            }
                            queue.push_back(other);
                        }
                    }
                }
            }
        }
        let volume: f64 = component
            .iter()
            .map(|index| {
                let face = oriented_face(mesh.faces[*index], flip.contains(index));
                signed_tetra_volume(
                    mesh.vertices[face[0] as usize],
                    mesh.vertices[face[1] as usize],
                    mesh.vertices[face[2] as usize],
                )
            })
            .sum();
        let flip_component = volume < 0.0;
        if flip_component {
            flipped_total += 1;
        }
        for face_index in component {
            if flip.contains(&face_index) != flip_component {
                mesh.faces[face_index].swap(1, 2);
                flipped_faces += 1;
            }
        }
    }
    (flipped_faces, flipped_total)
}

fn oriented_face(mut face: [u32; 3], flip: bool) -> [u32; 3] {
    if flip {
        face.swap(1, 2);
    }
    face
}

fn fill_boundary_loops(mesh: &mut IndexedMesh, tolerance: f32) -> (usize, usize) {
    let mut filled_loops = 0;
    let mut filled_triangles = 0;
    loop {
        let mut outgoing = BTreeMap::<u32, Vec<u32>>::new();
        let mut edge_counts = BTreeMap::<(u32, u32), usize>::new();
        for face in &mesh.faces {
            for corner in 0..3 {
                let a = face[corner];
                let b = face[(corner + 1) % 3];
                *edge_counts.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        for face in &mesh.faces {
            for corner in 0..3 {
                let a = face[corner];
                let b = face[(corner + 1) % 3];
                if edge_counts[&(a.min(b), a.max(b))] == 1 {
                    outgoing.entry(a).or_default().push(b);
                }
            }
        }
        if outgoing.is_empty() || outgoing.values().any(|next| next.len() != 1) {
            break;
        }
        let start = *outgoing.keys().next().unwrap();
        let mut boundary = vec![start];
        let mut current = outgoing[&start][0];
        let mut valid = true;
        while current != start {
            if boundary.contains(&current) || boundary.len() > outgoing.len() {
                valid = false;
                break;
            }
            boundary.push(current);
            let Some(next) = outgoing.get(&current).and_then(|next| next.first()) else {
                valid = false;
                break;
            };
            current = *next;
        }
        if !valid || boundary.len() < 3 {
            break;
        }
        if !boundary_loop_is_planar(mesh, &boundary, tolerance) {
            break;
        }
        let center = boundary.iter().fold([0.0_f64; 3], |mut center, vertex| {
            let position = mesh.vertices[*vertex as usize];
            for axis in 0..3 {
                center[axis] += f64::from(position[axis]);
            }
            center
        });
        let center = center.map(|value| (value / boundary.len() as f64) as f32);
        let center_index = mesh.vertices.len() as u32;
        mesh.vertices.push(center);
        for corner in 0..boundary.len() {
            let a = boundary[corner];
            let b = boundary[(corner + 1) % boundary.len()];
            mesh.faces.push([b, a, center_index]);
        }
        filled_loops += 1;
        filled_triangles += boundary.len();
    }
    (filled_loops, filled_triangles)
}

fn boundary_loop_is_planar(mesh: &IndexedMesh, boundary: &[u32], tolerance: f32) -> bool {
    let a = mesh.vertices[boundary[0] as usize];
    let mut normal = [0.0_f64; 3];
    for corner in 1..boundary.len() - 1 {
        let b = mesh.vertices[boundary[corner] as usize];
        let c = mesh.vertices[boundary[corner + 1] as usize];
        let cross = cross(sub(b, a), sub(c, a));
        for axis in 0..3 {
            normal[axis] += f64::from(cross[axis]);
        }
    }
    let length = normal.iter().map(|value| value * value).sum::<f64>().sqrt();
    if length <= 1e-12 {
        return false;
    }
    let normal = normal.map(|value| value / length);
    let tolerance = f64::from(tolerance.max(0.0001)) * 4.0;
    boundary.iter().all(|vertex| {
        let delta = sub(mesh.vertices[*vertex as usize], a);
        let distance = (0..3)
            .map(|axis| normal[axis] * f64::from(delta[axis]))
            .sum::<f64>()
            .abs();
        distance <= tolerance
    })
}

pub(crate) fn triangle_double_area(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> f32 {
    let cross = cross(sub(b, a), sub(c, a));
    cross.iter().map(|value| value * value).sum::<f32>().sqrt()
}

pub(crate) fn signed_tetra_volume(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> f64 {
    let a = a.map(f64::from);
    let b = b.map(f64::from);
    let c = c.map(f64::from);
    (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
        + a[2] * (b[0] * c[1] - b[1] * c[0]))
        / 6.0
}

pub(crate) fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(crate) fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
