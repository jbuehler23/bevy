import bevy_pbr::render::view_transformations::position_world_to_clip;
import user_material::displace;

@if(PREPASS_PIPELINE)
import bevy_pbr::prepass::{io::{Vertex, VertexOutput}, prepass::vertex_output};
@if(PREPASS_PIPELINE)
import bevy_render::globals::Globals;
@if(!PREPASS_PIPELINE)
import bevy_pbr::render::{
    forward_io::{Vertex, VertexOutput},
    mesh::vertex_output,
    mesh_view_bindings::globals,
};

@if(PREPASS_PIPELINE)
@group(0) @binding(1) var<uniform> globals: Globals;

@vertex
fn vertex(vertex: Vertex) -> VertexOutput {
    var out = vertex_output(vertex);
@if(VERTEX_UVS_A)
    let uv = out.uv;
@elif(VERTEX_UVS_B)
    let uv = out.uv_b;
@else
    let uv = vec2<f32>(0.0);

    out.world_position = vec4(displace(out.world_position.xyz, uv, globals.time), 1.0);
    out.position = position_world_to_clip(out.world_position.xyz);
@if(PREPASS_PIPELINE && UNCLIPPED_DEPTH_ORTHO_EMULATION) {
    out.unclipped_depth = out.position.z;
    out.position.z = min(out.position.z, 1.0);
}
@if(PREPASS_PIPELINE && MOTION_VECTOR_PREPASS) {
    let previous_time = globals.time - globals.delta_time;
    out.previous_world_position = vec4(
        displace(out.previous_world_position.xyz, uv, previous_time),
        1.0
    );
}
    return out;
}
