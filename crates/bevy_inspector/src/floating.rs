//! The floating presentation, which shows each open panel in a box of its own over the app.
//!
//! [`InspectorFloatingPlugin`] registers it under [`InspectorPresentations::FLOATING`]. It is part
//! of `DefaultPlugins` with the `inspector` cargo feature, and an app that does not want it
//! disables it there.
//!
//! Every open panel of [`InspectorPanels`] gets a box. Its title bar shows the panel's icon and
//! title, the panel's header controls while the box is wide enough, and a button that closes the
//! panel. Dragging the title bar moves the box, dragging an edge or a corner resizes it, and a
//! press anywhere on a box brings it to the front. A right click on the title bar opens the
//! context menu of [`PANEL_CONTEXT`]. Opening a panel spawns its box and closing it despawns the
//! box. The app shows wherever there is no box, and there the pointer reaches the app or picks for
//! the inspector, depending on the [`InspectorMode`](crate::InspectorMode). The toolbar of the
//! overlay floats at the top.
//!
//! [`FloatingLayout`] keeps the rectangle of each box and the order the boxes are stacked in, by
//! panel key, across hiding the inspector and switching presentations. A panel opened for the
//! first time starts at the rectangle set with [`InspectorPanel::with_floating_rect`], or else
//! at the edge its [`InspectorPanelPlacement`] leads to: the edge it names, or the edge of the
//! panel it is placed within or beside, or for a reference to [`InspectorPanels::APP`] or to a key
//! with no registration, the edge a dock falls back to. Left panels share the left edge from top
//! to bottom, right panels the right edge, and top and bottom panels the top and bottom edges
//! between them. Boxes are pulled back into view when they are spawned and when the window changes
//! size.

use alloc::{
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::{App, Plugin, PostUpdate};
use bevy_camera::{Camera, CameraUpdateSystems};
use bevy_ecs::{
    change_detection::{DetectChanges, Ref},
    component::Component,
    entity::Entity,
    hierarchy::{ChildOf, Children},
    name::Name,
    observer::On,
    query::{Changed, Or, With},
    resource::Resource,
    schedule::{common_conditions::resource_changed, IntoScheduleConfigs},
    system::{Commands, Local, Query, Res, ResMut, SystemParam},
};
use bevy_editor_actions::{ActionArgs, ActionContextMenu, RunAction};
use bevy_feathers::{
    constants::{fonts, icons, size},
    controls::{ButtonVariant, FeathersToolButton},
    display::{caption, icon, ThemedIcon},
    font_styles::InheritableFont,
    theme::{InheritableThemeTextColor, ThemeBackgroundColor, ThemeBorderColor},
    tokens, FeathersPlugins,
};
use bevy_math::{Rect, Vec2};
use bevy_picking::Pickable;
use bevy_scene::prelude::*;
use bevy_text::{FontSourceTemplate, FontWeight};
use bevy_ui::{
    percent, px, widget::ImageNode, AlignItems, BorderRadius, DefaultUiCamera, Display,
    FlexDirection, GlobalZIndex, Node, Overflow, PositionType, UiRect, UiScale, UiTransform, Val,
    Val2,
};
use bevy_ui_widgets::{Dialog, DialogDragHandle, DialogResize, DialogStack, DockEdge, DockSystems};

use crate::{
    actions::{ClosePanel, PANEL_CONTEXT},
    dock::{
        build_panel_body, follow_inspector_panels, panel_revision, see_through_empty_groups,
        BuiltPanel, InspectorPanel, InspectorPanelPlacement, InspectorPanels, OpenInspectorPanel,
    },
    overlay::toolbar,
    presentation::{
        InspectorLayoutReset, InspectorPresentation, InspectorPresentationAppExt,
        InspectorPresentationPlugin, InspectorPresentations,
    },
};

/// Registers the floating presentation as [`InspectorPresentations::FLOATING`].
///
/// It adds `FeathersPlugins`, and [`InspectorPresentationPlugin`] if it has not been added. Its
/// boxes are `Dialog`s, so the app also needs `DialogPlugin`, which `DefaultPlugins` adds.
#[derive(Default)]
pub struct InspectorFloatingPlugin;

impl Plugin for InspectorFloatingPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(FeathersPlugins);
        if !app.is_plugin_added::<InspectorPresentationPlugin>() {
            app.add_plugins(InspectorPresentationPlugin::default());
        }
        add_floating_presentation(app);
    }
}

pub(crate) fn add_floating_presentation(app: &mut App) {
    app.init_resource::<FloatingLayout>()
        .init_resource::<DialogStack>()
        .register_inspector_presentation(
            InspectorPresentations::FLOATING,
            InspectorPresentation::new("Floating", floating_scene),
        )
        .add_observer(raise_opened_box)
        .add_observer(reset_floating_layout)
        .add_systems(
            PostUpdate,
            (
                read_floating_rects,
                place_floating_boxes,
                build_floating_panels,
                fit_floating_headers,
                apply_floating_rects,
                read_floating_order.run_if(resource_changed::<DialogStack>),
            )
                .chain()
                .after(follow_inspector_panels)
                .after(CameraUpdateSystems)
                .before(see_through_empty_groups)
                .in_set(DockSystems::Panels),
        );
}

/// Marker for the root entity of the floating presentation.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct InspectorFloating;

/// A box of the floating presentation, showing the panel registered under its key.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq)]
pub struct FloatingPanelBox {
    key: String,
}

impl FloatingPanelBox {
    /// The key of the panel the box shows.
    pub fn key(&self) -> &str {
        &self.key
    }
}

#[derive(Component, Clone, Debug, Default)]
pub(crate) struct FloatingPanelBody(String);

#[derive(Component, Clone, Debug, Default)]
pub(crate) struct FloatingPanelTitle(String);

#[derive(Component, Clone, Debug, Default)]
pub(crate) struct FloatingPanelHeader;

#[derive(Component, Clone, Debug, Default)]
pub(crate) struct FloatingPanelClose;

/// The rectangle of each box of the floating presentation by panel key, in the order the boxes
/// are stacked, bottom to top.
///
/// Rectangles are in logical pixels from the top left of the inspector. A key keeps its rectangle
/// while its panel is closed or not registered. The presentation reads the rectangles when it
/// spawns boxes, follows the boxes the user moves and resizes, and moves a spawned box when its
/// rectangle is set here. A box is never smaller than [`FLOATING_MIN_SIZE`] and is kept in view.
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct FloatingLayout {
    entries: Vec<(String, Rect)>,
    changes: u64,
    pending: Vec<String>,
}

impl FloatingLayout {
    /// The rectangle of the box of the panel under `key`, if it has one.
    pub fn rect(&self, key: &str) -> Option<Rect> {
        self.entries
            .iter()
            .find(|(existing, _)| existing == key)
            .map(|(_, rect)| *rect)
    }

    /// Sets the rectangle of the box of the panel under `key`. A key without one goes on top.
    pub fn set_rect(&mut self, key: impl Into<String>, rect: Rect) {
        if self.place(key.into(), rect) {
            self.changes += 1;
        }
    }

    /// Takes a rectangle the user gave a box by moving or resizing it.
    fn follow_box(&mut self, key: &str, rect: Rect) {
        if let Some((_, existing)) = self.entries.iter_mut().find(|(found, _)| found == key)
            && *existing != rect
        {
            *existing = rect;
            self.changes += 1;
        }
    }

    /// Every key with its rectangle, bottom to top.
    pub fn iter(&self) -> impl Iterator<Item = (&str, Rect)> {
        self.entries.iter().map(|(key, rect)| (key.as_str(), *rect))
    }

    /// How many times the user or the app changed a rectangle, the order, or reset the layout.
    #[cfg(feature = "settings")]
    pub(crate) fn changes(&self) -> u64 {
        self.changes
    }

    /// Replaces every entry, as read from settings, without counting a change.
    #[cfg(feature = "settings")]
    pub(crate) fn load(&mut self, entries: Vec<(String, Rect)>) {
        self.pending = entries.iter().map(|(key, _)| key.clone()).collect();
        self.entries = entries;
    }

    /// Sets the rectangle under `key` and marks it for its box to follow. Returns whether it
    /// changed.
    fn place(&mut self, key: String, rect: Rect) -> bool {
        let changed = match self
            .entries
            .iter_mut()
            .find(|(existing, _)| *existing == key)
        {
            Some((_, existing)) if *existing == rect => false,
            Some((_, existing)) => {
                *existing = rect;
                true
            }
            None => {
                self.entries.push((key.clone(), rect));
                true
            }
        };
        if changed && !self.pending.contains(&key) {
            self.pending.push(key);
        }
        changed
    }

    /// The entries reordered so that `stacked` keys are on top in that order, and whether that
    /// changes the order of keys that were already stacked.
    fn restacked(&self, stacked: &[String]) -> (Vec<(String, Rect)>, bool) {
        let (mut below, mut above): (Vec<_>, Vec<_>) = self
            .entries
            .iter()
            .cloned()
            .partition(|(key, _)| !stacked.contains(key));
        let before: Vec<String> = above.iter().map(|(key, _)| key.clone()).collect();
        above.sort_by_key(|(key, _)| stacked.iter().position(|stacked| stacked == key));
        let reordered = above.iter().map(|(key, _)| key).ne(before.iter());
        below.extend(above);
        (below, reordered)
    }
}

const FLOATING_ROOT_Z: i32 = 40;
const MARGIN: f32 = 8.0;
const CASCADE: f32 = 24.0;
const TITLE_HEIGHT: f32 = 28.0;
const HEADER_MIN_WIDTH: f32 = 280.0;
const ICON_SIZE: f32 = 16.0;
/// The smallest size a box is resized to.
pub const FLOATING_MIN_SIZE: Vec2 = Vec2::new(160.0, 96.0);
const LEFT_SHARE: f32 = 1.0 / 5.3;
const RIGHT_SHARE: f32 = 1.3 / 5.3;
const BOTTOM_SHARE: f32 = 0.25;

/// Where box `index` of the `count` panels at `edge` starts in an inspector of `view` size.
pub(crate) fn placement_rect(edge: DockEdge, index: usize, count: usize, view: Vec2) -> Rect {
    let left_width = (view.x * LEFT_SHARE).round().max(FLOATING_MIN_SIZE.x);
    let right_width = (view.x * RIGHT_SHARE).round().max(FLOATING_MIN_SIZE.x);
    match edge {
        DockEdge::Left | DockEdge::Right => {
            let (y, height, cascade) = tile(
                MARGIN,
                view.y - 2.0 * MARGIN,
                index,
                count,
                FLOATING_MIN_SIZE.y,
            );
            let x = match edge {
                DockEdge::Left => MARGIN + cascade,
                _ => view.x - MARGIN - right_width - cascade,
            };
            let width = match edge {
                DockEdge::Left => left_width,
                _ => right_width,
            };
            Rect::new(x, y, x + width, y + height)
        }
        DockEdge::Top | DockEdge::Bottom => {
            let start = 2.0 * MARGIN + left_width;
            let end = view.x - 2.0 * MARGIN - right_width;
            let (x, width, cascade) = tile(start, end - start, index, count, FLOATING_MIN_SIZE.x);
            let height = (view.y * BOTTOM_SHARE).round().max(FLOATING_MIN_SIZE.y);
            let y = match edge {
                DockEdge::Top => MARGIN + cascade,
                _ => view.y - MARGIN - height - cascade,
            };
            Rect::new(x, y, x + width, y + height)
        }
    }
}

/// The edge of the inspector a box for a panel at `placement` starts at: the edge it names, or the
/// edge of the panel it refers to, or the edge a dock falls back to when there is no such panel or
/// the references go round in a cycle.
pub(crate) fn floating_edge(
    panels: &InspectorPanels,
    placement: &InspectorPanelPlacement,
) -> DockEdge {
    let mut current = placement;
    for _ in 0..=panels.iter().count() {
        let (InspectorPanelPlacement::Within(reference)
        | InspectorPanelPlacement::Beside(reference, _)) = current
        else {
            return current.side();
        };
        match panels.get(reference) {
            Some(panel) if reference != InspectorPanels::APP => current = panel.placement(),
            _ => return current.side(),
        }
    }
    placement.side()
}

/// The start, length and cascade offset of box `index` of `count` sharing `length` from `start`.
///
/// The boxes split the length with a margin between them. When that leaves one shorter than `min`,
/// each is `min` long and starts further along by an even step, offset sideways by a cascade.
fn tile(start: f32, length: f32, index: usize, count: usize, min: f32) -> (f32, f32, f32) {
    let count = count.max(1) as f32;
    let index = index as f32;
    let each = (length - MARGIN * (count - 1.0)) / count;
    if each >= min {
        return (start + index * (each + MARGIN), each, 0.0);
    }
    let step = match count > 1.0 {
        true => ((length - min) / (count - 1.0)).max(0.0),
        false => 0.0,
    };
    (start + index * step, min, index * CASCADE)
}

/// `rect` grown to the smallest box size, then moved and shrunk to lie inside an inspector of
/// `view` size as far as that size allows.
pub(crate) fn keep_in_view(rect: Rect, view: Vec2) -> Rect {
    let size = rect
        .size()
        .max(FLOATING_MIN_SIZE)
        .min(view.max(FLOATING_MIN_SIZE));
    let min = rect.min.min(view - size).max(Vec2::ZERO);
    Rect::from_corners(min, min + size)
}

/// The rectangle a box is laid out at, when its position and size are in pixels.
fn box_rect(node: &Node, transform: &UiTransform) -> Option<Rect> {
    let (Val::Px(x), Val::Px(y), Val::Px(width), Val::Px(height)) = (
        transform.translation.x,
        transform.translation.y,
        node.width,
        node.height,
    ) else {
        return None;
    };
    Some(Rect::new(x, y, x + width, y + height))
}

fn set_box_rect(node: &mut Node, transform: &mut UiTransform, rect: Rect) {
    let size = rect.size();
    if node.width != px(size.x) || node.height != px(size.y) {
        node.width = px(size.x);
        node.height = px(size.y);
    }
    let translation = Val2::px(rect.min.x, rect.min.y);
    if transform.translation != translation {
        transform.translation = translation;
    }
}

/// The size of the area the floating presentation covers: the viewport of the default UI camera.
#[derive(SystemParam)]
pub(crate) struct FloatingView<'w, 's> {
    ui_camera: DefaultUiCamera<'w, 's>,
    cameras: Query<'w, 's, &'static Camera>,
    ui_scale: Option<Res<'w, UiScale>>,
}

impl FloatingView<'_, '_> {
    fn size(&self) -> Option<Vec2> {
        let camera = self.cameras.get(self.ui_camera.get()?).ok()?;
        let scale = self.ui_scale.as_ref().map_or(1.0, |scale| scale.0);
        let size = camera.logical_viewport_size()? / scale;
        (size.x > 0.0 && size.y > 0.0).then_some(size)
    }
}

fn floating_scene() -> impl Scene {
    bsn! {
        InspectorFloating
        Name::new("Inspector")
        GlobalZIndex(FLOATING_ROOT_Z)
        Node {
            position_type: PositionType::Absolute,
            width: percent(100),
            height: percent(100),
        }
        Pickable::IGNORE
        Children [ @toolbar() ]
    }
}

fn floating_box(key: String, rect: Rect) -> impl Scene {
    let marker = FloatingPanelBox { key: key.clone() };
    let title = FloatingPanelTitle(key.clone());
    let body = FloatingPanelBody(key.clone());
    let menu =
        ActionContextMenu::new(PANEL_CONTEXT).with_args(ActionArgs::new().with("key", key.clone()));
    let close = RunAction::new::<ClosePanel>().with_args(ClosePanel::args(key));
    let transform = UiTransform::from_translation(Val2::px(rect.min.x, rect.min.y));
    let size = rect.size();
    bsn! {
        marker
        Dialog
        DialogResize { min_size: FLOATING_MIN_SIZE }
        Node {
            position_type: PositionType::Absolute,
            left: px(0),
            top: px(0),
            width: {px(size.x)},
            height: {px(size.y)},
            flex_direction: FlexDirection::Column,
            border: UiRect::all(px(1)),
            border_radius: BorderRadius::all(px(4)),
        }
        transform
        ThemeBackgroundColor(tokens::PANE_BODY_BG)
        ThemeBorderColor(tokens::DIALOG_BORDER)
        InheritableThemeTextColor(tokens::TEXT_MAIN)
        Children [
            DialogDragHandle
            menu
            Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                flex_shrink: 0.0,
                height: px(TITLE_HEIGHT),
                padding: UiRect {
                    left: px(8),
                    right: px(2),
                },
                column_gap: px(4),
                border_radius: BorderRadius::top(px(3)),
            }
            ThemeBackgroundColor(tokens::TAB_STRIP_BG)
            InheritableThemeTextColor(tokens::TAB_TEXT_SELECTED)
            Children [
                title
                InheritableFont {
                    font: FontSourceTemplate::Families(fonts::SANS),
                    font_size: size::MEDIUM_FONT,
                    weight: FontWeight::NORMAL,
                }
                Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    flex_grow: 1.0,
                    flex_shrink: 1.0,
                    min_width: px(0),
                    column_gap: px(6),
                    overflow: Overflow::clip_x(),
                }
                --
                @FeathersToolButton {
                    @variant: ButtonVariant::Plain,
                    @caption: bsn! { @icon(icons::X) },
                }
                FloatingPanelClose
                close
            ]
            --
            body
            Node {
                flex_direction: FlexDirection::Column,
                flex_grow: 1.0,
                min_width: px(0),
                min_height: px(0),
                overflow: Overflow::clip(),
            }
        ]
    }
}

fn title_contents(panels: &InspectorPanels, key: &str, show_header: bool) -> impl Scene {
    let panel = panels.get(key);
    let title = panel.map_or(key, InspectorPanel::title).to_string();
    let image = panel.and_then(InspectorPanel::icon).map(|icon| {
        let icon = icon.to_string();
        bsn! {
            Node {
                width: px(ICON_SIZE),
                height: px(ICON_SIZE),
                flex_shrink: 0.0,
            }
            ImageNode { image: {icon.clone()} }
            ThemedIcon
            Pickable::IGNORE
        }
    });
    let header = panel.and_then(InspectorPanel::header_scene).map(|header| {
        let display = header_display(show_header);
        bsn! {
            FloatingPanelHeader
            Node {
                display: {display},
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                flex_grow: 1.0,
                flex_shrink: 1.0,
                min_width: px(0),
                column_gap: px(4),
                overflow: Overflow::clip_x(),
            }
            Children [ @{header} ]
        }
    });
    bsn! {
        Children [
            @{image}
            --
            @caption(title)
            Node { flex_shrink: 0.0 }
            Pickable::IGNORE
            --
            @{header}
        ]
    }
}

fn header_display(show: bool) -> Display {
    match show {
        true => Display::Flex,
        false => Display::None,
    }
}

fn place_floating_boxes(
    roots: Query<(Entity, Option<&Children>), With<InspectorFloating>>,
    boxes: Query<(Entity, &FloatingPanelBox)>,
    panels: Res<InspectorPanels>,
    mut layout: ResMut<FloatingLayout>,
    view: FloatingView,
    mut seen_view: Local<Option<Vec2>>,
    mut commands: Commands,
) {
    if roots.is_empty() {
        return;
    }
    let Some(view) = view.size() else {
        return;
    };
    let resized = seen_view.replace(view) != Some(view);
    let open: Vec<&str> = panels
        .iter()
        .map(|(key, _)| key)
        .filter(|key| panels.is_open(key))
        .collect();
    for (root, children) in &roots {
        let spawned: Vec<(Entity, &str)> = children
            .into_iter()
            .flatten()
            .filter_map(|&child| boxes.get(child).ok())
            .map(|(entity, panel_box)| (entity, panel_box.key()))
            .collect();
        let mut kept: Vec<&str> = Vec::new();
        for &(entity, key) in &spawned {
            if open.contains(&key) && !kept.contains(&key) {
                kept.push(key);
            } else {
                commands.entity(entity).despawn();
            }
        }
        let missing: Vec<&str> = open
            .iter()
            .copied()
            .filter(|key| !kept.contains(key))
            .collect();
        for &key in open.iter() {
            let current = layout.rect(key);
            let wanted = match current {
                Some(rect) if resized || missing.contains(&key) => keep_in_view(rect, view),
                Some(rect) => rect,
                None => keep_in_view(default_rect(&panels, key, view), view),
            };
            if current != Some(wanted) {
                layout.place(key.to_string(), wanted);
            }
        }
        let order: Vec<(String, Rect)> = layout
            .iter()
            .filter(|(key, _)| missing.contains(key))
            .map(|(key, rect)| (key.to_string(), rect))
            .collect();
        for (key, rect) in order {
            commands
                .spawn_scene(floating_box(key, rect))
                .insert(ChildOf(root));
        }
    }
}

fn default_rect(panels: &InspectorPanels, key: &str, view: Vec2) -> Rect {
    let Some(panel) = panels.get(key) else {
        return placement_rect(DockEdge::Bottom, 0, 1, view);
    };
    if let Some(rect) = panel.floating_rect() {
        return rect;
    }
    let edge = floating_edge(panels, panel.placement());
    let shared: Vec<&str> = panels
        .iter()
        .filter(|(_, other)| {
            other.floating_rect().is_none() && floating_edge(panels, other.placement()) == edge
        })
        .map(|(key, _)| key)
        .collect();
    let index = shared.iter().position(|other| *other == key).unwrap_or(0);
    placement_rect(edge, index, shared.len(), view)
}

fn build_floating_panels(
    bodies: Query<(Entity, Ref<FloatingPanelBody>, Option<&BuiltPanel>)>,
    titles: Query<(Entity, Ref<FloatingPanelTitle>, Option<&BuiltPanel>)>,
    boxes: Query<(&FloatingPanelBox, &Node)>,
    panels: Res<InspectorPanels>,
    mut commands: Commands,
) {
    for (body, marker, built) in &bodies {
        if marker.is_added() || panels.is_changed() {
            build_panel_body(&mut commands, body, &marker.0, &panels, built);
        }
    }
    for (title, marker, built) in &titles {
        if !(marker.is_added() || panels.is_changed()) {
            continue;
        }
        let revision = panel_revision(&panels, &marker.0);
        if built == Some(&revision) {
            continue;
        }
        let wide = boxes
            .iter()
            .find(|(panel_box, _)| panel_box.key == marker.0)
            .is_some_and(|(_, node)| wide_enough(node));
        let mut title = commands.entity(title);
        if built.is_some() {
            title.despawn_related::<Children>();
        }
        title
            .insert(revision)
            .apply_scene(title_contents(&panels, &marker.0, wide));
    }
}

fn wide_enough(node: &Node) -> bool {
    matches!(node.width, Val::Px(width) if width >= HEADER_MIN_WIDTH)
}

fn fit_floating_headers(
    boxes: Query<&Node, With<FloatingPanelBox>>,
    mut headers: Query<
        (Entity, &mut Node),
        (
            With<FloatingPanelHeader>,
            bevy_ecs::query::Without<FloatingPanelBox>,
        ),
    >,
    parents: Query<&ChildOf>,
) {
    for (header, mut node) in &mut headers {
        let Some(owner) = parents
            .iter_ancestors(header)
            .find_map(|ancestor| boxes.get(ancestor).ok())
        else {
            continue;
        };
        let display = header_display(wide_enough(owner));
        if node.display != display {
            node.display = display;
        }
    }
}

/// Moves and sizes the boxes whose rectangle was set in the layout, rather than by the user
/// moving or resizing the box, kept to the smallest box size and in view.
fn apply_floating_rects(
    mut layout: ResMut<FloatingLayout>,
    mut boxes: Query<(&FloatingPanelBox, &mut Node, &mut UiTransform)>,
    view: FloatingView,
) {
    if layout.pending.is_empty() {
        return;
    }
    let view = view.size();
    let layout = layout.as_mut();
    for (panel_box, mut node, mut transform) in &mut boxes {
        if !layout.pending.contains(&panel_box.key) {
            continue;
        }
        let Some(rect) = layout.rect(&panel_box.key) else {
            continue;
        };
        let fitted = match view {
            Some(view) => keep_in_view(rect, view),
            None => Rect::from_corners(rect.min, rect.min + rect.size().max(FLOATING_MIN_SIZE)),
        };
        if fitted != rect
            && let Some((_, entry)) = layout
                .entries
                .iter_mut()
                .find(|(key, _)| *key == panel_box.key)
        {
            *entry = fitted;
        }
        if box_rect(&node, &transform) != Some(fitted) {
            set_box_rect(&mut node, &mut transform, fitted);
        }
    }
    layout.pending.clear();
}

/// Takes the rectangles of the boxes the user moved or resized since the last frame.
fn read_floating_rects(
    mut layout: ResMut<FloatingLayout>,
    boxes: Query<
        (&FloatingPanelBox, &Node, &UiTransform),
        Or<(Changed<Node>, Changed<UiTransform>)>,
    >,
) {
    for (panel_box, node, transform) in &boxes {
        let Some(rect) = box_rect(node, transform) else {
            continue;
        };
        if layout.pending.contains(&panel_box.key) || layout.rect(&panel_box.key) == Some(rect) {
            continue;
        }
        layout.follow_box(&panel_box.key, rect);
    }
}

fn read_floating_order(
    stack: Res<DialogStack>,
    boxes: Query<&FloatingPanelBox>,
    mut layout: ResMut<FloatingLayout>,
) {
    let stacked: Vec<String> = stack
        .iter()
        .filter_map(|entity| boxes.get(entity).ok())
        .map(|panel_box| panel_box.key.clone())
        .collect();
    if stacked.is_empty() {
        return;
    }
    let (entries, reordered) = layout.restacked(&stacked);
    if entries == layout.entries {
        return;
    }
    let layout = layout.as_mut();
    layout.entries = entries;
    if reordered {
        layout.changes += 1;
    }
}

fn raise_opened_box(
    open: On<OpenInspectorPanel>,
    boxes: Query<(Entity, &FloatingPanelBox)>,
    mut stack: ResMut<DialogStack>,
) {
    let Some((entity, _)) = boxes
        .iter()
        .find(|(_, panel_box)| panel_box.key == open.key)
    else {
        return;
    };
    if stack.iter().last() != Some(entity) {
        stack.raise(entity);
    }
}

/// Restores the default rectangles and stacking order: the boxes in the order their panels are
/// registered, the last on top.
fn reset_floating_layout(
    reset: On<InspectorLayoutReset>,
    panels: Res<InspectorPanels>,
    boxes: Query<(Entity, &FloatingPanelBox)>,
    mut stack: ResMut<DialogStack>,
    mut layout: ResMut<FloatingLayout>,
) {
    if reset.key != InspectorPresentations::FLOATING {
        return;
    }
    layout.entries.clear();
    layout.changes += 1;
    for (key, _) in panels.iter() {
        if let Some((entity, _)) = boxes.iter().find(|(_, panel_box)| panel_box.key == key) {
            stack.raise(entity);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
