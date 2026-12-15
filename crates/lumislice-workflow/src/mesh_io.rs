use lumislice_slice::Mesh;
use std::fs::File;
use std::path::Path;

pub fn load_model(path: &Path) -> Result<Mesh, String> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| "The model file needs an STL, 3MF, or OBJ extension".to_owned())?;
    let mesh = match extension.as_str() {
        "stl" => load_stl(path)?,
        "3mf" => load_3mf(path)?,
        "obj" => load_obj(path)?,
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
        for object in model.resources.object {
            let Some(mesh) = object.mesh else {
                continue;
            };
            for triangle in mesh.triangles.triangle {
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
                    output[corner] = [
                        vertex.x as f32 * scale,
                        vertex.y as f32 * scale,
                        vertex.z as f32 * scale,
                    ];
                }
                tris.push(output);
            }
        }
    }
    Ok(Mesh { tris })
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
}
