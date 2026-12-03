//! Draws the dot grid of a graph canvas, following its pan and zoom, over its background.
import bevy_ui_render::ui_vertex_output::UiVertexOutput;
import bevy_ui_render::ui::sd_rounded_box;

struct GraphBackdrop {
    dot: vec4<f32>,
    /// x, y: where a dot sits, z: dot spacing, w: dot radius, all in physical pixels.
    lattice: vec4<f32>,
}

@group(1) @binding(0) var<uniform> backdrop: GraphBackdrop;

@fragment
fn fragment(in: UiVertexOutput) -> @location(0) vec4<f32> {
    let p = in.uv * in.size;
    let origin = backdrop.lattice.xy;
    let spacing = backdrop.lattice.z;
    let index = round((p - origin) / spacing);
    // Each dot is centered on a physical pixel, so dots stay crisp at any pan and zoom.
    let center = floor(origin + index * spacing) + 0.5;
    let dot = clamp(backdrop.lattice.w - length(p - center) + 0.5, 0.0, 1.0) * backdrop.dot.a;

    let outside = sd_rounded_box((in.uv - 0.5) * in.size, in.size, in.border_radius_x, in.border_radius_y);
    return vec4(backdrop.dot.rgb, dot * smoothstep(0.5, -0.5, outside));
}
