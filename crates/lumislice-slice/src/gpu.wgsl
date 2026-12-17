struct Params {
    origin: vec2<f32>,
    scale: vec2<f32>,
    width: u32,
    height: u32,
    segment_count: u32,
    padding: u32,
};

struct Segment {
    a: vec2<f32>,
    b: vec2<f32>,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> segments: array<Segment>;
@group(0) @binding(2) var<storage, read_write> crossings: array<atomic<u32>>;
@group(0) @binding(3) var<storage, read_write> pixels: array<u32>;

fn finite(value: f32) -> bool {
    return value == value && abs(value) <= 3.402823466e38;
}

@compute @workgroup_size(64)
fn mark_crossings(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    if (index >= params.segment_count) {
        return;
    }
    let segment = segments[index];
    let y0 = segment.a.y;
    let y1 = segment.b.y;
    let low = min(y0, y1);
    let high = max(y0, y1);
    let raw_first = floor((low - params.origin.y) * params.scale.y - 0.5) - 1.0;
    let raw_last = ceil((high - params.origin.y) * params.scale.y - 0.5) + 1.0;
    if (!finite(raw_first) || !finite(raw_last) || raw_last < 0.0 || raw_first >= f32(params.height)) {
        return;
    }
    var first = 0u;
    if (raw_first > 0.0) {
        first = u32(raw_first);
    }
    var last = params.height - 1u;
    if (raw_last < f32(last)) {
        last = u32(max(raw_last, 0.0));
    }
    for (var py = first; py <= last; py += 1u) {
        let world_y = params.origin.y + (f32(py) + 0.5) / params.scale.y;
        if (!finite(world_y)) {
            continue;
        }
        if ((y0 <= world_y && y1 > world_y) || (y1 <= world_y && y0 > world_y)) {
            let dy = y1 - y0;
            if (!finite(dy) || dy == 0.0) {
                continue;
            }
            let fraction = (world_y - y0) / dy;
            let x = segment.a.x + (segment.b.x - segment.a.x) * fraction;
            let pixel_x = (x - params.origin.x) * params.scale.x;
            if (!finite(x) || !finite(pixel_x)) {
                continue;
            }
            let start = u32(clamp(ceil(pixel_x - 0.5), 0.0, f32(params.width)));
            let crossing = py * (params.width + 1u) + start;
            atomicXor(&crossings[crossing], 1u);
        }
    }
}

@compute @workgroup_size(64)
fn resolve_rows(@builtin(global_invocation_id) id: vec3<u32>) {
    let row = id.x;
    if (row >= params.height) {
        return;
    }
    var parity = 0u;
    let crossing_row = row * (params.width + 1u);
    let pixel_row = row * params.width;
    for (var x = 0u; x < params.width; x += 1u) {
        parity = parity ^ atomicLoad(&crossings[crossing_row + x]);
        pixels[pixel_row + x] = select(0u, 255u, (parity & 1u) != 0u);
    }
}
