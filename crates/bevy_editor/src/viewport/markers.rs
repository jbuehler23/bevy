//! Shapes for the entities of the open scene that draw nothing.

use core::any::TypeId;

use alloc::vec::Vec;

use bevy_app::{App, PostUpdate, PreUpdate};
use bevy_asset::{AssetEventSystems, Assets, Handle};
use bevy_bsn::types::BsnEntry;
use bevy_camera::{
    visibility::{
        InheritedVisibility, RenderLayers, Visibility, VisibilityClass, VisibilitySystems,
    },
    Camera, Camera2d, Camera3d, CameraUpdateSystems,
};
use bevy_color::Color;
use bevy_ecs::{
    archetype::Archetype, component::ComponentId, entity::EntityHashSet, prelude::*,
    system::SystemParam,
};
use bevy_feathers::palette;
use bevy_gizmos::{retained::Gizmo, GizmoAsset};
use bevy_inspector::{
    entity_tree::InspectorUi, InspectorAlsoSelected, InspectorSelection, InspectorSource,
    LockedEntities,
};
use bevy_light::{
    cluster::ClusterVisibilityClass, DirectionalLight, PointLight, RectLight, SpotLight,
};
use bevy_math::{Mat4, Rect, Vec2, Vec3};
use bevy_operations::{
    args::OperationArgs,
    operation::{AvailabilitySystem, Operation, OperationOutcome, OperationSystem, ReasonSystem},
    run::OperationsAppExt,
};
use bevy_picking::{
    backend::{HitData, PointerHits},
    pointer::{PointerId, PointerLocation},
    PickingSystems,
};
use bevy_reflect::{std_traits::ReflectDefault, Reflect};
use bevy_scene_document::{PreviewOf, PreviewScene, SceneNode};
#[cfg(feature = "bevy_settings")]
use bevy_settings::{ReflectSettingsGroup, SettingsGroup};
use bevy_transform::{components::GlobalTransform, TransformSystems};

use super::{
    operations::{viewport_not_shown, viewport_shown},
    EditorViewport, EditorViewportCamera, LightLayer,
};
use crate::{scene::hide_previews, EditorMenuAppExt, EditorMenuEntry, ScenePaneMenus};

/// How far a shape reaches from its middle, in logical pixels.
const MARKER_RADIUS: f32 = 11.0;
/// How far from the middle a click still selects.
const CLICK_RADIUS: f32 = 12.0;
/// How far the longest line reaches, as a multiple of [`MARKER_RADIUS`].
const LONGEST_LINE: f32 = 2.4;
/// How far the frame around a selected marker is from its middle, as a multiple of
/// [`MARKER_RADIUS`].
const SELECTED_FRAME: f32 = 1.35;
const LINE_WIDTH: f32 = 2.0;

/// Whether the viewports show a shape for the entities of the open scene that draw nothing, such as
/// lights, cameras and empty entities.
///
/// It is saved between runs with the `bevy_settings` feature and `SettingsPlugin`.
#[derive(Resource, Reflect, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Resource, Default, Clone, Debug, PartialEq)]
#[cfg_attr(feature = "bevy_settings", derive(SettingsGroup))]
#[cfg_attr(feature = "bevy_settings", reflect(SettingsGroup))]
#[cfg_attr(
    feature = "bevy_settings",
    settings_group(group = "markers", file = "editor")
)]
pub struct EditorMarkers {
    /// Shows the shapes when `true`, the default.
    pub shown: bool,
}

impl Default for EditorMarkers {
    fn default() -> Self {
        Self { shown: true }
    }
}

/// Shows or hides the shapes for entities that draw nothing, see [`EditorMarkers`].
pub struct ToggleMarkers;

impl Operation for ToggleMarkers {
    const ID: &'static str = "editor.viewport.toggle_markers";
    const LABEL: &'static str = "Toggle Markers";
    const DESCRIPTION: &'static str =
        "Shows or hides the shapes for lights, cameras and other entities that draw nothing";

    fn system() -> OperationSystem {
        OperationSystem::new(
            |_: InRef<OperationArgs>, mut markers: ResMut<EditorMarkers>| {
                markers.shown = !markers.shown;
                OperationOutcome::Finished
            },
        )
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(viewport_shown())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(viewport_not_shown())
    }
}

/// The lines that stand for an entity in a viewport.
///
/// They keep their size on the screen. The points are from -1 to 1, with x to the right and y up.
#[derive(Clone, Debug, PartialEq)]
pub struct MarkerShape {
    color: Color,
    lines: Vec<[Vec2; 2]>,
    has_direction: bool,
}

impl MarkerShape {
    /// A shape without lines.
    pub fn new(color: Color) -> Self {
        Self {
            color,
            lines: Vec::new(),
            has_direction: false,
        }
    }

    /// Adds lines from each point to the next one.
    pub fn with_path(mut self, points: impl IntoIterator<Item = Vec2>) -> Self {
        let mut points = points.into_iter();
        if let Some(mut from) = points.next() {
            for to in points {
                self.lines.push([from, to]);
                from = to;
            }
        }
        self
    }

    /// Adds a circle.
    pub fn with_circle(self, center: Vec2, radius: f32) -> Self {
        const SIDES: u8 = 8;
        self.with_path((0..=SIDES).map(|side| {
            let angle = f32::from(side) / f32::from(SIDES) * core::f32::consts::TAU;
            center + radius * Vec2::from_angle(angle)
        }))
    }

    /// Adds a line along the forward direction of the entity.
    pub fn with_direction(mut self) -> Self {
        self.has_direction = true;
        self
    }
}

/// Registers the shapes that viewports show for components.
pub trait EditorMarkerAppExt {
    /// Shows `shape` in viewports at the entities of the open scene that have a `C` and draw nothing
    /// themselves. If several components of an entity have a shape, the one registered last is shown.
    fn register_viewport_marker<C: Component>(&mut self, shape: MarkerShape) -> &mut Self;
}

impl EditorMarkerAppExt for App {
    fn register_viewport_marker<C: Component>(&mut self, shape: MarkerShape) -> &mut Self {
        let component = self.world_mut().register_component::<C>();
        let mut shapes = self.world_mut().get_resource_or_init::<RegisteredMarkers>();
        let is_new = shapes.0.iter().all(|(known, _)| *known != component);
        shapes.0.retain(|(known, _)| *known != component);
        shapes.0.push((component, shape));
        self.init_resource::<MarkedEntities>();
        if is_new {
            self.add_observer(|_: On<Add<C>>, mut marked: ResMut<MarkedEntities>| {
                marked.is_current = false;
            })
            .add_observer(|_: On<Remove<C>>, mut marked: ResMut<MarkedEntities>| {
                marked.is_current = false;
            });
        }
        self
    }
}

#[derive(Resource, Default)]
pub(super) struct RegisteredMarkers(pub(super) Vec<(ComponentId, MarkerShape)>);

/// The entities with a marker.
#[derive(Resource, Default)]
pub(super) struct MarkedEntities {
    pub(super) entities: Vec<Marked>,
    is_current: bool,
    version: u64,
}

pub(super) struct Marked {
    /// The entity in the preview.
    entity: Entity,
    /// The entity of the scene that a click selects.
    pub(super) selects: Entity,
    /// The position in [`RegisteredMarkers`], or `None` for the plain shape.
    pub(super) shape: Option<usize>,
}

/// Put on a camera of the editor other than those of the viewports to show the markers to it.
#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct ShowMarkers;

/// The lines of the markers for one camera, on the entity that draws them.
#[derive(Component)]
pub(super) struct MarkerLines {
    camera: Entity,
    seen: Option<MarkerView>,
}

/// What the lines for a camera depend on.
#[derive(Clone, Copy, PartialEq)]
struct MarkerView {
    version: u64,
    clip_from_view: Mat4,
    world_from_view: GlobalTransform,
    screen: Rect,
}

pub(super) fn add_markers(app: &mut App) {
    let sun = Color::srgb(1.0, 0.75, 0.1);
    let camera = Color::srgb(0.3, 0.9, 1.0);
    let rays = |from: f32, to: f32| {
        (0..8_u8).map(move |ray| {
            let along = Vec2::from_angle(f32::from(ray) * core::f32::consts::FRAC_PI_4);
            [along * from, along * to]
        })
    };
    let directional = rays(0.65, 1.0)
        .fold(MarkerShape::new(sun), MarkerShape::with_path)
        .with_circle(Vec2::ZERO, 0.42)
        .with_direction();
    let point = MarkerShape::new(sun)
        .with_circle(Vec2::new(0.0, 0.3), 0.6)
        .with_path([(-0.3, -0.25), (-0.3, -0.85), (0.3, -0.85), (0.3, -0.25)].map(Vec2::from))
        .with_path([(-0.3, -0.55), (0.3, -0.55)].map(Vec2::from));
    let spot = MarkerShape::new(sun)
        .with_path(
            [
                (-0.25, 0.9),
                (0.25, 0.9),
                (0.7, 0.0),
                (-0.7, 0.0),
                (-0.25, 0.9),
            ]
            .map(Vec2::from),
        )
        .with_path([(-0.5, -0.3), (-0.75, -0.8)].map(Vec2::from))
        .with_path([(0.0, -0.3), (0.0, -0.9)].map(Vec2::from))
        .with_path([(0.5, -0.3), (0.75, -0.8)].map(Vec2::from))
        .with_direction();
    let rect = MarkerShape::new(sun)
        .with_path(
            [
                (-0.9, 0.1),
                (-0.9, 0.8),
                (0.9, 0.8),
                (0.9, 0.1),
                (-0.9, 0.1),
            ]
            .map(Vec2::from),
        )
        .with_path([(-0.6, -0.2), (-0.6, -0.8)].map(Vec2::from))
        .with_path([(0.0, -0.2), (0.0, -0.8)].map(Vec2::from))
        .with_path([(0.6, -0.2), (0.6, -0.8)].map(Vec2::from))
        .with_direction();
    let camera = MarkerShape::new(camera)
        .with_path(
            [
                (-1.0, -0.55),
                (-1.0, 0.55),
                (0.3, 0.55),
                (0.3, -0.55),
                (-1.0, -0.55),
            ]
            .map(Vec2::from),
        )
        .with_path([(0.3, 0.0), (1.0, 0.5), (1.0, -0.5), (0.3, 0.0)].map(Vec2::from))
        .with_direction();
    app.init_resource::<EditorMarkers>()
        .register_type::<EditorMarkers>()
        .register_viewport_marker::<DirectionalLight>(directional)
        .register_viewport_marker::<PointLight>(point)
        .register_viewport_marker::<SpotLight>(spot)
        .register_viewport_marker::<RectLight>(rect)
        .register_viewport_marker::<Camera2d>(camera.clone())
        .register_viewport_marker::<Camera3d>(camera)
        .register_operation::<ToggleMarkers>()
        .add_scene_pane_menu_entry(
            ScenePaneMenus::VIEW,
            EditorMenuEntry::operation::<ToggleMarkers>(),
        )
        .add_systems(PreUpdate, pick_markers.in_set(PickingSystems::Backend))
        .add_systems(
            PostUpdate,
            (find_marked_entities, draw_markers)
                .chain()
                .after(super::ViewportSystems)
                .after(TransformSystems::Propagate)
                .after(VisibilitySystems::VisibilityPropagate)
                .after(hide_previews)
                .after(CameraUpdateSystems)
                .before(VisibilitySystems::CheckVisibility)
                .before(AssetEventSystems),
        );
    #[cfg(feature = "bevy_settings")]
    super::save_on_change::<EditorMarkers>(app);
}

fn plain_shape() -> MarkerShape {
    MarkerShape::new(Color::srgb(1.0, 0.4, 0.85))
        .with_path([(0.0, 0.8), (0.8, 0.0), (0.0, -0.8), (-0.8, 0.0), (0.0, 0.8)].map(Vec2::from))
        .with_path([(-0.3, 0.0), (0.3, 0.0)].map(Vec2::from))
        .with_path([(0.0, -0.3), (0.0, 0.3)].map(Vec2::from))
}

#[derive(SystemParam)]
struct MarkerChanges<'w, 's> {
    changed: Query<
        'w,
        's,
        (),
        (
            With<GlobalTransform>,
            Or<(
                Added<GlobalTransform>,
                Changed<Children>,
                Changed<InheritedVisibility>,
                Changed<PreviewOf>,
                Changed<VisibilityClass>,
            )>,
        ),
    >,
    written: Query<'w, 's, (), Or<(Changed<SceneNode>, Changed<PreviewScene>)>>,
    placed: Query<'w, 's, (), With<GlobalTransform>>,
    transforms: RemovedComponents<'w, 's, GlobalTransform>,
    children: RemovedComponents<'w, 's, Children>,
    parents: RemovedComponents<'w, 's, ChildOf>,
    visibilities: RemovedComponents<'w, 's, InheritedVisibility>,
    classes: RemovedComponents<'w, 's, VisibilityClass>,
}

impl MarkerChanges<'_, '_> {
    fn any(&mut self) -> bool {
        let placed = &self.placed;
        let mut removed = self
            .children
            .read()
            .chain(self.parents.read())
            .chain(self.visibilities.read())
            .chain(self.classes.read());
        let is_restructured = removed.any(|entity| placed.contains(entity));
        self.children.clear();
        self.parents.clear();
        self.visibilities.clear();
        self.classes.clear();
        let is_removed = self.transforms.read().count() > 0;
        is_restructured || is_removed || !self.changed.is_empty() || !self.written.is_empty()
    }
}

type Previewed = (
    &'static Archetype,
    Has<GlobalTransform>,
    Option<&'static InheritedVisibility>,
    Option<&'static VisibilityClass>,
    Option<&'static PreviewOf>,
    Option<&'static Children>,
);

struct Visited {
    entity: Entity,
    parent: Option<usize>,
    selects: Entity,
    shape: Option<usize>,
    is_placed: bool,
    is_shown: bool,
    draws: bool,
    /// Whether it gets the plain shape if nothing is below it.
    is_own: bool,
    /// Whether it gets the plain shape even with other markers below it.
    has_own_components: bool,
    is_above_drawn: bool,
    is_above_marker: bool,
}

/// Finds the entities of the previews that get a marker.
///
/// An entity with a registered shape gets it unless it draws something itself. Other entities get the
/// plain shape if they are written in the open scene and nothing below them is drawn. A group of
/// other markers gets none, and neither does the root of the scene.
fn find_marked_entities(
    markers: Res<EditorMarkers>,
    shapes: Res<RegisteredMarkers>,
    viewports: Query<(), With<EditorViewportCamera>>,
    others: Query<(), With<ShowMarkers>>,
    roots: Query<(Entity, &PreviewOf), Without<ChildOf>>,
    previewed: Query<Previewed>,
    nodes: Query<(&SceneNode, Has<PreviewScene>)>,
    mut changes: MarkerChanges,
    mut marked: ResMut<MarkedEntities>,
) {
    let is_changed = changes.any() || shapes.is_changed();
    if (viewports.is_empty() || !markers.shown) && others.is_empty() {
        if marked.is_current || !marked.entities.is_empty() {
            marked.entities.clear();
            marked.is_current = false;
        }
        return;
    }
    if marked.is_current && !is_changed {
        return;
    }

    let mut visited = Vec::new();
    let visit = |entity: Entity, above: Option<(usize, &Visited)>| {
        let (archetype, is_placed, visibility, class, preview, _) = previewed.get(entity).ok()?;
        let node = preview.and_then(|preview| nodes.get(preview.0).ok());
        let mut shapes = shapes.0.iter();
        Some(Visited {
            entity,
            parent: above.map(|(index, _)| index),
            selects: preview.map_or_else(
                || above.map_or(entity, |(_, above)| above.selects),
                |preview| preview.0,
            ),
            shape: shapes.rposition(|(component, _)| archetype.contains(*component)),
            is_placed,
            is_shown: visibility.map_or_else(
                || above.is_none_or(|(_, above)| above.is_shown),
                |visibility| visibility.get(),
            ),
            draws: class.is_some_and(|class| {
                let lights = TypeId::of::<ClusterVisibilityClass>();
                class.iter().any(|class| *class != lights)
            }),
            is_own: node.is_some_and(|(_, is_root)| !is_root),
            has_own_components: node.is_some_and(|(node, _)| has_own_components(node)),
            is_above_drawn: false,
            is_above_marker: false,
        })
    };
    visited.extend(roots.iter().filter_map(|(root, _)| visit(root, None)));
    let mut index = 0;
    while let Some(entity) = visited.get(index).map(|visited: &Visited| visited.entity) {
        let children = previewed
            .get(entity)
            .ok()
            .and_then(|(.., children)| children);
        for child in children.into_iter().flatten() {
            let child = visit(*child, Some((index, &visited[index])));
            visited.extend(child);
        }
        index += 1;
    }

    let mut entities = Vec::new();
    for index in (0..visited.len()).rev() {
        let entity = &visited[index];
        let is_marked = entity.is_placed
            && !entity.draws
            && (entity.shape.is_some()
                || (entity.is_own
                    && !entity.is_above_drawn
                    && (entity.has_own_components || !entity.is_above_marker)));
        if is_marked && entity.is_shown {
            entities.push(Marked {
                entity: entity.entity,
                selects: entity.selects,
                shape: entity.shape,
            });
        }
        let is_drawn = entity.draws || entity.is_above_drawn;
        let has_marker = is_marked || entity.is_above_marker;
        if let Some(parent) = entity.parent {
            visited[parent].is_above_drawn |= is_drawn;
            visited[parent].is_above_marker |= has_marker;
        }
    }
    marked.entities = entities;
    marked.is_current = true;
    marked.version += 1;
}

/// Whether an entity of a scene has more than a name, a place and entities below it.
fn has_own_components(node: &SceneNode) -> bool {
    node.0.node.entries.iter().any(|entry| match &entry.node {
        BsnEntry::FromTemplatePatch(patch) => !patch
            .path
            .segments
            .iter()
            .any(|segment| matches!(segment.ident.0.as_str(), "Transform" | "Visibility")),
        _ => false,
    })
}

/// How a camera shows points of the world on its part of the screen.
#[derive(Clone, Copy)]
struct Lens {
    clip_from_world: Mat4,
    screen: Rect,
    /// How long a logical pixel is in the world, at a distance of 1 from a perspective camera.
    pixel: f32,
}

impl Lens {
    fn new(camera: &Camera, transform: &GlobalTransform) -> Option<Self> {
        let screen = camera.logical_viewport_rect()?;
        let clip_from_view = camera.clip_from_view();
        let pixel = 2.0 / (clip_from_view.y_axis.y * screen.height());
        (pixel.is_finite() && !screen.is_empty()).then(|| Self {
            clip_from_world: clip_from_view * transform.affine().inverse(),
            screen,
            pixel,
        })
    }

    /// Where `point` is on the screen, and the depth that `pixel` has to be multiplied with. `None`
    /// if it is not between the near and the far plane.
    fn see(&self, point: Vec3) -> Option<(Vec2, f32)> {
        let clip = self.clip_from_world * point.extend(1.0);
        if clip.w <= 0.0 || clip.z < 0.0 || clip.z > clip.w {
            return None;
        }
        let on_screen = Vec2::new(clip.x, -clip.y) / clip.w * 0.5 + 0.5;
        let on_screen = self.screen.min + on_screen * self.screen.size();
        on_screen.is_finite().then_some((on_screen, clip.w))
    }
}

/// The markers that the viewports show.
#[derive(SystemParam)]
pub(super) struct ShownMarkers<'w, 's> {
    settings: Res<'w, EditorMarkers>,
    marked: Res<'w, MarkedEntities>,
    transforms: Query<'w, 's, &'static GlobalTransform>,
    locked: LockedEntities<'w, 's>,
}

impl ShownMarkers<'_, '_> {
    /// Where the markers are on the screen of a camera, with their distance from it.
    fn on_screen(
        &self,
        camera: &Camera,
        transform: &GlobalTransform,
    ) -> impl Iterator<Item = (&Marked, Vec2, f32)> {
        let lens = Lens::new(camera, transform).filter(|_| self.settings.shown);
        let eye = transform.translation();
        lens.into_iter().flat_map(move |lens| {
            self.marked.entities.iter().filter_map(move |marked| {
                let place = self.transforms.get(marked.entity).ok()?.translation();
                let (at, _) = lens.see(place)?;
                Some((marked, at, eye.distance(place)))
            })
        })
    }

    /// The entities of the scene whose markers touch `area`, without locked ones.
    pub(super) fn in_area(
        &self,
        camera: &Camera,
        transform: &GlobalTransform,
        area: Rect,
    ) -> impl Iterator<Item = Entity> {
        let area = area.inflate(MARKER_RADIUS);
        self.on_screen(camera, transform)
            .filter(move |(_, at, _)| area.contains(*at))
            .filter(|(marked, ..)| !self.locked.contains(marked.selects))
            .map(|(marked, ..)| marked.selects)
    }

    /// The nearest entity that is not locked whose marker is at the point `pointer`, with its distance.
    fn at(
        &self,
        camera: &Camera,
        transform: &GlobalTransform,
        pointer: Vec2,
    ) -> Option<(Entity, f32)> {
        self.on_screen(camera, transform)
            .filter(|(_, at, _)| at.distance_squared(pointer) <= CLICK_RADIUS * CLICK_RADIUS)
            .filter(|(marked, ..)| !self.locked.contains(marked.selects))
            .map(|(marked, _, distance)| (marked.entity, distance))
            .min_by(|(_, left), (_, right)| left.total_cmp(right))
    }
}

/// Reports the marker under the pointer before everything that is drawn, since it is drawn on top.
fn pick_markers(
    viewports: Query<(&PointerId, &PointerLocation), With<EditorViewport>>,
    cameras: Query<(Entity, &EditorViewportCamera, &Camera, &GlobalTransform)>,
    markers: ShownMarkers,
    mut hits: MessageWriter<PointerHits>,
) {
    for (entity, viewport, camera, transform) in &cameras {
        let Ok((pointer, location)) = viewports.get(viewport.viewport) else {
            continue;
        };
        let Some(location) = &location.location else {
            continue;
        };
        if let Some((marker, distance)) = markers.at(camera, transform, location.position) {
            let hit = HitData::new(entity, distance, None, None);
            hits.write(PointerHits::new(
                *pointer,
                alloc::vec![(marker, hit)],
                f32::MAX,
            ));
        }
    }
}

type MarkerCamera = (
    Entity,
    &'static Camera,
    &'static GlobalTransform,
    &'static LightLayer,
    Has<EditorViewportCamera>,
    Has<ShowMarkers>,
);

/// Draws the markers for each camera on the layer that only this camera has. The lines are made again
/// only when the camera, a marker or the selection changes.
fn draw_markers(
    settings: Res<EditorMarkers>,
    shapes: Res<RegisteredMarkers>,
    selection: Res<InspectorSelection>,
    also: Res<InspectorAlsoSelected>,
    cameras: Query<MarkerCamera>,
    transforms: Query<&GlobalTransform>,
    moved: Query<(), Changed<GlobalTransform>>,
    mut marked: ResMut<MarkedEntities>,
    mut drawings: Query<(Entity, &mut MarkerLines, &Gizmo)>,
    assets: Option<ResMut<Assets<GizmoAsset>>>,
    mut plain: Local<Option<MarkerShape>>,
    mut commands: Commands,
) {
    let Some(mut assets) = assets else {
        return;
    };
    let is_moved = || {
        let mut entities = marked.entities.iter();
        !moved.is_empty() && entities.any(|marked| moved.contains(marked.entity))
    };
    if !marked.entities.is_empty()
        && (selection.is_changed() || also.is_changed() || shapes.is_changed() || is_moved())
    {
        marked.version += 1;
    }
    let shows = |camera: Entity| {
        cameras.get(camera).is_ok_and(|(.., is_viewport, always)| {
            !marked.entities.is_empty() && (always || (is_viewport && settings.shown))
        })
    };
    let mut drawn = EntityHashSet::default();
    for (drawing, lines, _) in &drawings {
        if shows(lines.camera) {
            drawn.insert(lines.camera);
        } else {
            commands.entity(drawing).despawn();
        }
    }
    for (camera, _, _, layer, ..) in &cameras {
        if !shows(camera) || drawn.contains(&camera) {
            continue;
        }
        let handle: Handle<GizmoAsset> = assets.add(GizmoAsset::new());
        let mut gizmo = Gizmo {
            handle,
            depth_bias: -1.0,
            ..Default::default()
        };
        gizmo.line_config.width = LINE_WIDTH;
        commands.spawn((
            Name::new("Markers"),
            MarkerLines { camera, seen: None },
            InspectorUi,
            gizmo,
            Visibility::Visible,
            RenderLayers::none().with(layer.0),
        ));
    }

    let mut selected = None;
    for (_, mut lines, gizmo) in &mut drawings {
        if !shows(lines.camera) {
            continue;
        }
        let Ok((_, camera, transform, ..)) = cameras.get(lines.camera) else {
            continue;
        };
        let Some(lens) = Lens::new(camera, transform) else {
            continue;
        };
        let view = MarkerView {
            version: marked.version,
            clip_from_view: camera.clip_from_view(),
            world_from_view: *transform,
            screen: lens.screen,
        };
        if lines.seen == Some(view) {
            continue;
        }
        let Some(mut asset) = assets.get_mut(&gizmo.handle) else {
            continue;
        };
        lines.seen = Some(view);
        asset.clear();
        let selected = selected.get_or_insert_with(|| {
            also.all(&selection)
                .filter(|selected| selected.source == InspectorSource::Local)
                .map(|selected| selected.entity)
                .collect::<EntityHashSet>()
        });
        let plain = plain.get_or_insert_with(plain_shape);
        let around = lens.screen.inflate(MARKER_RADIUS * LONGEST_LINE);
        let [right, up] = [*transform.right(), *transform.up()];
        for marked in &marked.entities {
            let Ok(transform) = transforms.get(marked.entity) else {
                continue;
            };
            let place = transform.translation();
            let Some((_, depth)) = lens.see(place).filter(|(at, _)| around.contains(*at)) else {
                continue;
            };
            let shape = marked.shape.map_or(&*plain, |shape| &shapes.0[shape].1);
            let size = MARKER_RADIUS * lens.pixel * depth;
            let [right, up] = [right * size, up * size];
            let point = |point: Vec2| place + right * point.x + up * point.y;
            let is_selected = selected.contains(&marked.selects);
            let color = if is_selected {
                palette::ACCENT
            } else {
                shape.color
            };
            for [from, to] in &shape.lines {
                asset.line(point(*from), point(*to), color);
            }
            let ahead = transform.affine().transform_vector3(Vec3::NEG_Z);
            if shape.has_direction
                && let Some(ahead) = ahead.try_normalize()
            {
                let ahead = ahead * size;
                asset.line(place + ahead, place + ahead * LONGEST_LINE, color);
            }
            if is_selected {
                for corner in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                    let corner = Vec2::from(corner) * SELECTED_FRAME;
                    let inward = -corner * 0.35;
                    asset.line(point(corner), point(corner + inward.with_x(0.0)), color);
                    asset.line(point(corner), point(corner + inward.with_y(0.0)), color);
                }
            }
        }
    }
}
