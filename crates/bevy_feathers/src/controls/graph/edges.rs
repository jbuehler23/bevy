use bevy_asset::{Asset, Assets, Handle};
use bevy_color::{Alpha, Color, ColorToComponents, LinearRgba, Luminance};
use bevy_ecs::{
    change_detection::DetectChanges,
    component::Component,
    entity::{Entity, EntityHashMap, EntityHashSet},
    hierarchy::{ChildOf, Children},
    lifecycle::{Insert, Remove},
    observer::On,
    query::{Added, Changed, Or, With, Without},
    system::{Commands, Query, Res, ResMut},
    world::Ref,
};
use bevy_math::{ops, Dir2, Rect, Rot2, Vec2, Vec4};
use bevy_picking::Pickable;
use bevy_reflect::TypePath;
use bevy_render::render_resource::{AsBindGroup, RenderPipelineDescriptor, ShaderType};
use bevy_shader::{ShaderDefVal, ShaderRef};
use bevy_ui::{
    percent, px, ComputedNode, Display, LayoutConfig, Node, PositionType, UiTransform, Val2,
};
use bevy_ui_render::ui_material::{MaterialNode, UiMaterial, UiMaterialKey};
use bevy_ui_widgets::graph::{
    EdgePath, EdgeRouting, EdgeState, GraphCanvasLayers, GraphEdge, InGraphCanvas,
    MAX_EDGE_SEGMENTS,
};

use super::{FeathersGraphCanvas, GraphEdgeStyle, GraphEdgeTone};
use crate::{theme::UiTheme, tokens};

/// Length of each arrowhead wing, in canvas units, so the arrowhead scales with the content.
pub(crate) const ARROW_LENGTH: f32 = 8.0;
/// The shortest an arrowhead wing gets on screen, in logical pixels, down to [`HOLD_ZOOM`].
const MIN_ARROW_LENGTH: f32 = 5.0;
/// Angle between each arrowhead wing and the edge, in radians.
pub(crate) const ARROW_SPREAD: f32 = 0.42;
/// Down to this zoom, strokes keep their width on screen and arrowheads their smallest screen
/// size. Below it both shrink with the content, so parallel lanes, which scale, stay apart.
const HOLD_ZOOM: f32 = 0.4;
/// Below this zoom edges fade out.
const FADE_ZOOM: f32 = 0.1;
/// The zoom at which edges have faded out. Down to it a stroke and its antialiasing fit inside
/// the edge's draw node, so no edge is ever drawn cut by its box.
const BOX_ZOOM: f32 = 0.05;
/// How far a path's control points may lie from the rebuilt class curve, in canvas units.
const CLASS_TOLERANCE: f32 = 0.01;
/// Control points of the longest path: three per segment and the last end point.
const PATH_POINTS: usize = 3 * MAX_EDGE_SEGMENTS + 1;
/// Uniform vectors holding the control points, two points each.
const PATH_VECTORS: usize = 20;
const _: () = assert!(PATH_VECTORS * 2 >= PATH_POINTS);

const EDGE_SHADER: &str = "embedded://bevy_feathers/assets/shaders/graph_edge.wesl";

pub(crate) const TONE_COUNT: usize = 8;
const BASE: usize = TONE_COUNT;
const EMPHASIZED: usize = TONE_COUNT + 1;
const HOVERED: usize = TONE_COUNT + 2;
const CONTAINERS: usize = TONE_COUNT + 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, ShaderType)]
struct EdgeClassUniform {
    color: Vec4,
    params: Vec4,
    arrow: Vec4,
    fade: Vec4,
}

/// Where edges fade: local units per screen pixel at which the fade starts and at which it ends.
fn fade_range() -> Vec4 {
    Vec4::new(FADE_ZOOM.recip(), BOX_ZOOM.recip(), 0.0, 0.0)
}

/// Draws every forward edge of one tone on one canvas, rebuilding the curve from the node size.
#[derive(AsBindGroup, Asset, TypePath, Clone, Debug, Default)]
pub(crate) struct EdgeClassMaterial {
    #[uniform(0)]
    uniform: EdgeClassUniform,
}

impl UiMaterial for EdgeClassMaterial {
    fn fragment_shader() -> ShaderRef {
        EDGE_SHADER.into()
    }

    fn specialize(descriptor: &mut RenderPipelineDescriptor, _key: UiMaterialKey<Self>) {
        if let Some(fragment) = descriptor.fragment.as_mut() {
            fragment
                .shader_defs
                .push(ShaderDefVal::Bool("EDGE_CLASS".into(), true));
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, ShaderType)]
struct EdgePathUniform {
    color: Vec4,
    params: Vec4,
    tip: Vec4,
    info: Vec4,
    fade: Vec4,
    points: [Vec4; PATH_VECTORS],
}

/// Draws one edge from control points in its uniform.
#[derive(AsBindGroup, Asset, TypePath, Clone, Debug, Default)]
pub(crate) struct EdgePathMaterial {
    #[uniform(0)]
    uniform: EdgePathUniform,
}

impl UiMaterial for EdgePathMaterial {
    fn fragment_shader() -> ShaderRef {
        EDGE_SHADER.into()
    }
}

/// Where an edge's draw node goes: a tone's class container, or one of the containers whose
/// edges each have their own material.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tier {
    Hidden,
    Class(usize),
    Base,
    Emphasized,
    Hovered,
}

impl Tier {
    fn container(self) -> usize {
        match self {
            Tier::Class(tone) => tone,
            Tier::Hidden | Tier::Base => BASE,
            Tier::Emphasized => EMPHASIZED,
            Tier::Hovered => HOVERED,
        }
    }
}

/// The material on an edge's draw node.
#[derive(Clone, Debug, PartialEq)]
enum Paint {
    Class(usize),
    Path(Handle<EdgePathMaterial>),
}

/// Edge drawing state of a [`FeathersGraphCanvas`].
#[derive(Component, Debug)]
pub(crate) struct GraphEdgeDraw {
    /// Tier-major containers in the underlay: one per tone for class edges, then edges with
    /// their own material at rest, emphasized and hovered.
    containers: [Entity; CONTAINERS],
    classes: [Handle<EdgeClassMaterial>; TONE_COUNT],
    scale: f32,
    dimmed: usize,
    dim_shown: Option<bool>,
}

/// The draw node of a [`GraphEdge`] on a [`FeathersGraphCanvas`].
#[derive(Component, Debug)]
pub(crate) struct EdgeStroke {
    node: Entity,
    canvas: Entity,
    container: Entity,
    paint: Paint,
    dimmed: bool,
}

#[cfg(test)]
impl GraphEdgeDraw {
    pub(crate) fn container(&self, tone: usize) -> Entity {
        self.containers[tone]
    }

    pub(crate) fn base_container(&self) -> Entity {
        self.containers[BASE]
    }

    pub(crate) fn class(&self, tone: usize) -> &Handle<EdgeClassMaterial> {
        &self.classes[tone]
    }
}

#[cfg(test)]
impl EdgeStroke {
    pub(crate) fn node(&self) -> Entity {
        self.node
    }
}

/// Marks the UI node that draws an edge.
#[derive(Component, Debug)]
pub(crate) struct EdgeStrokeNode;

/// Stroke sizes of one canvas. The half width is in logical pixels on screen; the rest are in
/// canvas units.
#[derive(Clone, Copy, Debug)]
struct EdgeLook {
    half_width: f32,
    /// How far a stroke and its antialiasing reach from the path at any zoom down to
    /// [`BOX_ZOOM`].
    reach: f32,
    /// The longest an arrowhead wing gets.
    arrow: f32,
    /// The margin around a class curve that holds its stroke and arrowhead.
    pad: f32,
    min_handle: f32,
    scale: f32,
}

impl EdgeLook {
    fn new(style: &GraphEdgeStyle, routing: &EdgeRouting, scale: f32) -> Self {
        let half_width = setting(style.width) / 2.0;
        let held = BOX_ZOOM.max(HOLD_ZOOM);
        let reach = half_width / held + 0.5 / BOX_ZOOM + 1.0;
        let arrow = ARROW_LENGTH.max(MIN_ARROW_LENGTH / held);
        Self {
            half_width,
            reach,
            arrow,
            pad: reach + arrow * ops::sin(ARROW_SPREAD),
            min_handle: setting(routing.min_handle),
            scale,
        }
    }
}

fn setting(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

/// How a path fits the forward class: the box of the canonical curve in content space and the
/// flip and quarter turn that map the canonical curve onto the path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ClassFit {
    pub(crate) center: Vec2,
    pub(crate) size: Vec2,
    pub(crate) rotation: Rot2,
    pub(crate) flip: bool,
}

/// The handle length the canvas gives a facing end: never longer than the distance it covers.
fn facing_handle(extent: f32, min_handle: f32) -> f32 {
    (extent / 2.0).max(extent.min(min_handle))
}

fn axis(direction: Dir2) -> Option<Vec2> {
    let d = direction.as_vec2();
    [Vec2::X, Vec2::Y, Vec2::NEG_X, Vec2::NEG_Y]
        .into_iter()
        .find(|axis| d.dot(*axis) > 1.0 - 1e-6)
}

/// Fits `path` to the forward class, or `None` if a class material cannot draw it.
///
/// The class is one cubic that leaves along an axis and arrives along the same axis, with both
/// handles of the length the canvas gives facing anchors, at least an arrowhead long. A flip
/// and a quarter turn map every such curve onto the canonical one, which leaves along `+x`.
pub(crate) fn class_fit(
    segments: &[[Vec2; 4]],
    start: Dir2,
    min_handle: f32,
    pad: f32,
) -> Option<ClassFit> {
    let [[p0, p1, p2, p3]] = segments else {
        return None;
    };
    let along = axis(start)?;
    let across = along.perp();
    let span = *p3 - *p0;
    let dx = span.dot(along);
    let dy = span.dot(across);
    if dx.is_nan() || dx < ARROW_LENGTH || !dy.is_finite() {
        return None;
    }
    let handle = facing_handle(dx, min_handle);
    if p1.distance(*p0 + handle * along) > CLASS_TOLERANCE
        || p2.distance(*p3 - handle * along) > CLASS_TOLERANCE
    {
        return None;
    }
    Some(ClassFit {
        center: (*p0 + *p3) / 2.0,
        size: Vec2::new(dx, dy.abs()) + 2.0 * pad,
        rotation: Rot2::from_sin_cos(along.y, along.x),
        flip: dy < 0.0,
    })
}

/// The two wing ends of an arrowhead at `tip`, pointing along `direction`, with wings `length`
/// long.
fn wings(tip: Vec2, direction: Dir2, length: f32) -> [Vec2; 2] {
    let back = -direction.as_vec2() * length;
    [
        tip + Rot2::radians(ARROW_SPREAD) * back,
        tip + Rot2::radians(-ARROW_SPREAD) * back,
    ]
}

/// The content-space box of an edge drawn with its own material.
fn path_rect(path: &EdgePath, look: &EdgeLook) -> Rect {
    let [left, right] = wings(path.tips()[1], path.directions()[1], look.arrow);
    path.bounds()
        .union_point(left)
        .union_point(right)
        .inflate(look.reach)
}

fn path_uniform(
    segments: &[[Vec2; 4]],
    end: (Vec2, Dir2),
    rect: Rect,
    look: &EdgeLook,
    color: Vec4,
) -> EdgePathUniform {
    let local = |point: Vec2| (point - rect.min) * look.scale;
    let segments = &segments[..segments.len().min(MAX_EDGE_SEGMENTS)];
    let mut points = [Vec4::ZERO; PATH_VECTORS];
    for (s, segment) in segments.iter().enumerate() {
        for (j, point) in segment.iter().enumerate() {
            let index = 3 * s + j;
            let point = local(*point);
            let pair = &mut points[index / 2];
            if index % 2 == 0 {
                pair.x = point.x;
                pair.y = point.y;
            } else {
                pair.z = point.x;
                pair.w = point.y;
            }
        }
    }
    let tip = local(end.0);
    let direction = end.1.as_vec2();
    EdgePathUniform {
        color,
        params: Vec4::new(
            look.half_width * look.scale,
            ARROW_LENGTH * look.scale,
            ops::cos(ARROW_SPREAD),
            ops::sin(ARROW_SPREAD),
        ),
        tip: Vec4::new(tip.x, tip.y, direction.x, direction.y),
        info: Vec4::new(
            segments.len() as f32,
            MIN_ARROW_LENGTH * look.scale,
            HOLD_ZOOM.recip(),
            0.0,
        ),
        fade: fade_range(),
        points,
    }
}

fn class_uniform(look: &EdgeLook, color: Vec4) -> EdgeClassUniform {
    let s = look.scale;
    EdgeClassUniform {
        color,
        params: Vec4::new(
            look.half_width * s,
            look.pad * s,
            look.min_handle * s,
            ARROW_LENGTH * s,
        ),
        arrow: Vec4::new(
            ops::cos(ARROW_SPREAD),
            ops::sin(ARROW_SPREAD),
            MIN_ARROW_LENGTH * s,
            HOLD_ZOOM.recip(),
        ),
        fade: fade_range(),
    }
}

/// The stroke color of an edge in `state`, in the tone `tone`.
pub(crate) fn edge_color(
    theme: &UiTheme,
    style: &GraphEdgeStyle,
    tone: usize,
    state: &EdgeState,
) -> Color {
    if !state.hovered && state.emphasized {
        let color = theme
            .color(&tokens::GRAPH_EDGE_TONES[tone])
            .lighter(style.emphasized_lightness);
        return color.with_alpha(color.alpha() * style.emphasized_alpha);
    }
    let (token, alpha) = if state.hovered {
        (&tokens::GRAPH_EDGE_HOVER, style.hovered_alpha)
    } else if state.dimmed {
        (&tokens::GRAPH_EDGE_TONES[tone], style.dimmed_alpha)
    } else {
        (&tokens::GRAPH_EDGE_TONES[tone], style.alpha)
    };
    let color = theme.color(token);
    color.with_alpha(color.alpha() * alpha)
}

fn linear(color: Color) -> Vec4 {
    LinearRgba::from(color).to_vec4()
}

/// Where a draw node sits in content space, and how it is turned.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Placement {
    rect: Rect,
    transform: UiTransform,
}

impl Placement {
    fn class(fit: &ClassFit) -> Self {
        Self {
            rect: Rect::from_center_size(fit.center, fit.size),
            transform: UiTransform {
                translation: Val2::ZERO,
                scale: Vec2::new(1.0, if fit.flip { -1.0 } else { 1.0 }),
                rotation: fit.rotation,
            },
        }
    }

    fn path(rect: Rect) -> Self {
        Self {
            rect,
            transform: UiTransform::IDENTITY,
        }
    }

    fn node(&self) -> Node {
        Node {
            position_type: PositionType::Absolute,
            left: px(self.rect.min.x),
            top: px(self.rect.min.y),
            width: px(self.rect.width()),
            height: px(self.rect.height()),
            ..Default::default()
        }
    }
}

fn container_node() -> Node {
    Node {
        position_type: PositionType::Absolute,
        left: px(0),
        top: px(0),
        width: percent(100),
        height: percent(100),
        ..Default::default()
    }
}

/// Marks a [`GraphEdge`] that belongs to a [`FeathersGraphCanvas`], so only those are drawn.
#[derive(Component, Debug)]
pub(crate) struct FeathersEdge;

/// Spawns the edge containers and class materials of new feathers graph canvases, and marks the
/// edges they already hold.
pub(crate) fn setup_edge_layers(
    q_canvas: Query<
        (Entity, &GraphCanvasLayers),
        (With<FeathersGraphCanvas>, Without<GraphEdgeDraw>),
    >,
    q_children: Query<&Children>,
    q_edge: Query<(), With<GraphEdge>>,
    mut materials: ResMut<Assets<EdgeClassMaterial>>,
    mut commands: Commands,
) {
    for (canvas, layers) in &q_canvas {
        let containers = core::array::from_fn(|_| {
            commands
                .spawn((
                    container_node(),
                    Pickable::IGNORE,
                    LayoutConfig {
                        use_rounding: false,
                    },
                    ChildOf(layers.underlay()),
                ))
                .id()
        });
        let classes = core::array::from_fn(|_| materials.add(EdgeClassMaterial::default()));
        commands.entity(canvas).insert(GraphEdgeDraw {
            containers,
            classes,
            scale: 0.0,
            dimmed: 0,
            dim_shown: None,
        });
        for &edge in q_children.get(layers.edges()).into_iter().flatten() {
            if q_edge.contains(edge) {
                commands.entity(edge).insert(FeathersEdge);
            }
        }
    }
}

/// Marks an edge when it joins a feathers canvas, and stops drawing it when it joins another.
pub(crate) fn track_feathers_edges(
    insert: On<Insert<InGraphCanvas>>,
    q_edge: Query<&InGraphCanvas, With<GraphEdge>>,
    q_canvas: Query<(), With<FeathersGraphCanvas>>,
    mut commands: Commands,
) {
    let Ok(member) = q_edge.get(insert.entity) else {
        return;
    };
    if q_canvas.contains(member.canvas()) {
        commands.entity(insert.entity).insert(FeathersEdge);
    } else {
        commands
            .entity(insert.entity)
            .try_remove::<(FeathersEdge, EdgeStroke)>();
    }
}

/// Stops drawing an edge that leaves its canvas.
pub(crate) fn untrack_feathers_edges(
    remove: On<Remove<InGraphCanvas>>,
    q_edge: Query<(), With<FeathersEdge>>,
    mut commands: Commands,
) {
    if q_edge.contains(remove.entity) {
        commands
            .entity(remove.entity)
            .try_remove::<(FeathersEdge, EdgeStroke)>();
    }
}

/// Despawns an edge's draw node when the edge stops being drawn.
pub(crate) fn release_edge_stroke(
    remove: On<Remove<EdgeStroke>>,
    q_stroke: Query<&EdgeStroke>,
    mut q_draw: Query<&mut GraphEdgeDraw>,
    mut commands: Commands,
) {
    let Ok(stroke) = q_stroke.get(remove.entity) else {
        return;
    };
    if stroke.dimmed
        && let Ok(mut draw) = q_draw.get_mut(stroke.canvas)
    {
        draw.dimmed = draw.dimmed.saturating_sub(1);
    }
    if let Ok(mut node) = commands.get_entity(stroke.node) {
        node.try_despawn();
    }
}

type CanvasItem<'a> = (
    Entity,
    &'a mut GraphEdgeDraw,
    Ref<'a, GraphEdgeStyle>,
    Ref<'a, EdgeRouting>,
    &'a ComputedNode,
    &'a GraphCanvasLayers,
);

type EdgeItem<'a> = (
    &'a EdgePath,
    &'a EdgeState,
    Option<&'a GraphEdgeTone>,
    &'a InGraphCanvas,
    Option<&'a mut EdgeStroke>,
);

/// Keeps one draw node per edge in the right container, with the right material and box.
///
/// An edge gets its draw node once its path is first non-empty, spawned straight into the
/// container its state and shape call for.
pub(crate) fn sync_edge_strokes(
    mut q_canvas: Query<CanvasItem, With<FeathersGraphCanvas>>,
    q_changed: Query<
        Entity,
        (
            With<FeathersEdge>,
            Or<(
                Changed<EdgePath>,
                Changed<EdgeState>,
                Changed<GraphEdgeTone>,
                Changed<InGraphCanvas>,
                Added<FeathersEdge>,
            )>,
        ),
    >,
    q_children: Query<&Children>,
    mut q_edge: Query<EdgeItem, With<FeathersEdge>>,
    mut q_node: Query<(&mut Node, &mut UiTransform), With<EdgeStrokeNode>>,
    theme: Res<UiTheme>,
    mut class_materials: ResMut<Assets<EdgeClassMaterial>>,
    mut path_materials: ResMut<Assets<EdgePathMaterial>>,
    mut commands: Commands,
) {
    let mut dirty: Vec<Entity> = Vec::new();
    for (_, mut draw, style, routing, computed, layers) in &mut q_canvas {
        let inverse = computed.inverse_scale_factor();
        let scale = if inverse > 0.0 && inverse.is_finite() {
            inverse.recip()
        } else {
            1.0
        };
        if theme.is_changed() || style.is_changed() || routing.is_changed() || draw.scale != scale {
            draw.scale = scale;
            draw.dim_shown = None;
            dirty.extend(q_children.get(layers.edges()).into_iter().flatten());
        }
    }
    let restyled = !dirty.is_empty();
    dirty.extend(&q_changed);

    let mut seen = EntityHashSet::default();
    let mut dim_changes: EntityHashMap<isize> = EntityHashMap::default();
    for edge in dirty {
        if restyled && !seen.insert(edge) {
            continue;
        }
        let Ok((path, state, tone, member, stroke)) = q_edge.get_mut(edge) else {
            continue;
        };
        if stroke.is_none() && path.is_empty() {
            continue;
        }
        let Ok((canvas, draw, style, routing, ..)) = q_canvas.get_mut(member.canvas()) else {
            continue;
        };
        let look = EdgeLook::new(&style, &routing, draw.scale);
        let tone = tone.map_or(0, |tone| tone.index());
        let fit = (!path.is_empty())
            .then(|| {
                class_fit(
                    path.segments(),
                    path.directions()[0],
                    look.min_handle,
                    look.pad,
                )
            })
            .flatten();
        let tier = if path.is_empty() {
            Tier::Hidden
        } else if state.hovered {
            Tier::Hovered
        } else if state.emphasized {
            Tier::Emphasized
        } else if fit.is_some() {
            Tier::Class(tone)
        } else {
            Tier::Base
        };
        let placement = match (tier, fit) {
            (Tier::Hidden, _) => None,
            (Tier::Class(_), Some(fit)) => Some(Placement::class(&fit)),
            _ => Some(Placement::path(path_rect(path, &look))),
        };
        let uniform = match tier {
            Tier::Hidden | Tier::Class(_) => None,
            _ => placement.map(|placement| {
                path_uniform(
                    path.segments(),
                    (path.tips()[1], path.directions()[1]),
                    placement.rect,
                    &look,
                    linear(edge_color(&theme, &style, tone, state)),
                )
            }),
        };
        let container = draw.containers[tier.container()];

        let Some(mut stroke) = stroke else {
            let Some(placement) = placement else {
                continue;
            };
            let paint = match uniform {
                Some(uniform) => Paint::Path(path_materials.add(EdgePathMaterial { uniform })),
                None => Paint::Class(tone),
            };
            let mut node_commands = commands.spawn((
                EdgeStrokeNode,
                placement.node(),
                placement.transform,
                Pickable::IGNORE,
                ChildOf(container),
            ));
            match &paint {
                Paint::Class(tone) => {
                    node_commands.insert(MaterialNode(draw.classes[*tone].clone()));
                }
                Paint::Path(handle) => {
                    node_commands.insert(MaterialNode(handle.clone()));
                }
            }
            let node = node_commands.id();
            if state.dimmed {
                *dim_changes.entry(canvas).or_default() += 1;
            }
            commands.entity(edge).insert(EdgeStroke {
                node,
                canvas,
                container,
                paint,
                dimmed: state.dimmed,
            });
            continue;
        };

        let moved = stroke.canvas != canvas;
        if stroke.dimmed != state.dimmed || moved {
            if stroke.dimmed {
                *dim_changes.entry(stroke.canvas).or_default() -= 1;
            }
            if state.dimmed {
                *dim_changes.entry(canvas).or_default() += 1;
            }
            stroke.dimmed = state.dimmed;
            stroke.canvas = canvas;
        }
        if stroke.container != container {
            commands.entity(container).add_child(stroke.node);
            stroke.container = container;
        }
        match (uniform, &stroke.paint) {
            (Some(uniform), Paint::Path(handle)) => {
                if let Some(material) = path_materials.get(handle)
                    && material.uniform != uniform
                    && let Some(mut material) = path_materials.get_mut(handle)
                {
                    material.uniform = uniform;
                }
            }
            (Some(uniform), Paint::Class(_)) => {
                let handle = path_materials.add(EdgePathMaterial { uniform });
                commands
                    .entity(stroke.node)
                    .remove::<MaterialNode<EdgeClassMaterial>>()
                    .insert(MaterialNode(handle.clone()));
                stroke.paint = Paint::Path(handle);
            }
            (None, paint) => {
                if let Tier::Class(tone) = tier
                    && (moved || *paint != Paint::Class(tone))
                {
                    let mut node_commands = commands.entity(stroke.node);
                    if matches!(paint, Paint::Path(_)) {
                        node_commands.remove::<MaterialNode<EdgePathMaterial>>();
                    }
                    node_commands.insert(MaterialNode(draw.classes[tone].clone()));
                    stroke.paint = Paint::Class(tone);
                }
            }
        }
        if let Ok((mut node, mut transform)) = q_node.get_mut(stroke.node) {
            match placement {
                None => {
                    if node.display != Display::None {
                        node.display = Display::None;
                    }
                }
                Some(placement) => {
                    let wanted = placement.node();
                    if *node != wanted {
                        *node = wanted;
                    }
                    if *transform != placement.transform {
                        *transform = placement.transform;
                    }
                }
            }
        }
    }

    for (canvas, change) in dim_changes {
        if let Ok((_, mut draw, ..)) = q_canvas.get_mut(canvas) {
            draw.dimmed = draw.dimmed.saturating_add_signed(change);
        }
    }
    for (_, mut draw, style, routing, ..) in &mut q_canvas {
        let dim = draw.dimmed > 0;
        if draw.dim_shown == Some(dim) {
            continue;
        }
        draw.dim_shown = Some(dim);
        let look = EdgeLook::new(&style, &routing, draw.scale);
        let state = EdgeState {
            dimmed: dim,
            ..Default::default()
        };
        for (tone, handle) in draw.classes.iter().enumerate() {
            let color = linear(edge_color(&theme, &style, tone, &state));
            if let Some(mut material) = class_materials.get_mut(handle) {
                material.uniform = class_uniform(&look, color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look() -> EdgeLook {
        EdgeLook::new(&GraphEdgeStyle::default(), &EdgeRouting::default(), 1.0)
    }

    fn flip(fit: &ClassFit) -> Vec2 {
        Vec2::new(1.0, if fit.flip { -1.0 } else { 1.0 })
    }

    fn start(segment: &[Vec2; 4]) -> Dir2 {
        Dir2::new(segment[1] - segment[0]).unwrap()
    }

    #[test]
    fn tiers_order_class_containers_before_own_material_containers() {
        assert!(Tier::Class(TONE_COUNT - 1).container() < Tier::Base.container());
        assert!(Tier::Base.container() < Tier::Emphasized.container());
        assert!(Tier::Emphasized.container() < Tier::Hovered.container());
        assert_eq!(Tier::Hovered.container(), CONTAINERS - 1);
    }

    #[test]
    fn class_fit_maps_the_canonical_curve_onto_a_forward_cubic() {
        let look = look();
        for (p0, p3) in [
            (Vec2::new(0.0, 0.0), Vec2::new(200.0, 80.0)),
            (Vec2::new(10.0, 50.0), Vec2::new(40.0, -30.0)),
            (Vec2::new(0.0, 0.0), Vec2::new(300.0, 0.0)),
        ] {
            let k = facing_handle(p3.x - p0.x, look.min_handle);
            let segment = [p0, p0 + Vec2::X * k, p3 - Vec2::X * k, p3];
            let fit = class_fit(&[segment], start(&segment), look.min_handle, look.pad).unwrap();
            assert_eq!(fit.flip, p3.y < p0.y);
            let canonical_p0 = look.pad - fit.size / 2.0;
            let canonical_p3 = fit.size / 2.0 - look.pad;
            let mapped_p0 = fit.rotation * (canonical_p0 * flip(&fit)) + fit.center;
            let mapped_p3 = fit.rotation * (canonical_p3 * flip(&fit)) + fit.center;
            assert!(mapped_p0.distance(p0) < 1e-3, "{mapped_p0} against {p0}");
            assert!(mapped_p3.distance(p3) < 1e-3, "{mapped_p3} against {p3}");
        }
    }

    #[test]
    fn class_fit_follows_quarter_turns() {
        let look = look();
        let p0 = Vec2::new(0.0, 0.0);
        let p3 = Vec2::new(30.0, 160.0);
        let k = facing_handle(160.0, look.min_handle);
        let segment = [p0, p0 + Vec2::Y * k, p3 - Vec2::Y * k, p3];
        let fit = class_fit(&[segment], start(&segment), look.min_handle, look.pad).unwrap();
        assert!((fit.rotation * Vec2::X).distance(Vec2::Y) < 1e-6);
        assert_eq!(fit.size, Vec2::new(160.0, 30.0) + 2.0 * look.pad);
        let canonical_p3 = fit.size / 2.0 - look.pad;
        let mapped = fit.rotation * (canonical_p3 * flip(&fit)) + fit.center;
        assert!(mapped.distance(p3) < 1e-3, "{mapped} against {p3}");
    }

    #[test]
    fn class_fit_maps_all_four_flows_both_ways() {
        let look = look();
        let canonical = |fit: &ClassFit, local: Vec2| {
            fit.rotation * ((local - fit.size / 2.0) * flip(fit)) + fit.center
        };
        for along in [Vec2::X, Vec2::Y, Vec2::NEG_X, Vec2::NEG_Y] {
            for side in [1.0, -1.0] {
                let across = along.perp() * side;
                let p0 = Vec2::new(37.0, -12.0);
                let p3 = p0 + along * 180.0 + across * 70.0;
                let k = facing_handle(180.0, look.min_handle);
                let segment = [p0, p0 + along * k, p3 - along * k, p3];
                let fit = class_fit(&[segment], start(&segment), look.min_handle, look.pad)
                    .unwrap_or_else(|| panic!("{along} {side} fits the class"));
                assert_eq!(fit.size, Vec2::new(180.0, 70.0) + 2.0 * look.pad);
                let pad = Vec2::splat(look.pad);
                let local_p0 = pad;
                let local_p3 = pad + Vec2::new(180.0, 70.0);
                let local_p1 = local_p0 + Vec2::X * k;
                let local_p2 = local_p3 - Vec2::X * k;
                for (local, point) in [
                    (local_p0, p0),
                    (local_p1, segment[1]),
                    (local_p2, segment[2]),
                    (local_p3, p3),
                ] {
                    let mapped = canonical(&fit, local);
                    assert!(
                        mapped.distance(point) < 1e-3,
                        "{along} {side}: {mapped} against {point}"
                    );
                }
            }
        }
    }

    #[test]
    fn class_fit_rejects_routes_overrides_and_short_spans() {
        let look = look();
        let a = [
            Vec2::ZERO,
            Vec2::new(10.0, 0.0),
            Vec2::new(20.0, 0.0),
            Vec2::new(30.0, 0.0),
        ];
        let b = [
            Vec2::new(30.0, 0.0),
            Vec2::new(40.0, 0.0),
            Vec2::new(50.0, 0.0),
            Vec2::new(60.0, 0.0),
        ];
        assert!(class_fit(&[a, b], start(&a), look.min_handle, look.pad).is_none());
        let long_handle = [
            Vec2::ZERO,
            Vec2::new(90.0, 0.0),
            Vec2::new(110.0, 40.0),
            Vec2::new(200.0, 40.0),
        ];
        assert!(class_fit(
            &[long_handle],
            start(&long_handle),
            look.min_handle,
            look.pad
        )
        .is_none());
        let slanted = [
            Vec2::ZERO,
            Vec2::new(40.0, 10.0),
            Vec2::new(160.0, 40.0),
            Vec2::new(200.0, 40.0),
        ];
        assert!(class_fit(&[slanted], start(&slanted), look.min_handle, look.pad).is_none());
        let short = [
            Vec2::ZERO,
            Vec2::new(2.0, 0.0),
            Vec2::new(2.0, 30.0),
            Vec2::new(4.0, 30.0),
        ];
        assert!(class_fit(&[short], start(&short), look.min_handle, look.pad).is_none());
    }

    #[test]
    fn path_uniform_shares_joint_points() {
        let look = look();
        let segments = [
            [
                Vec2::ZERO,
                Vec2::new(10.0, 0.0),
                Vec2::new(20.0, 5.0),
                Vec2::new(30.0, 10.0),
            ],
            [
                Vec2::new(30.0, 10.0),
                Vec2::new(40.0, 15.0),
                Vec2::new(50.0, 20.0),
                Vec2::new(60.0, 20.0),
            ],
        ];
        let rect = Rect::new(-5.0, -5.0, 70.0, 30.0);
        let uniform = path_uniform(
            &segments,
            (Vec2::new(60.0, 20.0), Dir2::X),
            rect,
            &look,
            Vec4::ONE,
        );
        let local = |p: Vec2| p - rect.min;
        assert_eq!(uniform.info.x, 2.0);
        assert_eq!(uniform.points[0].truncate().truncate(), local(Vec2::ZERO));
        assert_eq!(
            Vec2::new(uniform.points[1].z, uniform.points[1].w),
            local(Vec2::new(30.0, 10.0))
        );
        assert_eq!(
            Vec2::new(uniform.points[3].x, uniform.points[3].y),
            local(Vec2::new(60.0, 20.0))
        );
        assert_eq!(
            Vec2::new(uniform.tip.x, uniform.tip.y),
            local(Vec2::new(60.0, 20.0))
        );
    }

    #[test]
    fn longest_route_fits_the_uniform() {
        assert_eq!(size_of::<EdgePathUniform>() % 16, 0);
        assert_eq!(size_of::<EdgeClassUniform>() % 16, 0);
        assert!(size_of::<EdgePathUniform>() <= 16 * 1024);
    }

    #[test]
    fn arrowhead_wings_point_back_from_the_tip() {
        let tip = Vec2::new(100.0, 0.0);
        let [left, right] = wings(tip, Dir2::X, ARROW_LENGTH);
        assert!(left.x < tip.x && right.x < tip.x);
        assert!((left.y + right.y).abs() < 1e-4);
        assert!((left.distance(tip) - ARROW_LENGTH).abs() < 1e-4);
    }

    #[test]
    fn edge_colors_follow_the_state() {
        let theme = UiTheme(crate::dark_theme::create_dark_theme());
        let style = GraphEdgeStyle::default();
        let rest = edge_color(&theme, &style, 1, &EdgeState::default());
        let dimmed = edge_color(
            &theme,
            &style,
            1,
            &EdgeState {
                dimmed: true,
                ..Default::default()
            },
        );
        let hovered = edge_color(
            &theme,
            &style,
            1,
            &EdgeState {
                hovered: true,
                dimmed: true,
                ..Default::default()
            },
        );
        let emphasized = edge_color(
            &theme,
            &style,
            0,
            &EdgeState {
                emphasized: true,
                ..Default::default()
            },
        );
        let gray = edge_color(&theme, &style, 0, &EdgeState::default());
        assert!(
            (emphasized.alpha() - style.emphasized_alpha).abs() < 1e-6,
            "{emphasized:?}"
        );
        assert!(
            emphasized.luminance() > gray.luminance() + 0.1,
            "{emphasized:?} {gray:?}"
        );
        assert!((rest.alpha() - style.alpha).abs() < 1e-6);
        assert!((dimmed.alpha() - style.dimmed_alpha).abs() < 1e-6);
        assert_eq!(hovered, theme.color(&tokens::GRAPH_EDGE_HOVER));
    }
}
