use lumislice_slice::Mesh;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

pub fn load_model(path: &Path) -> Result<Mesh, String> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| "The model file needs an STL, 3MF, OBJ, or GLB extension".to_owned())?;
    let mesh = match extension.as_str() {
        "stl" => load_stl(path)?,
        "3mf" => load_3mf(path)?,
        "obj" => load_obj(path)?,
        "glb" => glb::load(path)?,
        _ => return Err(format!("Unsupported model format: .{extension}")),
    };
    if mesh.tris.is_empty() {
        return Err("The model contains no triangles".into());
    }
    if mesh
        .tris
        .iter()
        .flatten()
        .flatten()
        .any(|coordinate| !coordinate.is_finite())
    {
        return Err("The model contains a non-finite coordinate".into());
    }
    Ok(mesh)
}

fn load_stl(path: &Path) -> Result<Mesh, String> {
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let stl = stl_io::read_stl(&mut file).map_err(|error| error.to_string())?;
    let mut tris = Vec::with_capacity(stl.faces.len());
    for face in stl.faces {
        let mut triangle = [[0.0; 3]; 3];
        for (corner, index) in face.vertices.into_iter().enumerate() {
            let vertex = stl
                .vertices
                .get(index)
                .ok_or_else(|| "An STL vertex index is out of bounds".to_owned())?;
            triangle[corner] = [vertex[0], vertex[1], vertex[2]];
        }
        tris.push(triangle);
    }
    Ok(Mesh { tris })
}

fn load_obj(path: &Path) -> Result<Mesh, String> {
    let options = tobj::LoadOptions {
        triangulate: true,
        single_index: true,
        ..Default::default()
    };
    let (models, _) = tobj::load_obj(path, &options).map_err(|error| error.to_string())?;
    let mut tris = Vec::new();
    for model in models {
        let mesh = model.mesh;
        for triangle in mesh.indices.chunks_exact(3) {
            let mut output = [[0.0; 3]; 3];
            for (corner, index) in triangle.iter().enumerate() {
                let offset = *index as usize * 3;
                let position = mesh
                    .positions
                    .get(offset..offset + 3)
                    .ok_or_else(|| "An OBJ vertex index is out of bounds".to_owned())?;
                output[corner] = [position[0], position[1], position[2]];
            }
            tris.push(output);
        }
    }
    Ok(Mesh { tris })
}

fn load_3mf(path: &Path) -> Result<Mesh, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let models = threemf::read(file).map_err(|error| error.to_string())?;
    let mut tris = Vec::new();
    for model in models {
        let scale = match model.unit {
            threemf::model::Unit::Micron => 0.001,
            threemf::model::Unit::Millimeter => 1.0,
            threemf::model::Unit::Centimeter => 10.0,
            threemf::model::Unit::Inch => 25.4,
            threemf::model::Unit::Foot => 304.8,
            threemf::model::Unit::Meter => 1000.0,
        };
        let objects: HashMap<_, _> = model
            .resources
            .object
            .iter()
            .map(|object| (object.id, object))
            .collect();
        if objects.len() != model.resources.object.len() {
            return Err("A 3MF model contains duplicate object IDs".into());
        }
        for item in &model.build.item {
            let transform = item.transform.unwrap_or(IDENTITY_3MF);
            append_3mf_object(
                &objects,
                item.objectid,
                &transform,
                scale,
                &mut Vec::new(),
                &mut tris,
            )?;
        }
    }
    Ok(Mesh { tris })
}

const IDENTITY_3MF: [f64; 12] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];

fn append_3mf_object(
    objects: &HashMap<usize, &threemf::model::Object>,
    id: usize,
    transform: &[f64; 12],
    scale: f32,
    stack: &mut Vec<usize>,
    tris: &mut Vec<[[f32; 3]; 3]>,
) -> Result<(), String> {
    if stack.contains(&id) {
        return Err(format!("3MF component cycle at object {id}"));
    }
    if stack.len() >= 128 {
        return Err("3MF component nesting exceeds 128 levels".into());
    }
    let object = objects
        .get(&id)
        .ok_or_else(|| format!("3MF build item or component references missing object {id}"))?;
    stack.push(id);
    let result = (|| {
        if let Some(mesh) = &object.mesh {
            let mirror = determinant_3mf(transform) < 0.0;
            for triangle in &mesh.triangles.triangle {
                let mut output = [[0.0; 3]; 3];
                for (corner, index) in [triangle.v1, triangle.v2, triangle.v3]
                    .into_iter()
                    .enumerate()
                {
                    let vertex = mesh
                        .vertices
                        .vertex
                        .get(index)
                        .ok_or_else(|| "A 3MF vertex index is out of bounds".to_owned())?;
                    let point = transform_3mf(transform, [vertex.x, vertex.y, vertex.z]);
                    output[corner] = [
                        point[0] as f32 * scale,
                        point[1] as f32 * scale,
                        point[2] as f32 * scale,
                    ];
                }
                if mirror {
                    output.swap(1, 2);
                }
                tris.push(output);
            }
        }
        if let Some(components) = &object.components {
            for component in &components.component {
                let local = component.transform.unwrap_or(IDENTITY_3MF);
                let combined = compose_3mf(transform, &local);
                append_3mf_object(objects, component.objectid, &combined, scale, stack, tris)?;
            }
        }
        Ok(())
    })();
    stack.pop();
    result
}

fn compose_3mf(parent: &[f64; 12], child: &[f64; 12]) -> [f64; 12] {
    let mut output = [0.0; 12];
    for row in 0..3 {
        for column in 0..3 {
            output[row * 3 + column] = (0..3)
                .map(|index| parent[row * 3 + index] * child[index * 3 + column])
                .sum();
        }
        output[9 + row] = parent[9 + row]
            + (0..3)
                .map(|index| parent[row * 3 + index] * child[9 + index])
                .sum::<f64>();
    }
    output
}

fn transform_3mf(transform: &[f64; 12], point: [f64; 3]) -> [f64; 3] {
    let mut output = [0.0; 3];
    for (row, value) in output.iter_mut().enumerate() {
        *value = transform[9 + row]
            + transform[row * 3] * point[0]
            + transform[row * 3 + 1] * point[1]
            + transform[row * 3 + 2] * point[2];
    }
    output
}

fn determinant_3mf(transform: &[f64; 12]) -> f64 {
    transform[0] * (transform[4] * transform[8] - transform[5] * transform[7])
        - transform[1] * (transform[3] * transform[8] - transform[5] * transform[6])
        + transform[2] * (transform[3] * transform[7] - transform[4] * transform[6])
}

mod glb;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchCollisionPolicy {
    #[default]
    Error,
    Overwrite,
    Rename,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchExportEntry {
    pub model_id: crate::scene::ModelId,
    pub path: std::path::PathBuf,
    pub bytes: usize,
}

pub fn save_models_batch(
    models: &[crate::scene::SceneModel],
    output_dir: &Path,
    extension: &str,
    collision_policy: BatchCollisionPolicy,
) -> Result<Vec<BatchExportEntry>, String> {
    let extension = extension.trim_start_matches('.').to_ascii_lowercase();
    if !matches!(extension.as_str(), "stl" | "obj" | "3mf") {
        return Err("Batch export format must be STL, OBJ or 3MF".into());
    }
    let models: Vec<_> = models.iter().filter(|model| !model.hidden).collect();
    if models.is_empty() {
        return Err("There are no visible prepared models to export".into());
    }
    if output_dir.as_os_str().is_empty() {
        return Err("Choose a batch export directory".into());
    }
    if output_dir.exists() && !output_dir.is_dir() {
        return Err("The batch export destination is not a directory".into());
    }
    let meshes: Vec<_> = models
        .iter()
        .map(|model| (model.id, model.world_mesh()))
        .collect();
    for (_, mesh) in &meshes {
        if mesh.tris.is_empty()
            || mesh
                .tris
                .iter()
                .flatten()
                .flatten()
                .any(|coordinate| !coordinate.is_finite())
        {
            return Err("A prepared model contains invalid mesh data".into());
        }
    }
    let mut reserved = BTreeSet::new();
    let mut targets = Vec::with_capacity(models.len());
    for model in &models {
        let stem = sanitized_file_stem(&model.name);
        let mut candidate = format!("{stem}.{extension}");
        let mut suffix = 2_u32;
        loop {
            let path = output_dir.join(&candidate);
            let key = path.to_string_lossy().to_ascii_lowercase();
            let reserved_collision = !reserved.insert(key);
            let file_collision = path.exists();
            if !reserved_collision
                && (!file_collision || collision_policy == BatchCollisionPolicy::Overwrite)
            {
                targets.push((model.id, path));
                break;
            }
            if !reserved_collision
                && file_collision
                && collision_policy == BatchCollisionPolicy::Error
            {
                return Err(format!("Batch export would overwrite {}", path.display()));
            }
            if reserved_collision || collision_policy == BatchCollisionPolicy::Rename {
                candidate = format!("{stem}-{suffix}.{extension}");
                suffix = suffix.checked_add(1).ok_or("Too many batch export names")?;
            }
        }
    }
    std::fs::create_dir_all(output_dir).map_err(|error| error.to_string())?;
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let nonce = format!("{}-{unique}", std::process::id());
    let safe_nonce: String = nonce
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == '-')
        .collect();
    let mut temporary = Vec::with_capacity(targets.len());
    for (index, (_, path)) in targets.iter().enumerate() {
        let temporary_path =
            path.with_extension(format!("partial-{safe_nonce}-{index}.{extension}"));
        if let Err(error) = save_model_with_format(&meshes[index].1, &temporary_path, path) {
            for path in &temporary {
                let _ = std::fs::remove_file(path);
            }
            let _ = std::fs::remove_file(&temporary_path);
            return Err(error);
        }
        temporary.push(temporary_path);
    }
    let mut entries = Vec::with_capacity(targets.len());
    for ((model_id, path), temporary_path) in targets.into_iter().zip(temporary) {
        let bytes = std::fs::metadata(&temporary_path)
            .map_err(|error| error.to_string())?
            .len();
        if collision_policy == BatchCollisionPolicy::Overwrite && path.exists() {
            std::fs::remove_file(&path).map_err(|error| error.to_string())?;
        }
        std::fs::rename(&temporary_path, &path).map_err(|error| error.to_string())?;
        entries.push(BatchExportEntry {
            model_id,
            path,
            bytes: usize::try_from(bytes).map_err(|_| "The exported model is too large")?,
        });
    }
    Ok(entries)
}

fn sanitized_file_stem(name: &str) -> String {
    let stem: String = name
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '_'
            }
        })
        .collect();
    let stem = stem.trim_matches(['.', ' ']).trim_matches('_');
    if stem.is_empty() {
        "model".into()
    } else {
        stem.chars().take(120).collect()
    }
}

pub fn save_model(mesh: &Mesh, path: &Path) -> Result<usize, String> {
    save_model_with_format(mesh, path, path)
}

pub fn save_model_with_format(
    mesh: &Mesh,
    write_path: &Path,
    format_source_path: &Path,
) -> Result<usize, String> {
    if mesh.tris.is_empty() {
        return Err("The model contains no triangles".into());
    }
    if mesh
        .tris
        .iter()
        .flatten()
        .flatten()
        .any(|coordinate| !coordinate.is_finite())
    {
        return Err("The model contains a non-finite coordinate".into());
    }
    let extension = format_source_path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| "The model file needs an STL, 3MF, or OBJ extension".to_owned())?;
    {
        let file = File::create(write_path).map_err(|error| error.to_string())?;
        let mut writer = BufWriter::new(file);
        match extension.as_str() {
            "stl" => write_stl(mesh, &mut writer)?,
            "obj" => write_obj(mesh, &mut writer)?,
            "3mf" => {
                threemf::write(writer, threemf_model(mesh)).map_err(|error| error.to_string())?
            }
            _ => return Err(format!("Unsupported model format: .{extension}")),
        }
    }
    let bytes = std::fs::metadata(write_path)
        .map_err(|error| error.to_string())?
        .len();
    usize::try_from(bytes).map_err(|_| "The exported model is too large".to_owned())
}

fn write_stl(mesh: &Mesh, writer: &mut impl Write) -> Result<(), String> {
    let mut header = [0_u8; 80];
    header[..20].copy_from_slice(b"Lumislice binary STL");
    writer
        .write_all(&header)
        .map_err(|error| error.to_string())?;
    let triangle_count = u32::try_from(mesh.tris.len())
        .map_err(|_| "The model has too many triangles for STL".to_owned())?;
    writer
        .write_all(&triangle_count.to_le_bytes())
        .map_err(|error| error.to_string())?;
    for triangle in &mesh.tris {
        let a = sub(triangle[1], triangle[0]);
        let b = sub(triangle[2], triangle[0]);
        let cross = [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ];
        let length = cross.iter().map(|value| value * value).sum::<f32>().sqrt();
        let normal = if length > 0.0 {
            cross.map(|value| value / length)
        } else {
            [0.0; 3]
        };
        for value in normal.iter().chain(triangle.iter().flatten()) {
            writer
                .write_all(&value.to_le_bytes())
                .map_err(|error| error.to_string())?;
        }
        writer
            .write_all(&0_u16.to_le_bytes())
            .map_err(|error| error.to_string())?;
    }
    writer.flush().map_err(|error| error.to_string())
}

fn write_obj(mesh: &Mesh, writer: &mut impl Write) -> Result<(), String> {
    writer
        .write_all(b"# Lumislice prepared model\n")
        .map_err(|error| error.to_string())?;
    let mut vertices = Vec::<[f32; 3]>::new();
    let mut indices = BTreeMap::<[u32; 3], usize>::new();
    let mut faces = Vec::with_capacity(mesh.tris.len());
    for triangle in &mesh.tris {
        let mut face = [0_usize; 3];
        for (corner, vertex) in triangle.iter().enumerate() {
            let key = vertex.map(f32::to_bits);
            let index = *indices.entry(key).or_insert_with(|| {
                vertices.push(*vertex);
                vertices.len()
            });
            face[corner] = index;
        }
        faces.push(face);
    }
    for vertex in vertices {
        writeln!(writer, "v {} {} {}", vertex[0], vertex[1], vertex[2])
            .map_err(|error| error.to_string())?;
    }
    for face in faces {
        writeln!(writer, "f {} {} {}", face[0], face[1], face[2])
            .map_err(|error| error.to_string())?;
    }
    writer.flush().map_err(|error| error.to_string())
}

fn threemf_model(mesh: &Mesh) -> threemf::model::Model {
    let mut vertices = Vec::<[f32; 3]>::new();
    let mut indices = BTreeMap::<[u32; 3], usize>::new();
    let mut triangles = Vec::with_capacity(mesh.tris.len());
    for triangle in &mesh.tris {
        let mut face = [0_usize; 3];
        for (corner, vertex) in triangle.iter().enumerate() {
            let key = vertex.map(f32::to_bits);
            let index = *indices.entry(key).or_insert_with(|| {
                vertices.push(*vertex);
                vertices.len() - 1
            });
            face[corner] = index;
        }
        triangles.push(threemf::model::Triangle {
            v1: face[0],
            v2: face[1],
            v3: face[2],
        });
    }
    let mut model = threemf::model::Model::from(threemf::Mesh {
        vertices: threemf::model::Vertices {
            vertex: vertices
                .into_iter()
                .map(|vertex| threemf::model::Vertex {
                    x: f64::from(vertex[0]),
                    y: f64::from(vertex[1]),
                    z: f64::from(vertex[2]),
                })
                .collect(),
        },
        triangles: threemf::model::Triangles {
            triangle: triangles,
        },
    });
    model.unit = threemf::model::Unit::Millimeter;
    model
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_the_sample_stl() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/cube.stl");
        let mesh = load_model(&path).unwrap();
        assert_eq!(mesh.tris.len(), 12);
        assert_eq!(mesh.bounds().1, [10.0; 3]);
    }

    #[test]
    fn loads_the_overhang_fixture() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/overhang.stl");
        let mesh = load_model(&path).unwrap();
        assert_eq!(mesh.tris.len(), 18);
        assert_eq!(mesh.bounds().1, [10.0, 10.0, 13.0]);
    }

    #[test]
    fn loads_obj_geometry_through_the_shared_importer() {
        let path =
            std::env::temp_dir().join(format!("lumislice-shared-{}.obj", std::process::id()));
        std::fs::write(&path, "v 0 0 0\nv 10 0 0\nv 0 10 10\nf 1 2 3\n").unwrap();
        let mesh = load_model(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(mesh.tris.len(), 1);
        assert_eq!(mesh.tris[0][0], [0.0, 0.0, 0.0]);
        assert_eq!(mesh.tris[0][1], [10.0, 0.0, 0.0]);
        assert_eq!(mesh.tris[0][2], [0.0, 10.0, 10.0]);
    }

    #[test]
    fn prepared_model_exports_round_trip_stl_obj_and_3mf() {
        let mesh = load_model(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/cube.stl"))
            .unwrap();
        for extension in ["stl", "obj", "3mf"] {
            let path = std::env::temp_dir().join(format!(
                "lumislice-m2-roundtrip-{}.{extension}",
                std::process::id()
            ));
            let bytes = save_model(&mesh, &path).unwrap();
            assert!(bytes > 84);
            let loaded = load_model(&path).unwrap();
            std::fs::remove_file(path).unwrap();
            assert_eq!(loaded.tris.len(), 12, "{extension}");
            assert_eq!(loaded.bounds().0, [0.0; 3], "{extension}");
            assert_eq!(loaded.bounds().1, [10.0; 3], "{extension}");
        }
    }

    #[test]
    fn model_export_to_temporary_path_uses_final_target_format() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("exported.stl");
        let temporary = target.with_extension("stl.123-456.tmp");
        let mesh = load_model(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/cube.stl"))
            .unwrap();
        let bytes = save_model_with_format(&mesh, &temporary, &target).unwrap();
        assert_eq!(bytes, 84 + 12 * 50);
        assert!(temporary.is_file());
        assert!(!target.exists());
        std::fs::rename(&temporary, &target).unwrap();
        let loaded = load_model(&target).unwrap();
        assert_eq!(loaded.tris.len(), 12);
        assert_eq!(loaded.bounds().0, [0.0; 3]);
        assert_eq!(loaded.bounds().1, [10.0; 3]);
    }

    #[test]
    fn batch_export_sanitizes_deduplicates_and_enforces_collision_policy() {
        let directory =
            std::env::temp_dir().join(format!("lumislice-batch-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let mesh = load_model(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/cube.stl"))
            .unwrap();
        let mut scene = crate::scene::Scene::default();
        scene.add_model(
            "same/name".into(),
            None,
            std::sync::Arc::new(mesh.clone()),
            [100.0; 2],
        );
        scene.add_model(
            "same/name".into(),
            None,
            std::sync::Arc::new(mesh),
            [100.0; 2],
        );
        let entries = save_models_batch(
            scene.models(),
            &directory,
            "stl",
            BatchCollisionPolicy::Error,
        )
        .unwrap();
        assert_eq!(entries.len(), 2);
        assert_ne!(entries[0].path, entries[1].path);
        assert!(entries
            .iter()
            .all(|entry| entry.bytes > 84 && entry.path.exists()));
        assert!(save_models_batch(
            scene.models(),
            &directory,
            "stl",
            BatchCollisionPolicy::Error
        )
        .unwrap_err()
        .contains("overwrite"));
        let renamed = save_models_batch(
            scene.models(),
            &directory,
            "stl",
            BatchCollisionPolicy::Rename,
        )
        .unwrap();
        assert_eq!(renamed.len(), 2);
        assert!(renamed.iter().all(|entry| entry.path.exists()));
        let overwritten = save_models_batch(
            scene.models(),
            &directory,
            "stl",
            BatchCollisionPolicy::Overwrite,
        )
        .unwrap();
        assert_eq!(overwritten[0].path, entries[0].path);
        assert_eq!(overwritten[1].path, entries[1].path);
        assert!(directory.read_dir().unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("partial")
        }));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn converts_3mf_units_to_millimeters() {
        let source = threemf::Mesh {
            vertices: threemf::model::Vertices {
                vertex: vec![
                    threemf::model::Vertex {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    threemf::model::Vertex {
                        x: 1.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    threemf::model::Vertex {
                        x: 0.0,
                        y: 1.0,
                        z: 1.0,
                    },
                ],
            },
            triangles: threemf::model::Triangles {
                triangle: vec![threemf::model::Triangle {
                    v1: 0,
                    v2: 1,
                    v3: 2,
                }],
            },
        };
        let mut model = threemf::model::Model::from(source);
        model.unit = threemf::model::Unit::Centimeter;
        let path = std::env::temp_dir().join(format!("lumislice-gui-{}.3mf", std::process::id()));
        threemf::write(File::create(&path).unwrap(), model).unwrap();
        let mesh = load_model(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(mesh.tris.len(), 1);
        assert_eq!(mesh.tris[0][1], [10.0, 0.0, 0.0]);
    }

    fn triangle_mesh() -> threemf::Mesh {
        threemf::Mesh {
            vertices: threemf::model::Vertices {
                vertex: vec![
                    threemf::model::Vertex {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    threemf::model::Vertex {
                        x: 1.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    threemf::model::Vertex {
                        x: 0.0,
                        y: 1.0,
                        z: 0.0,
                    },
                ],
            },
            triangles: threemf::model::Triangles {
                triangle: vec![threemf::model::Triangle {
                    v1: 0,
                    v2: 1,
                    v3: 2,
                }],
            },
        }
    }

    #[test]
    fn applies_build_and_nested_component_transforms_only_to_build_items() {
        let mut model = threemf::model::Model::from(triangle_mesh());
        model.unit = threemf::model::Unit::Centimeter;
        model.resources.object.push(threemf::model::Object {
            id: 2,
            components: Some(threemf::model::Components {
                component: vec![threemf::model::Component {
                    objectid: 1,
                    transform: Some([2.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 2.0, 1.0, 0.0, 0.0]),
                }],
            }),
            ..Default::default()
        });
        model.resources.object.push(threemf::model::Object {
            id: 3,
            mesh: Some(triangle_mesh()),
            ..Default::default()
        });
        model.build.item[0].objectid = 2;
        model.build.item[0].transform =
            Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 10.0, 0.0, 5.0]);
        let path = std::env::temp_dir().join(format!(
            "lumislice-gui-components-{}.3mf",
            std::process::id()
        ));
        threemf::write(File::create(&path).unwrap(), model).unwrap();
        let mesh = load_model(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(mesh.tris.len(), 1);
        assert_eq!(mesh.tris[0][0], [110.0, 0.0, 50.0]);
        assert_eq!(mesh.tris[0][1], [130.0, 0.0, 50.0]);
        assert_eq!(mesh.tris[0][2], [110.0, 20.0, 50.0]);
    }

    #[test]
    fn mirrored_3mf_transform_reverses_triangle_winding() {
        let mut model = threemf::model::Model::from(triangle_mesh());
        model.build.item[0].transform =
            Some([-1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]);
        let path =
            std::env::temp_dir().join(format!("lumislice-gui-mirror-{}.3mf", std::process::id()));
        threemf::write(File::create(&path).unwrap(), model).unwrap();
        let mesh = load_model(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(mesh.tris[0][1], [0.0, 1.0, 0.0]);
        assert_eq!(mesh.tris[0][2], [-1.0, 0.0, 0.0]);
    }

    #[test]
    fn rejects_3mf_component_cycles() {
        let mut model = threemf::model::Model::default();
        model.resources.object.push(threemf::model::Object {
            id: 1,
            components: Some(threemf::model::Components {
                component: vec![threemf::model::Component {
                    objectid: 1,
                    transform: None,
                }],
            }),
            ..Default::default()
        });
        model.build.item.push(threemf::model::Item {
            objectid: 1,
            transform: None,
            partnumber: None,
        });
        let path =
            std::env::temp_dir().join(format!("lumislice-gui-cycle-{}.3mf", std::process::id()));
        threemf::write(File::create(&path).unwrap(), model).unwrap();
        let error = load_model(&path).unwrap_err();
        std::fs::remove_file(path).unwrap();
        assert!(error.contains("cycle"));
    }
}
