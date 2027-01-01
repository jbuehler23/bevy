import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
@if(COMPOSITING_SPACE_SRGB)
import bevy_render::color_operations::linear_to_srgb;
@if(COMPOSITING_SPACE_OKLAB)
import bevy_render::color_operations::linear_rgb_to_oklab;

@group(0) @binding(0) var handles: texture_2d<f32>;
@group(0) @binding(1) var handles_sampler: sampler;

/// Writes the handles in the compositing space of the view.
@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let premultiplied = textureSample(handles, handles_sampler, in.uv);
    let alpha = premultiplied.a;
    if alpha == 0.0 {
        return vec4(0.0);
    }
    var color = premultiplied.rgb / alpha;
    @if(COMPOSITING_SPACE_SRGB)
    color = linear_to_srgb(color);
    @if(COMPOSITING_SPACE_OKLAB)
    color = linear_rgb_to_oklab(color);
    return vec4(color * alpha, alpha);
}
