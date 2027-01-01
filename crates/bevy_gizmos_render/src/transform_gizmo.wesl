struct TransformGizmoUniform {
    clip_from_gizmo: mat4x4<f32>,
    colors: array<vec4<f32>, 4>,
}

@group(0) @binding(0) var<uniform> gizmo: TransformGizmoUniform;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
}

@vertex
fn vertex(@location(0) position_and_axis: vec4<f32>) -> VertexOutput {
    var out: VertexOutput;
    out.position = gizmo.clip_from_gizmo * vec4(position_and_axis.xyz, 1.0);
    out.color = gizmo.colors[u32(position_and_axis.w)];
    return out;
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    return in.color;
}
