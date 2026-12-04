//! The feathers look for the headless graph canvas in [`bevy_ui_widgets::graph`].

mod backdrop;
mod edges;

use bevy_app::{Plugin, PostUpdate};
use bevy_asset::{AssetEventSystems, AssetServer};
use bevy_camera::visibility::Visibility;
use bevy_ecs::{
    change_detection::DetectChanges,
    component::Component,
    entity::{Entity, EntityHashMap},
    hierarchy::Children,
    query::{Added, Changed, Has, Or, With},
    reflect::ReflectComponent,
    schedule::IntoScheduleConfigs,
    system::{Commands, Query, Res},
};
use bevy_picking::{hover::Hovered, Pickable};
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_scene::prelude::*;
use bevy_text::{FontSource, FontSourceTemplate, FontWeight, TextColor, TextFont};
use bevy_ui::{
    percent, px, widget::Text, BorderRadius, FlexDirection, Node, Outline, Overflow, UiRect,
    UiSystems,
};
use bevy_ui_render::UiMaterialPlugin;
use bevy_ui_widgets::graph::{
    EdgeMetrics, EdgeState, GraphCanvas, GraphCanvasLayers, GraphCanvasSystems, GraphNode,
    GraphNodeState, GraphView, InGraphCanvas,
};

use edges::FeathersEdge;

use crate::{
    constants::{fonts, size},
    font_styles::InheritableFont,
    theme::{
        InheritableThemeTextColor, ThemeBackgroundColor, ThemeBorderColor, ThemeToken, ThemedText,
        UiTheme,
    },
    tokens, FeathersSystems,
};

use backdrop::GraphBackdropMaterial;

#[cfg(test)]
mod tests;
use edges::{EdgeClassMaterial, EdgePathMaterial};

/// A [`GraphCanvas`] in the feathers style.
///
/// The canvas fills its parent and clips its content. It draws every [`GraphEdge`](bevy_ui_widgets::graph::GraphEdge) as a curve
/// with an arrowhead in the color of its [`GraphEdgeTone`], dims edges and cards away from the
/// selection, and styles edge labels as chips. Spawn it as a scene with `@FeathersGraphCanvas`,
/// then parent [`FeathersGraphNode`]s and [`GraphEdge`](bevy_ui_widgets::graph::GraphEdge)s to it.
///
/// The surface is a [`ThemeBackgroundColor`], which a panel can replace like any other
/// background. Over it the canvas adds a dot grid that follows the view, as a
/// `MaterialNode` inserted once when the canvas is set up; a panel that removes or replaces that
/// material keeps its choice. Add [`NoGraphDotGrid`] to draw no grid.
#[derive(SceneComponent, Default, Clone, Reflect)]
#[reflect(Component, Default, Clone)]
#[require(GraphCanvas, GraphEdgeStyle, GraphOverview)]
pub struct FeathersGraphCanvas;

impl FeathersGraphCanvas {
    fn scene() -> impl Scene {
        bsn! {
            Node {
                width: percent(100),
                height: percent(100),
                overflow: Overflow::clip(),
            }
            GraphCanvas
            ThemeBackgroundColor(tokens::GRAPH_CANVAS_BG)
        }
    }
}

/// Keeps a [`FeathersGraphCanvas`] from drawing its dot grid.
#[derive(Component, Default, Clone, Copy, Debug, Reflect)]
#[reflect(Component, Default, Clone, Debug)]
pub struct NoGraphDotGrid;

/// How the edges of a [`FeathersGraphCanvas`] are stroked. Their colors come from the theme.
#[derive(Component, Clone, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Clone, Debug, PartialEq)]
pub struct GraphEdgeStyle {
    /// Stroke width on screen, in logical pixels. It holds down to zoom 0.4 and narrows with the
    /// content below that; between zoom 0.1 and 0.05 edges fade out.
    pub width: f32,
    /// Opacity of an edge at rest.
    pub alpha: f32,
    /// Opacity of an edge away from the selected node.
    pub dimmed_alpha: f32,
    /// Opacity of an edge at the selected node.
    pub emphasized_alpha: f32,
    /// How much lighter an edge at the selected node is drawn, as a lightness step.
    pub emphasized_lightness: f32,
    /// Opacity of the edge under the pointer.
    pub hovered_alpha: f32,
}

impl Default for GraphEdgeStyle {
    fn default() -> Self {
        Self {
            width: 1.5,
            alpha: 0.9,
            dimmed_alpha: 0.3,
            emphasized_alpha: 1.0,
            emphasized_lightness: 0.15,
            hovered_alpha: 1.0,
        }
    }
}

/// Which of the theme's eight edge colors, [`tokens::GRAPH_EDGE_TONES`], a [`GraphEdge`](bevy_ui_widgets::graph::GraphEdge) on a
/// [`FeathersGraphCanvas`] is drawn in. Values past the last tone wrap around, and an edge
/// without one uses the first.
#[derive(Component, Default, Clone, Copy, Debug, PartialEq, Eq, Hash, Reflect)]
#[reflect(Component, Default, Clone, Debug, PartialEq, Hash)]
pub struct GraphEdgeTone(pub u8);

impl GraphEdgeTone {
    /// The index into [`tokens::GRAPH_EDGE_TONES`].
    pub fn index(self) -> usize {
        self.0 as usize % edges::TONE_COUNT
    }
}

/// The widest a [`FeathersGraphNode`] grows to fit its contents, in logical pixels.
pub const GRAPH_CARD_MAX_WIDTH: f32 = 280.0;

/// A [`GraphNode`] card in the feathers style: a title above the panel's own contents.
///
/// The card brightens under the pointer, takes an accent border and outline while selected, and dims while
/// another node is selected and this one shares no edge with it. Spawn it as a scene with
/// optional [`FeathersGraphNodeProps`], and set its position with a [`GraphNode`]. The card is
/// as wide as its contents, up to [`GRAPH_CARD_MAX_WIDTH`] where text wraps, and scales with the
/// canvas's zoom like the rest of its content.
#[derive(SceneComponent, Default, Clone)]
#[scene(FeathersGraphNodeProps)]
#[derive(Reflect)]
#[reflect(Component, Clone, Default)]
#[require(GraphNode)]
pub struct FeathersGraphNode;

/// Props used to construct a [`FeathersGraphNode`] scene.
pub struct FeathersGraphNodeProps {
    /// The title text shown at the top of the card.
    pub title: String,
    /// Entities placed below the title.
    pub contents: Box<dyn SceneList>,
}

impl Default for FeathersGraphNodeProps {
    fn default() -> Self {
        Self {
            title: String::new(),
            contents: Box::new(bsn_list! {}),
        }
    }
}

impl FeathersGraphNode {
    fn scene(props: FeathersGraphNodeProps) -> impl Scene {
        bsn! {
            Node {
                max_width: px(GRAPH_CARD_MAX_WIDTH),
                flex_direction: FlexDirection::Column,
                row_gap: px(4),
                padding: UiRect::axes(px(12), px(8)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(9)),
            }
            GraphNode
            Hovered
            ThemeBackgroundColor(tokens::GRAPH_NODE_BG)
            ThemeBorderColor(tokens::GRAPH_NODE_BORDER)
            InheritableThemeTextColor(tokens::GRAPH_NODE_TEXT)
            InheritableFont {
                font: FontSourceTemplate::Families(fonts::SANS),
                font_size: size::MEDIUM_FONT,
                weight: FontWeight::NORMAL,
            }
            Children [
                Text({props.title})
                ThemedText
                Pickable::IGNORE
                --
                {props.contents}
            ]
        }
    }
}

/// Font size of edge label chips.
const LABEL_FONT_SIZE: f32 = 11.0;

fn sync_edge_metrics(
    q_canvas: Query<
        (Entity, &GraphEdgeStyle),
        (With<FeathersGraphCanvas>, Changed<GraphEdgeStyle>),
    >,
    mut commands: Commands,
) {
    for (canvas, style) in &q_canvas {
        commands.entity(canvas).insert(EdgeMetrics {
            half_width: style.width.max(0.0) / 2.0,
            from_inset: 0.0,
            to_inset: 0.0,
        });
    }
}

fn style_edge_labels(
    mut q_label: Query<
        (Entity, &mut Node),
        (
            With<FeathersEdge>,
            With<Text>,
            Or<(Added<Text>, Added<FeathersEdge>)>,
        ),
    >,
    assets: Res<AssetServer>,
    mut commands: Commands,
) {
    for (edge, mut node) in &mut q_label {
        node.padding = UiRect::horizontal(px(4));
        node.border_radius = BorderRadius::all(px(3));
        commands.entity(edge).insert((
            ThemeBackgroundColor(tokens::GRAPH_EDGE_LABEL_BG),
            TextFont {
                font: FontSource::Handle(assets.load(fonts::MONO)),
                font_size: bevy_text::FontSize::Px(LABEL_FONT_SIZE),
                ..Default::default()
            },
        ));
    }
}

fn color_edge_labels(
    mut q_label: Query<
        (
            Entity,
            &EdgeState,
            Option<&GraphEdgeTone>,
            &InGraphCanvas,
            Option<&mut TextColor>,
        ),
        (With<FeathersEdge>, With<Text>),
    >,
    q_changed: Query<
        Entity,
        (
            With<FeathersEdge>,
            With<Text>,
            Or<(
                Changed<EdgeState>,
                Changed<GraphEdgeTone>,
                Changed<InGraphCanvas>,
                Added<Text>,
                Added<FeathersEdge>,
            )>,
        ),
    >,
    q_style: Query<&GraphEdgeStyle, With<FeathersGraphCanvas>>,
    q_restyled: Query<(), (With<FeathersGraphCanvas>, Changed<GraphEdgeStyle>)>,
    theme: Res<UiTheme>,
    mut commands: Commands,
) {
    let all = theme.is_changed() || !q_restyled.is_empty();
    let labels: Vec<Entity> = if all {
        q_label.iter().map(|(label, ..)| label).collect()
    } else {
        q_changed.iter().collect()
    };
    for label in labels {
        let Ok((label, state, tone, member, color)) = q_label.get_mut(label) else {
            continue;
        };
        let Ok(style) = q_style.get(member.canvas()) else {
            continue;
        };
        let wanted = TextColor(edges::edge_color(
            &theme,
            style,
            tone.map_or(0, |tone| tone.index()),
            state,
        ));
        match color {
            Some(mut color) => {
                if *color != wanted {
                    *color = wanted;
                }
            }
            None => {
                commands.entity(label).insert(wanted);
            }
        }
    }
}

/// Below this zoom a [`FeathersGraphCanvas`] shows an overview: card contents and edge labels
/// are hidden, and cards are drawn as lighter blocks with an outline at least one screen pixel
/// wide.
pub const GRAPH_OVERVIEW_ZOOM: f32 = 0.35;

/// The overview level of a feathers canvas: 0 above [`GRAPH_OVERVIEW_ZOOM`], and below it one
/// more for each halving of the zoom, which picks the card outline width.
#[derive(Component, Default, Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) struct GraphOverview(u32);

impl GraphOverview {
    const DEEPEST: u32 = 8;

    fn at(zoom: f32) -> Self {
        if zoom.is_nan() || zoom >= GRAPH_OVERVIEW_ZOOM {
            return Self(0);
        }
        let halvings = bevy_math::ops::log2(GRAPH_OVERVIEW_ZOOM / zoom.max(f32::EPSILON));
        Self((halvings.floor() as u32 + 1).min(Self::DEEPEST))
    }

    fn active(self) -> bool {
        self.0 > 0
    }

    /// The outline width, in canvas units, that is at least one screen pixel at every zoom of
    /// this level.
    fn outline_width(self) -> f32 {
        bevy_math::ops::powf(2.0, self.0 as f32) / GRAPH_OVERVIEW_ZOOM
    }
}

/// A child of a card, or an edge label, that the overview hid and will show again.
#[derive(Component, Debug)]
pub(crate) struct HiddenInOverview;

/// The width of the outline a selected card draws around its border, in canvas units.
const SELECTED_OUTLINE_WIDTH: f32 = 2.0;

/// The theme tokens of a card: background, border and text.
fn card_tokens(
    state: &GraphNodeState,
    hovered: bool,
    overview: GraphOverview,
) -> (ThemeToken, ThemeToken, ThemeToken) {
    let dimmed = !state.connected && !state.selected;
    let background = if dimmed {
        tokens::GRAPH_NODE_BG_DIMMED
    } else if overview.active() {
        tokens::GRAPH_NODE_BG_OVERVIEW
    } else if hovered {
        tokens::GRAPH_NODE_BG_HOVER
    } else {
        tokens::GRAPH_NODE_BG
    };
    let border = if state.selected {
        tokens::GRAPH_NODE_BORDER_SELECTED
    } else if dimmed && overview.active() {
        tokens::GRAPH_NODE_BORDER
    } else if dimmed {
        tokens::GRAPH_NODE_BORDER_DIMMED
    } else if overview.active() {
        tokens::GRAPH_NODE_BORDER_OVERVIEW
    } else {
        tokens::GRAPH_NODE_BORDER
    };
    let text = if dimmed {
        tokens::GRAPH_NODE_TEXT_DIMMED
    } else {
        tokens::GRAPH_NODE_TEXT
    };
    (background, border, text)
}

type CardStyle<'a> = (
    &'a GraphNodeState,
    &'a Hovered,
    &'a ThemeBackgroundColor,
    &'a ThemeBorderColor,
    &'a InheritableThemeTextColor,
    Option<&'a Outline>,
    &'a InGraphCanvas,
);

/// Gives a card the tokens and outline of its state at `overview`, writing only what differs.
fn style_card(
    card: Entity,
    style: CardStyle,
    overview: GraphOverview,
    theme: &UiTheme,
    commands: &mut Commands,
) {
    let (state, hovered, background, border, text, outline, _) = style;
    let (wanted_background, wanted_border, wanted_text) = card_tokens(state, hovered.0, overview);
    let mut entity = commands.entity(card);
    if background.0 != wanted_background {
        entity.insert(ThemeBackgroundColor(wanted_background));
    }
    if border.0 != wanted_border {
        entity.insert(ThemeBorderColor(wanted_border.clone()));
    }
    if text.0 != wanted_text {
        entity.insert(InheritableThemeTextColor(wanted_text));
    }
    if overview.active() {
        let width = overview.outline_width();
        let wanted = Outline {
            width: px(width),
            offset: px(-width),
            color: theme.color(&wanted_border),
        };
        if outline != Some(&wanted) {
            entity.insert(wanted);
        }
    } else if state.selected {
        let wanted = Outline {
            width: px(SELECTED_OUTLINE_WIDTH),
            offset: px(0),
            color: theme.color(&wanted_border),
        };
        if outline != Some(&wanted) {
            entity.insert(wanted);
        }
    } else if outline.is_some() {
        entity.remove::<Outline>();
    }
}

/// Hides or shows again a card's children or an edge label for the overview.
fn show_in_overview(
    entity: Entity,
    hide: bool,
    q_visibility: &mut Query<(&mut Visibility, Has<HiddenInOverview>)>,
    commands: &mut Commands,
) {
    let Ok((mut visibility, hidden)) = q_visibility.get_mut(entity) else {
        return;
    };
    if hide && !hidden && *visibility == Visibility::Inherited {
        *visibility = Visibility::Hidden;
        commands.entity(entity).insert(HiddenInOverview);
    } else if !hide && hidden {
        *visibility = Visibility::Inherited;
        commands.entity(entity).remove::<HiddenInOverview>();
    }
}

/// Switches feathers canvases into and out of the overview as their zoom crosses
/// [`GRAPH_OVERVIEW_ZOOM`], and steps the card outline width at each halving below it. Cards and
/// labels are only written in the frame the level changes, and when they join a canvas or get
/// new children.
fn update_graph_overviews(
    mut q_canvas: Query<
        (Entity, &GraphView, &GraphCanvasLayers, &mut GraphOverview),
        With<FeathersGraphCanvas>,
    >,
    q_children: Query<&Children>,
    q_card: Query<CardStyle, With<FeathersGraphNode>>,
    q_new_card: Query<
        Entity,
        (
            With<FeathersGraphNode>,
            Or<(Changed<InGraphCanvas>, Changed<Children>)>,
        ),
    >,
    q_label: Query<(), (With<FeathersEdge>, With<Text>)>,
    q_new_label: Query<
        (Entity, &InGraphCanvas),
        (
            With<FeathersEdge>,
            With<Text>,
            Or<(Changed<InGraphCanvas>, Added<Text>, Added<FeathersEdge>)>,
        ),
    >,
    mut q_visibility: Query<(&mut Visibility, Has<HiddenInOverview>)>,
    theme: Res<UiTheme>,
    mut commands: Commands,
) {
    let mut cards: Vec<(Entity, GraphOverview, bool)> = Vec::new();
    let mut levels: EntityHashMap<GraphOverview> = EntityHashMap::default();
    for (canvas, view, layers, mut overview) in &mut q_canvas {
        let level = GraphOverview::at(view.zoom);
        levels.insert(canvas, level);
        if *overview == level {
            continue;
        }
        let toggled = overview.active() != level.active();
        *overview = level;
        for &card in q_children.get(layers.content()).into_iter().flatten() {
            cards.push((card, level, toggled));
        }
        if toggled {
            for &edge in q_children.get(layers.edges()).into_iter().flatten() {
                if q_label.contains(edge) {
                    show_in_overview(edge, level.active(), &mut q_visibility, &mut commands);
                }
            }
        }
    }
    for card in &q_new_card {
        if let Ok(style) = q_card.get(card)
            && let Some(overview) = levels.get(&style.6.canvas())
        {
            cards.push((card, *overview, true));
        }
    }
    for (edge, member) in &q_new_label {
        let overview = levels.get(&member.canvas()).copied().unwrap_or_default();
        show_in_overview(edge, overview.active(), &mut q_visibility, &mut commands);
    }
    for (card, overview, toggled) in cards {
        let Ok(style) = q_card.get(card) else {
            continue;
        };
        style_card(card, style, overview, &theme, &mut commands);
        if toggled {
            for &child in q_children.get(card).into_iter().flatten() {
                show_in_overview(child, overview.active(), &mut q_visibility, &mut commands);
            }
        }
    }
}

fn update_graph_node_styles(
    q_card: Query<
        (Entity, CardStyle),
        (
            With<FeathersGraphNode>,
            Or<(Changed<GraphNodeState>, Changed<Hovered>)>,
        ),
    >,
    q_all: Query<(Entity, CardStyle), With<FeathersGraphNode>>,
    q_overview: Query<&GraphOverview>,
    theme: Res<UiTheme>,
    mut commands: Commands,
) {
    let cards: Vec<(Entity, CardStyle)> = if theme.is_changed() {
        q_all.iter().collect()
    } else {
        q_card.iter().collect()
    };
    for (card, style) in cards {
        let overview = q_overview
            .get(style.6.canvas())
            .copied()
            .unwrap_or_default();
        style_card(card, style, overview, &theme, &mut commands);
    }
}

/// Plugin which registers the materials and systems that draw feathers graph canvases.
pub struct FeathersGraphPlugin;

impl Plugin for FeathersGraphPlugin {
    fn build(&self, app: &mut bevy_app::App) {
        app.add_plugins((
            UiMaterialPlugin::<EdgeClassMaterial>::default(),
            UiMaterialPlugin::<EdgePathMaterial>::default(),
            UiMaterialPlugin::<GraphBackdropMaterial>::default(),
        ));
        add_graph_systems(app);
    }
}

/// Adds the observers and systems, without the material plugins.
fn add_graph_systems(app: &mut bevy_app::App) {
    app.add_observer(edges::release_edge_stroke)
        .add_observer(edges::track_feathers_edges)
        .add_observer(edges::untrack_feathers_edges)
        .add_systems(
            PostUpdate,
            (
                (
                    sync_edge_metrics,
                    edges::setup_edge_layers,
                    edges::sync_edge_strokes,
                )
                    .chain(),
                backdrop::update_graph_backdrops,
            )
                .in_set(FeathersSystems)
                .before(AssetEventSystems),
        )
        .add_systems(
            PostUpdate,
            (
                style_edge_labels,
                (update_graph_overviews, update_graph_node_styles).chain(),
            )
                .in_set(FeathersSystems),
        )
        .add_systems(
            PostUpdate,
            color_edge_labels
                .in_set(UiSystems::Prepare)
                .after(GraphCanvasSystems)
                .after(crate::theme::update_theme),
        );
}
