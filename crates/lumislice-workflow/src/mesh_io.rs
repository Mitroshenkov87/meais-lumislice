use lumislice_slice::Mesh;
use std::collections::BTreeMap;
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
pub fn save_model(mesh: &Mesh, path: &Path) -> Result<usize, String> {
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
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| "The model file needs an STL, 3MF, or OBJ extension".to_owned())?;
    let file = File::create(path).map_err(|error| error.to_string())?;
    let mut writer = BufWriter::new(file);
    match extension.as_str() {
        "stl" => write_stl(mesh, &mut writer)?,
        "obj" => write_obj(mesh, &mut writer)?,
        "3mf" => threemf::write(writer, threemf_model(mesh)).map_err(|error| error.to_string())?,
        _ => return Err(format!("Unsupported model format: .{extension}")),
    }
    let bytes = std::fs::metadata(path)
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
