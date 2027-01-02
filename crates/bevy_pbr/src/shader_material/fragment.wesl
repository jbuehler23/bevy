import bevy_pbr::render::pbr_types;
import user_material::surface;

@if(PREPASS_PIPELINE)
import bevy_pbr::prepass::io::{VertexOutput, FragmentOutput};
@if(PREPASS_PIPELINE && DEFERRED_PREPASS)
import bevy_pbr::deferred::functions::deferred_output;
@if(PREPASS_PIPELINE && !DEFERRED_PREPASS)
import bevy_pbr::render::{
    mesh_bindings::mesh,
    pbr_bindings::material,
    pbr_functions::{prepare_world_normal, winding_corrected_front_facing},
    pbr_prepass_functions::{
        calculate_motion_vector,
        prepass_alpha_discard,
    },
};
@if(PREPASS_PIPELINE && !DEFERRED_PREPASS && MAY_DISCARD)
import bevy_pbr::render::pbr_prepass_functions::prepass_base_color;
@if(PREPASS_PIPELINE)
import bevy_render::globals::Globals;
@if(!PREPASS_PIPELINE)
import bevy_pbr::render::{
    mesh_view_bindings::globals,
    forward_io::{VertexOutput, FragmentOutput},
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
};
@if(!PREPASS_PIPELINE || DEFERRED_PREPASS)
import bevy_pbr::{
    decal::clustered::apply_decals,
    render::{pbr_fragment::pbr_input_from_standard_material, pbr_functions::alpha_discard},
};
@if(VISIBILITY_RANGE_DITHER)
import bevy_pbr::render::pbr_functions::visibility_range_dither;
@if(MATERIAL_OIT_ENABLED)
import bevy_core_pipeline::oit::draw::oit_draw;

@if(PREPASS_PIPELINE)
@group(0) @binding(1) var<uniform> globals: Globals;

fn uv_of(in: VertexOutput) -> vec2<f32> {
@if(VERTEX_UVS_A)
    return in.uv;
@elif(VERTEX_UVS_B)
    return in.uv_b;
@else
    return vec2<f32>(0.0);
}

@if(!PREPASS_PIPELINE || DEFERRED_PREPASS)
@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
@if(VISIBILITY_RANGE_DITHER)
    visibility_range_dither(in.position, in.visibility_range_dither);

    var pbr_input = surface(
        pbr_input_from_standard_material(in, is_front),
        uv_of(in),
        globals.time
    );
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color
    );
    apply_decals(&pbr_input);

@if(PREPASS_PIPELINE)
    let out = deferred_output(in, pbr_input);
@if(!PREPASS_PIPELINE)
    var out: FragmentOutput;
@if(!PREPASS_PIPELINE)
    if (pbr_input.material.flags & pbr_types::STANDARD_MATERIAL_FLAGS_UNLIT_BIT) == 0u {
        out.color = apply_pbr_lighting(pbr_input);
    } else {
        out.color = pbr_input.material.base_color;
    }
@if(!PREPASS_PIPELINE)
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);

@if(MATERIAL_OIT_ENABLED) {
    let alpha_mode = pbr_input.material.flags & pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_RESERVED_BITS;
    if alpha_mode == pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_BLEND {
        oit_draw(in.position, vec4(out.color.rgb * out.color.a, out.color.a));
        discard;
    }
    if alpha_mode == pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_PREMULTIPLIED
        || alpha_mode == pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_ADD {
        oit_draw(in.position, out.color);
        discard;
    }
}

    return out;
}

// The prepass and shadow maps only have the factors of the standard material, and its base color texture if the alpha
// matters.
@if(PREPASS_PIPELINE && !DEFERRED_PREPASS)
fn prepass_surface(in: VertexOutput, is_front: bool) -> pbr_types::PbrInput {
@if(VISIBILITY_RANGE_DITHER)
    visibility_range_dither(in.position, in.visibility_range_dither);

    var pbr_input = pbr_types::pbr_input_new();
    pbr_input.material = material;
@if(MAY_DISCARD)
    pbr_input.material.base_color = prepass_base_color(in);
    pbr_input.flags = mesh[in.instance_index].flags;
    pbr_input.frag_coord = in.position;
    pbr_input.world_position = in.world_position;
@if(NORMAL_PREPASS) {
    pbr_input.world_normal = prepare_world_normal(
        in.world_normal,
        (material.flags & pbr_types::STANDARD_MATERIAL_FLAGS_DOUBLE_SIDED_BIT) != 0u,
        winding_corrected_front_facing(pbr_input.flags, is_front),
    );
    pbr_input.N = normalize(pbr_input.world_normal);
}
    pbr_input = surface(pbr_input, uv_of(in), globals.time);
@if(MAY_DISCARD)
    prepass_alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color
    );
    return pbr_input;
}

@if(PREPASS_PIPELINE && !DEFERRED_PREPASS && PREPASS_FRAGMENT)
@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    let pbr_input = prepass_surface(in, is_front);
    var out: FragmentOutput;
@if(UNCLIPPED_DEPTH_ORTHO_EMULATION)
    out.frag_depth = in.unclipped_depth;
@if(NORMAL_PREPASS)
    out.normal = vec4(pbr_input.N * 0.5 + vec3(0.5), 1.0);
@if(MOTION_VECTOR_PREPASS)
    out.motion_vector = calculate_motion_vector(in.world_position, in.previous_world_position);
    return out;
}

@if(PREPASS_PIPELINE && !DEFERRED_PREPASS && !PREPASS_FRAGMENT)
@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) {
    _ = prepass_surface(in, is_front).flags;
}
