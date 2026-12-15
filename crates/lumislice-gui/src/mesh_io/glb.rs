use lumislice_slice::Mesh;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::path::Path;

const GLB_MAGIC: u32 = 0x4654_6C67;
const JSON_CHUNK: u32 = 0x4E4F_534A;
const BIN_CHUNK: u32 = 0x004E_4942;
const METERS_TO_MM: f32 = 1000.0;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    asset: Asset,
    #[serde(default)]
    scene: Option<usize>,
    #[serde(default)]
    scenes: Vec<Scene>,
    #[serde(default)]
    nodes: Vec<Node>,
    #[serde(default)]
    meshes: Vec<GltfMesh>,
    #[serde(default)]
    accessors: Vec<Accessor>,
    #[serde(default)]
    buffer_views: Vec<BufferView>,
    #[serde(default)]
    buffers: Vec<Buffer>,
}

#[derive(Deserialize)]
struct Asset {
    version: String,
}

#[derive(Deserialize)]
struct Scene {
    #[serde(default)]
    nodes: Vec<usize>,
}

#[derive(Deserialize)]
struct Node {
    #[serde(default)]
    children: Vec<usize>,
    mesh: Option<usize>,
    matrix: Option<[f64; 16]>,
    translation: Option<[f64; 3]>,
    rotation: Option<[f64; 4]>,
    scale: Option<[f64; 3]>,
}

#[derive(Deserialize)]
struct GltfMesh {
    primitives: Vec<Primitive>,
}

#[derive(Deserialize)]
struct Primitive {
    attributes: HashMap<String, usize>,
    indices: Option<usize>,
    mode: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Accessor {
    buffer_view: Option<usize>,
    #[serde(default)]
    byte_offset: usize,
    component_type: u32,
    count: usize,
    #[serde(rename = "type")]
    kind: String,
    sparse: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BufferView {
    buffer: usize,
    #[serde(default)]
    byte_offset: usize,
    byte_length: usize,
    byte_stride: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Buffer {
    byte_length: usize,
    uri: Option<String>,
}

pub fn load(path: &Path) -> Result<Mesh, String> {
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    load_bytes(&bytes)
}

fn load_bytes(bytes: &[u8]) -> Result<Mesh, String> {
    let (json, binary) = split_glb(bytes)?;
    let document: Document =
        serde_json::from_slice(json).map_err(|error| format!("Invalid GLB JSON: {error}"))?;
    if document.asset.version != "2.0" {
        return Err(format!(
            "Unsupported glTF version {}; expected 2.0",
            document.asset.version
        ));
    }
    if document.buffers.len() != 1 || document.buffers[0].uri.is_some() {
        return Err(
            "GLB geometry requires one embedded binary buffer; external buffers are unsupported"
                .into(),
        );
    }
    if document.buffers[0].byte_length > binary.len() {
        return Err("GLB binary buffer is shorter than its declared byteLength".into());
    }
    let roots = scene_roots(&document)?;
    let mut triangles = Vec::new();
    let mut stack = Vec::new();
    for root in roots {
        visit_node(
            &document,
            binary,
            root,
            &identity(),
            &mut stack,
            &mut triangles,
        )?;
    }
    Ok(Mesh { tris: triangles })
}

fn split_glb(bytes: &[u8]) -> Result<(&[u8], &[u8]), String> {
    if bytes.len() < 20 || read_u32(bytes, 0)? != GLB_MAGIC {
        return Err("Invalid GLB header".into());
    }
    if read_u32(bytes, 4)? != 2 {
        return Err("Unsupported GLB container version".into());
    }
    if read_u32(bytes, 8)? as usize != bytes.len() {
        return Err("GLB declared length does not match the file".into());
    }
    let json_len = read_u32(bytes, 12)? as usize;
    if read_u32(bytes, 16)? != JSON_CHUNK {
        return Err("GLB first chunk is not JSON".into());
    }
    let json_end = 20_usize
        .checked_add(json_len)
        .ok_or_else(|| "GLB JSON chunk length overflow".to_owned())?;
    if json_end + 8 > bytes.len() {
        return Err("GLB JSON or binary chunk is truncated".into());
    }
    let binary_len = read_u32(bytes, json_end)? as usize;
    if read_u32(bytes, json_end + 4)? != BIN_CHUNK {
        return Err("GLB second chunk is not binary data".into());
    }
    let binary_start = json_end + 8;
    let binary_end = binary_start
        .checked_add(binary_len)
        .ok_or_else(|| "GLB binary chunk length overflow".to_owned())?;
    if binary_end != bytes.len() {
        return Err("GLB binary chunk length does not match the file".into());
    }
    Ok((&bytes[20..json_end], &bytes[binary_start..binary_end]))
}

fn scene_roots(document: &Document) -> Result<Vec<usize>, String> {
    if !document.scenes.is_empty() {
        let scene = document.scene.unwrap_or(0);
        return document
            .scenes
            .get(scene)
            .map(|scene| scene.nodes.clone())
            .ok_or_else(|| "GLB default scene index is out of bounds".into());
    }
    let children: HashSet<usize> = document
        .nodes
        .iter()
        .flat_map(|node| node.children.iter().copied())
        .collect();
    Ok((0..document.nodes.len())
        .filter(|index| !children.contains(index))
        .collect())
}

fn visit_node(
    document: &Document,
    binary: &[u8],
    index: usize,
    parent: &[f64; 16],
    stack: &mut Vec<usize>,
    triangles: &mut Vec<[[f32; 3]; 3]>,
) -> Result<(), String> {
    if stack.contains(&index) {
        return Err(format!("GLB node cycle at node {index}"));
    }
    if stack.len() >= 128 {
        return Err("GLB node nesting exceeds 128 levels".into());
    }
    let node = document
        .nodes
        .get(index)
        .ok_or_else(|| format!("GLB node index {index} is out of bounds"))?;
    let transform = multiply(parent, &node_transform(node));
    stack.push(index);
    let result = (|| {
        if let Some(mesh_index) = node.mesh {
            let mesh = document
                .meshes
                .get(mesh_index)
                .ok_or_else(|| format!("GLB mesh index {mesh_index} is out of bounds"))?;
            let mirror = determinant(&transform) < 0.0;
            for primitive in &mesh.primitives {
                if primitive.mode.unwrap_or(4) != 4 {
                    continue;
                }
                let position_index = primitive
                    .attributes
                    .get("POSITION")
                    .copied()
                    .ok_or_else(|| "GLB triangle primitive has no POSITION accessor".to_owned())?;
                let positions = read_positions(document, binary, position_index)?;
                let indices = match primitive.indices {
                    Some(index) => read_indices(document, binary, index)?,
                    None => (0..u32::try_from(positions.len()).map_err(|_| {
                        "GLB position count exceeds unindexed vertex range".to_owned()
                    })?)
                        .collect(),
                };
                if indices.len() % 3 != 0 {
                    return Err("GLB triangle index count is not divisible by three".into());
                }
                for indices in indices.chunks_exact(3) {
                    let mut triangle = [[0.0; 3]; 3];
                    for (corner, index) in indices.iter().copied().enumerate() {
                        let position = positions
                            .get(index as usize)
                            .ok_or_else(|| "GLB vertex index is out of bounds".to_owned())?;
                        let point = transform_point(&transform, *position);
                        triangle[corner] = [
                            point[0] as f32 * METERS_TO_MM,
                            point[1] as f32 * METERS_TO_MM,
                            point[2] as f32 * METERS_TO_MM,
                        ];
                    }
                    if mirror {
                        triangle.swap(1, 2);
                    }
                    triangles.push(triangle);
                }
            }
        }
        for child in &node.children {
            visit_node(document, binary, *child, &transform, stack, triangles)?;
        }
        Ok(())
    })();
    stack.pop();
    result
}

fn node_transform(node: &Node) -> [f64; 16] {
    if let Some(matrix) = node.matrix {
        return matrix;
    }
    let [tx, ty, tz] = node.translation.unwrap_or([0.0; 3]);
    let [x, y, z, w] = node.rotation.unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let [sx, sy, sz] = node.scale.unwrap_or([1.0; 3]);
    [
        (1.0 - 2.0 * y * y - 2.0 * z * z) * sx,
        (2.0 * x * y + 2.0 * w * z) * sx,
        (2.0 * x * z - 2.0 * w * y) * sx,
        0.0,
        (2.0 * x * y - 2.0 * w * z) * sy,
        (1.0 - 2.0 * x * x - 2.0 * z * z) * sy,
        (2.0 * y * z + 2.0 * w * x) * sy,
        0.0,
        (2.0 * x * z + 2.0 * w * y) * sz,
        (2.0 * y * z - 2.0 * w * x) * sz,
        (1.0 - 2.0 * x * x - 2.0 * y * y) * sz,
        0.0,
        tx,
        ty,
        tz,
        1.0,
    ]
}

fn identity() -> [f64; 16] {
    [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

fn multiply(left: &[f64; 16], right: &[f64; 16]) -> [f64; 16] {
    let mut output = [0.0; 16];
    for column in 0..4 {
        for row in 0..4 {
            output[column * 4 + row] = (0..4)
                .map(|index| left[index * 4 + row] * right[column * 4 + index])
                .sum();
        }
    }
    output
}

fn transform_point(transform: &[f64; 16], point: [f32; 3]) -> [f64; 3] {
    let point = [
        f64::from(point[0]),
        f64::from(point[1]),
        f64::from(point[2]),
    ];
    let mut output = [0.0; 3];
    for (row, value) in output.iter_mut().enumerate() {
        *value = transform[12 + row]
            + transform[row] * point[0]
            + transform[4 + row] * point[1]
            + transform[8 + row] * point[2];
    }
    output
}

fn determinant(matrix: &[f64; 16]) -> f64 {
    matrix[0] * (matrix[5] * matrix[10] - matrix[6] * matrix[9])
        - matrix[4] * (matrix[1] * matrix[10] - matrix[2] * matrix[9])
        + matrix[8] * (matrix[1] * matrix[6] - matrix[2] * matrix[5])
}

fn read_positions(
    document: &Document,
    binary: &[u8],
    index: usize,
) -> Result<Vec<[f32; 3]>, String> {
    let accessor = accessor(document, index, 5126, "VEC3")?;
    let view = buffer_view(document, accessor)?;
    let stride = view.byte_stride.unwrap_or(12);
    if stride < 12 {
        return Err("GLB POSITION byteStride is smaller than 12 bytes".into());
    }
    validate_accessor(accessor, view, 12, stride, binary.len())?;
    let start = view.byte_offset + accessor.byte_offset;
    (0..accessor.count)
        .map(|item| {
            let offset = start + item * stride;
            Ok([
                read_f32(binary, offset)?,
                read_f32(binary, offset + 4)?,
                read_f32(binary, offset + 8)?,
            ])
        })
        .collect()
}

fn read_indices(document: &Document, binary: &[u8], index: usize) -> Result<Vec<u32>, String> {
    let component_type = document
        .accessors
        .get(index)
        .ok_or_else(|| format!("GLB accessor index {index} is out of bounds"))?
        .component_type;
    let component_size = match component_type {
        5121 => 1,
        5123 => 2,
        5125 => 4,
        _ => return Err("GLB indices must use unsigned byte, short, or int components".into()),
    };
    let accessor = accessor(document, index, component_type, "SCALAR")?;
    let view = buffer_view(document, accessor)?;
    let stride = view.byte_stride.unwrap_or(component_size);
    if stride < component_size {
        return Err("GLB index byteStride is smaller than its component".into());
    }
    validate_accessor(accessor, view, component_size, stride, binary.len())?;
    let start = view.byte_offset + accessor.byte_offset;
    (0..accessor.count)
        .map(|item| {
            let offset = start + item * stride;
            match component_type {
                5121 => Ok(u32::from(binary[offset])),
                5123 => Ok(u32::from(read_u16(binary, offset)?)),
                5125 => read_u32(binary, offset),
                _ => unreachable!(),
            }
        })
        .collect()
}

fn accessor<'a>(
    document: &'a Document,
    index: usize,
    component: u32,
    kind: &str,
) -> Result<&'a Accessor, String> {
    let accessor = document
        .accessors
        .get(index)
        .ok_or_else(|| format!("GLB accessor index {index} is out of bounds"))?;
    if accessor.component_type != component || accessor.kind != kind {
        return Err(format!(
            "GLB accessor {index} has an unexpected component or type"
        ));
    }
    if accessor.sparse.is_some() {
        return Err("GLB sparse accessors are unsupported".into());
    }
    Ok(accessor)
}

fn buffer_view<'a>(document: &'a Document, accessor: &Accessor) -> Result<&'a BufferView, String> {
    let index = accessor
        .buffer_view
        .ok_or_else(|| "GLB accessor has no bufferView".to_owned())?;
    let view = document
        .buffer_views
        .get(index)
        .ok_or_else(|| format!("GLB bufferView index {index} is out of bounds"))?;
    if view.buffer != 0 {
        return Err("GLB accessor refers to a non-embedded buffer".into());
    }
    Ok(view)
}

fn validate_accessor(
    accessor: &Accessor,
    view: &BufferView,
    element_size: usize,
    stride: usize,
    binary_len: usize,
) -> Result<(), String> {
    let view_end = view
        .byte_offset
        .checked_add(view.byte_length)
        .ok_or_else(|| "GLB bufferView range overflow".to_owned())?;
    if view_end > binary_len {
        return Err(format!(
            "GLB bufferView range {}..{view_end} exceeds binary chunk length {binary_len}",
            view.byte_offset
        ));
    }
    if accessor.count == 0 {
        return Ok(());
    }
    let relative_end = (accessor.count - 1)
        .checked_mul(stride)
        .and_then(|offset| accessor.byte_offset.checked_add(offset))
        .and_then(|offset| offset.checked_add(element_size))
        .ok_or_else(|| "GLB accessor range overflow".to_owned())?;
    if relative_end > view.byte_length {
        return Err("GLB accessor exceeds its bufferView".into());
    }
    Ok(())
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let data = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| "GLB data is truncated".to_owned())?;
    Ok(u16::from_le_bytes(data.try_into().unwrap()))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let data = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| "GLB data is truncated".to_owned())?;
    Ok(u32::from_le_bytes(data.try_into().unwrap()))
}

fn read_f32(bytes: &[u8], offset: usize) -> Result<f32, String> {
    Ok(f32::from_bits(read_u32(bytes, offset)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Vec<u8> {
        let positions: Vec<f32> = vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let mut binary = Vec::new();
        for value in positions {
            binary.extend_from_slice(&value.to_le_bytes());
        }
        for value in [0_u16, 1, 2] {
            binary.extend_from_slice(&value.to_le_bytes());
        }
        binary.resize(44, 0);
        let document = json!({
            "asset": { "version": "2.0" },
            "scene": 0,
            "scenes": [{ "nodes": [0] }],
            "nodes": [
                { "translation": [1.0, 0.0, 0.0], "children": [1] },
                { "mesh": 0, "scale": [2.0, 2.0, 2.0] }
            ],
            "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 }, "indices": 1 }] }],
            "accessors": [
                { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3" },
                { "bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR" }
            ],
            "bufferViews": [
                { "buffer": 0, "byteOffset": 0, "byteLength": 36 },
                { "buffer": 0, "byteOffset": 36, "byteLength": 6 }
            ],
            "buffers": [{ "byteLength": 42 }]
        });
        wrap_glb(&document, binary)
    }

    fn wrap_glb(document: &serde_json::Value, mut binary: Vec<u8>) -> Vec<u8> {
        while binary.len() % 4 != 0 {
            binary.push(0);
        }
        let mut json = serde_json::to_vec(document).unwrap();
        while json.len() % 4 != 0 {
            json.push(b' ');
        }
        let length = 12 + 8 + json.len() + 8 + binary.len();
        let mut output = Vec::new();
        output.extend_from_slice(&GLB_MAGIC.to_le_bytes());
        output.extend_from_slice(&2_u32.to_le_bytes());
        output.extend_from_slice(&(length as u32).to_le_bytes());
        output.extend_from_slice(&(json.len() as u32).to_le_bytes());
        output.extend_from_slice(&JSON_CHUNK.to_le_bytes());
        output.extend_from_slice(&json);
        output.extend_from_slice(&(binary.len() as u32).to_le_bytes());
        output.extend_from_slice(&BIN_CHUNK.to_le_bytes());
        output.extend_from_slice(&binary);
        output
    }

    #[test]
    fn loads_nested_node_transforms_and_converts_meters_to_millimeters() {
        let mesh = load_bytes(&fixture()).unwrap();
        assert_eq!(mesh.tris.len(), 1);
        assert_eq!(mesh.tris[0][0], [1000.0, 0.0, 0.0]);
        assert_eq!(mesh.tris[0][1], [3000.0, 0.0, 0.0]);
        assert_eq!(mesh.tris[0][2], [1000.0, 2000.0, 0.0]);
    }

    #[test]
    fn loads_unindexed_interleaved_positions_and_node_matrices() {
        let mut binary = Vec::new();
        for position in [[0.0_f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for value in position.into_iter().chain([0.0, 0.0, 1.0]) {
                binary.extend_from_slice(&value.to_le_bytes());
            }
        }
        let document = json!({
            "asset": { "version": "2.0" },
            "nodes": [{
                "mesh": 0,
                "matrix": [2.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 1.0, 0.0, 0.0, 1.0]
            }],
            "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 } }] }],
            "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3" }],
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": 72, "byteStride": 24 }],
            "buffers": [{ "byteLength": 72 }]
        });
        let mesh = load_bytes(&wrap_glb(&document, binary)).unwrap();
        assert_eq!(mesh.tris.len(), 1);
        assert_eq!(mesh.tris[0][0], [1000.0, 0.0, 0.0]);
        assert_eq!(mesh.tris[0][1], [3000.0, 0.0, 0.0]);
        assert_eq!(mesh.tris[0][2], [1000.0, 2000.0, 0.0]);
    }

    #[test]
    fn rejects_truncated_glb() {
        let mut bytes = fixture();
        bytes.truncate(bytes.len() - 1);
        assert!(load_bytes(&bytes).is_err());
    }
}
