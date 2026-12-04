use bevy_asset::{Asset, Assets, Handle};
use bevy_color::{ColorToComponents, LinearRgba};
use bevy_ecs::{
    component::Component,
    entity::Entity,
    query::{Has, With},
    system::{Commands, Query, Res, ResMut},
};
use bevy_math::{Vec2, Vec4};
use bevy_reflect::TypePath;
use bevy_render::render_resource::{AsBindGroup, ShaderType};
use bevy_shader::ShaderRef;
use bevy_ui::ComputedNode;
use bevy_ui_render::ui_material::{MaterialNode, UiMaterial};
use bevy_ui_widgets::graph::GraphView;

use super::{FeathersGraphCanvas, NoGraphDotGrid};
use crate::{theme::UiTheme, tokens};

/// Distance between grid dots at zoom 1, in logical pixels.
const GRID_SPACING: f32 = 24.0;
/// The closest grid dots come on screen before every other row and column is dropped.
const MIN_GRID_SPACING: f32 = 12.0;
/// Radius of a grid dot, in logical pixels.
const DOT_RADIUS: f32 = 1.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, ShaderType)]
struct GraphBackdropUniform {
    dot: Vec4,
    lattice: Vec4,
    fade: Vec4,
}

/// Draws the dot grid of a graph canvas over its background.
#[derive(AsBindGroup, Asset, TypePath, Clone, Debug, Default)]
pub(crate) struct GraphBackdropMaterial {
    #[uniform(0)]
    uniform: GraphBackdropUniform,
}

impl UiMaterial for GraphBackdropMaterial {
    fn fragment_shader() -> ShaderRef {
        "embedded://bevy_feathers/assets/shaders/graph_backdrop.wesl".into()
    }
}

/// The dot grid material a canvas was given, which is the only one the canvas updates.
#[derive(Component, Debug)]
pub(crate) struct GraphDotGrid(Handle<GraphBackdropMaterial>);

/// The on-screen distance between grid dots at `zoom`, in logical pixels.
///
/// The grid doubles its spacing in canvas units whenever dots would come closer than
/// [`MIN_GRID_SPACING`], so at any zoom dots stay at least that far apart.
pub(crate) fn grid_spacing(zoom: f32) -> f32 {
    let mut spacing = GRID_SPACING * zoom.max(f32::EPSILON);
    while spacing < MIN_GRID_SPACING {
        spacing *= 2.0;
    }
    spacing
}

/// The opacity of dots on odd rows or columns at a dot `spacing` on screen: 1 at twice
/// [`MIN_GRID_SPACING`] and above, falling to 0 at the spacing where the grid doubles, so the
/// dots a doubling drops have already faded out.
pub(crate) fn grid_fade(spacing: f32) -> f32 {
    ((spacing - MIN_GRID_SPACING) / MIN_GRID_SPACING).clamp(0.0, 1.0)
}

/// Gives each feathers canvas its dot grid once, keeps the grid in step with the theme and the
/// view, and takes it away again when the canvas opts out with [`NoGraphDotGrid`].
pub(crate) fn update_graph_backdrops(
    q_canvas: Query<
        (
            Entity,
            &GraphView,
            &ComputedNode,
            Option<&GraphDotGrid>,
            Option<&MaterialNode<GraphBackdropMaterial>>,
            Has<NoGraphDotGrid>,
        ),
        With<FeathersGraphCanvas>,
    >,
    theme: Res<UiTheme>,
    mut materials: ResMut<Assets<GraphBackdropMaterial>>,
    mut commands: Commands,
) {
    for (canvas, view, computed, grid, material, opted_out) in &q_canvas {
        let ours = |material: &MaterialNode<GraphBackdropMaterial>| {
            grid.is_some_and(|grid| grid.0.id() == material.id())
        };
        if opted_out {
            if material.is_some_and(ours) {
                commands
                    .entity(canvas)
                    .remove::<MaterialNode<GraphBackdropMaterial>>();
            }
            continue;
        }
        let inverse = computed.inverse_scale_factor();
        let scale = if inverse > 0.0 && inverse.is_finite() {
            inverse.recip()
        } else {
            1.0
        };
        let logical_spacing = grid_spacing(view.zoom);
        let spacing = logical_spacing * scale;
        let origin = computed.border.min_inset + view.pan * scale;
        let period = 2.0 * spacing;
        let origin = Vec2::new(origin.x.rem_euclid(period), origin.y.rem_euclid(period));
        let uniform = GraphBackdropUniform {
            dot: LinearRgba::from(theme.color(&tokens::GRAPH_CANVAS_DOT)).to_vec4(),
            lattice: Vec4::new(origin.x, origin.y, spacing, DOT_RADIUS * scale),
            fade: Vec4::new(grid_fade(logical_spacing), 0.0, 0.0, 0.0),
        };
        match grid {
            Some(grid) => {
                if materials
                    .get(&grid.0)
                    .is_some_and(|current| current.uniform != uniform)
                    && let Some(mut current) = materials.get_mut(&grid.0)
                {
                    current.uniform = uniform;
                }
            }
            None => {
                let handle = materials.add(GraphBackdropMaterial { uniform });
                let mut entity = commands.entity(canvas);
                if material.is_none() {
                    entity.insert(MaterialNode(handle.clone()));
                }
                entity.insert(GraphDotGrid(handle));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_spacing_follows_zoom_and_never_crowds() {
        assert_eq!(grid_spacing(1.0), GRID_SPACING);
        assert_eq!(grid_spacing(2.0), 2.0 * GRID_SPACING);
        for step in 0..100 {
            let zoom = 0.25 + step as f32 * 0.0225;
            let spacing = grid_spacing(zoom);
            assert!(spacing >= MIN_GRID_SPACING);
            let canvas_units = spacing / zoom;
            let doublings = bevy_math::ops::log2(canvas_units / GRID_SPACING);
            assert!((doublings - doublings.round()).abs() < 1e-4);
        }
    }

    #[test]
    fn grid_shows_the_same_dots_on_both_sides_of_a_doubling() {
        let mut zoom = 1.0;
        while zoom > 0.01 {
            let fine = grid_spacing(zoom);
            let coarse = grid_spacing(zoom * 0.999);
            if coarse > fine * 1.5 {
                assert!(
                    grid_fade(fine) < 0.01,
                    "odd dots are gone before a doubling"
                );
                assert!(grid_fade(coarse) > 0.99, "and every dot shows after it");
                assert!((coarse - 2.0 * fine).abs() < 0.1);
            }
            zoom *= 0.999;
        }
        assert_eq!(grid_fade(GRID_SPACING), 1.0, "zoom 1 shows every dot");
    }
}
