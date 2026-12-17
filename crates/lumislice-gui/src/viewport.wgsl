struct Camera {
    view_projection: mat4x4<f32>,
};

@group(0) @binding(0)
var<uniform> camera: Camera;

struct Lighting {
    direction: vec3<f32>,
    intensity: f32,
};

@group(0) @binding(1)
var<uniform> lighting: Lighting;

struct Section {
    normal: vec3<f32>,
    offset: f32,
    enabled: f32,
};

@group(0) @binding(2)
var<uniform> section: Section;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) color: vec4<f32>,
    @location(2) world_position: vec3<f32>,
};

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;
    output.position = camera.view_projection * vec4<f32>(input.position, 1.0);
    output.normal = input.normal;
    output.color = input.color;
    output.world_position = input.position;
    return output;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    if section.enabled > 0.5 && dot(input.world_position, section.normal) < section.offset - 0.0001 {
        discard;
    }
    let diffuse = abs(dot(normalize(input.normal), normalize(lighting.direction)));
    let light = (0.38 + 0.62 * diffuse) * lighting.intensity;
    return vec4<f32>(input.color.rgb * light, input.color.a);
}
