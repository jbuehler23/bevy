//! Draws the dot grid of a graph canvas, following its pan and zoom, over its background.
//!
//! Dots on odd rows or columns fade as the spacing nears the point where the grid doubles it, so
//! a doubling never pops.
import bevy_ui_render::ui_vertex_output::UiVertexOutput;
import bevy_ui_render::ui::sd_rounded_box;

struct GraphBackdrop {
    dot: vec4<f32>,
    /// x, y: where a dot on an even row and column sits, z: dot spacing, w: dot radius, all in
    /// physical pixels.
    lattice: vec4<f32>,
    /// x: opacity of dots on odd rows or columns.
    fade: vec4<f32>,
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
    let odd = abs(index) % vec2(2.0) > vec2(0.5);
    let fade = select(1.0, backdrop.fade.x, any(odd));
    let dot = clamp(backdrop.lattice.w - length(p - center) + 0.5, 0.0, 1.0) * backdrop.dot.a * fade;

    let outside = sd_rounded_box((in.uv - 0.5) * in.size, in.size, in.border_radius_x, in.border_radius_y);
    return vec4(backdrop.dot.rgb, dot * smoothstep(0.5, -0.5, outside));
}
