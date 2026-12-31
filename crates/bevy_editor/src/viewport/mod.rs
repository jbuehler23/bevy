//! The viewport of the scene pane, which shows the scene through a camera of the editor.
//!
//! See [`EditorViewportPlugin`].

pub(crate) mod bounds;
mod box_select;
mod camera;
pub(crate) mod drag;
mod gizmo;
mod light;
mod markers;
mod operations;
mod overlays;
mod snapping;
pub(crate) mod surfaces;
mod tools;

#[cfg(test)]
pub(crate) mod tests;

pub use camera::EditorViewportControls;
pub use markers::{EditorMarkerAppExt, MarkerShape};
pub use operations::{
    EditorGrid, FrameSelection, SetGridCell, SetGridDistance, ToggleGrid, NO_VIEWPORT,
};
pub use overlays::{EditorOverlayAppExt, EditorOverlays, ToggleOverlay, ToggleOverlays};
pub use snapping::{
    EditorSnapping, SetMoveStep, SetScaleStep, SetTurnStep, ToggleNormalAlignment, ToggleSnapping,
    ToggleSurfaceSnapping,
};
pub use tools::{
    EditorHandles, EditorPivot, EditorTool, MoveTool, RotateTool, ScaleTool, SelectTool, SetPivot,
    SetTransformSpace,
};

pub(crate) use camera::CameraDrag;
pub(crate) use drag::HandleDrag;
pub(crate) use light::LightLayer;
#[cfg(feature = "remote")]
pub(crate) use markers::ShowMarkers;
#[cfg(feature = "remote")]
pub(crate) use operations::grid_scale;
pub(crate) use snapping::snap_on_ground;

use alloc::{string::String, vec::Vec};
use core::mem;

use bevy_app::{App, Plugin, PostUpdate, PreUpdate, Update};
use bevy_asset::{Assets, Handle};
#[cfg(feature = "remote")]
use bevy_camera::Projection;
use bevy_camera::{
    visibility::{RenderLayers, Visibility},
    Camera, Camera2d, Camera3d, ClearColor, ClearColorConfig, ImageRenderTarget, RenderTarget,
};
use bevy_camera_controller::pan_orbit_camera::{
    prelude::{MinimalPanOrbitCameraPlugin, PanOrbitCamera},
    SyncCameraPosition,
};
use bevy_dev_tools::infinite_grid::InfiniteGridPlugin;
use bevy_ecs::{
    change_detection::{DetectChanges, DetectChangesMut},
    component::Component,
    entity::Entity,
    hierarchy::ChildOf,
    query::{Has, Or, With, Without},
    resource::Resource,
    schedule::{
        common_conditions::{any_with_component, resource_exists},
        IntoScheduleConfigs, SystemSet,
    },
    system::{Commands, Query, Res, ResMut, SystemParam},
    world::World,
};
use bevy_gizmos::transform_gizmo::{
    TransformGizmoDragSystems, TransformGizmoOverlayCamera, TransformGizmoPlugin,
    TransformGizmoState, TransformGizmoSystems,
};
use bevy_image::Image;
use bevy_input::InputSystems;
use bevy_inspector::{
    entity_tree::InspectorUi,
    overlay::{InspectorOverlay, InspectorPresentation, InspectorPresentations},
    pane_header::InspectorCenterBody,
    InspectorKeyboardSystems, InspectorMode, InspectorOutlineLayers, InspectorSource,
    InspectorSources,
};
use bevy_math::Vec3;
use bevy_operations::{
    keys::{
        ActiveOperationContexts, KeyBinding, KeyChord, OperationContextSystems,
        OperationKeymapAppExt,
    },
    run::OperationsAppExt,
};
use bevy_picking::{
    pointer::{PointerId, PointerInteraction, PointerLocation, PointerPressState},
    Pickable, PickingSystems,
};
use bevy_platform::collections::HashMap;
use bevy_render::{render_resource::TextureFormat, view::Msaa, RenderApp};
use bevy_scene::prelude::*;
use bevy_transform::{components::Transform, helper::TransformHelper, TransformSystems};
use bevy_ui::{
    px, widget::ViewportNode, Display, NeverDefaultUiCamera, Node, UiSystems, UiTargetCamera,
};
use bevy_ui_widgets::DockSystems;
use bevy_window::{PrimaryWindow, Window, WindowRef};

use crate::{
    scene::ShowHidden, EditorDocuments, EditorMenuAppExt, EditorMenuEntry, EditorPlugin,
    ScenePaneMenus,
};
use box_select::{draw_selection_box, BoxSelect};
use camera::{control_cameras, hide_pointer_from_app};
use drag::drag_selection;
use gizmo::{hide_gizmo_entities, keep_handles_from_picking, sync_gizmo, EditorGizmo};
use light::light_unlit_scene;
use markers::add_markers;
use operations::sync_grid;
use overlays::{add_overlays, fill_overlay_menus};
use snapping::{add_snapping, read_modifiers};
use tools::{add_tools, sync_tool_buttons, ToolChoice};

/// Shows the scene in the scene pane through a camera of the editor.
///
/// The viewport is there in the editor presentation, in
/// [`InspectorMode::Edit`], while the scene pane holds no tabs. The editor camera then draws the
/// scene to an image the size of the pane, and the app's own cameras on the primary window draw
/// nothing. They keep all their components, so the app sees no change, and draw again as soon as
/// the mode is [`InspectorMode::Preview`], the inspector is hidden or another presentation is
/// chosen. App cameras that draw to an image are left alone.
///
/// The editor camera starts where the app's 3D camera is and remembers where it was moved, for each
/// [`EditorDocument`](crate::EditorDocument) on its own. In an
/// app without a camera it starts beside the origin and looks at it. An app whose cameras are all
/// 2D has no viewport, and the pane shows what those cameras draw.
///
/// While an open scene of [`bevy_scene_document`] has no light, each editor camera carries one that no
/// other camera sees.
///
/// The camera moves with a [`PanOrbitCamera`] and the buttons in [`EditorViewportControls`]. A
/// click selects an entity for the inspector and a click on nothing clears the selection. A drag
/// selects everything in a box, but what it starts on only if most of it is in the box, so that it can
/// start on the ground. With Ctrl or Shift both add to the selection.
///
/// The handles of [`TransformGizmoPlugin`](bevy_gizmos::transform_gizmo::TransformGizmoPlugin) move
/// all selected entities, see [`EditorHandles`] and [`EditorSnapping`]. The pointer over a viewport is hidden from the app's `ButtonInput<MouseButton>` and accumulated mouse motion and
/// scroll.
///
/// Entities of an open scene that draw nothing, such as lights and cameras, have a shape in the
/// viewports that can be clicked, see [`EditorMarkerAppExt`]. They, the handles and the boxes around the
/// selected entities can be hidden, see [`EditorOverlays`].
///
/// [`FrameSelection`], [`ToggleGrid`], [`ToggleOverlays`] and [`ToggleSnapping`] are in the View menu
/// of the scene pane, and the tools are in its [`ScenePaneTools`](crate::ScenePaneTools). Their key
/// bindings are active in [`KEY_CONTEXT`](Self::KEY_CONTEXT), but not while a button that moves the
/// camera is held.
///
/// `DefaultPlugins` adds this plugin after [`EditorPlugin`]. Disable it to leave the viewport out,
/// and put [`editor_viewport`] in an inspector panel to add another one.
#[derive(Default)]
pub struct EditorViewportPlugin;

impl EditorViewportPlugin {
    /// The key binding context that is active while a viewport is shown.
    pub const KEY_CONTEXT: &'static str = "editor.viewport";
}

/// A node that shows the scene through its own editor camera while the inspector is in
/// [`InspectorMode::Edit`]. Spawn it with [`editor_viewport`].
#[derive(Component, Clone, Debug, Default, PartialEq, Eq)]
pub struct EditorViewport {
    /// The name the position of the camera is remembered under while the viewport is not shown.
    pub key: String,
}

/// The camera of an [`EditorViewport`]. It exists while the viewport is shown.
#[derive(Component, Clone, Debug)]
pub struct EditorViewportCamera {
    /// The entity with the [`EditorViewport`].
    pub viewport: Entity,
    key: String,
    document: Option<Entity>,
    placed_like: Option<Entity>,
    pub(crate) moved: bool,
}

/// The camera that draws the inspector's own UI while the app's cameras draw nothing.
#[derive(Component)]
struct EditorUiCamera;

/// The cameras that draw nothing now, such as those of the app while a viewport is shown.
#[derive(Resource, Default, Debug, PartialEq, Eq)]
struct PausedCameras(Vec<Entity>);

/// Where the cameras of the viewports were when they were last shown, by [`EditorViewport::key`] and
/// the active document.
#[derive(Resource, Default)]
struct EditorViews(HashMap<(String, Option<Entity>), (Transform, PanOrbitCamera)>);

impl EditorViews {
    fn keep(
        &mut self,
        camera: &EditorViewportCamera,
        transform: Transform,
        orbit: &PanOrbitCamera,
    ) {
        if camera.moved {
            let mut orbit = orbit.clone();
            orbit.current_motion = Default::default();
            let key = (camera.key.clone(), camera.document);
            self.0.insert(key, (transform, orbit));
        }
    }
}

/// Shows `document` from where the cameras of the viewports are, once it is the active one.
pub(crate) fn keep_view(world: &mut World, document: Entity) {
    let mut cameras = world.query::<(&EditorViewportCamera, &Transform, &PanOrbitCamera)>();
    let views = cameras
        .iter(world)
        .filter(|(camera, ..)| camera.document != Some(document))
        .map(|(camera, transform, orbit)| {
            let mut orbit = orbit.clone();
            orbit.current_motion = Default::default();
            ((camera.key.clone(), Some(document)), (*transform, orbit))
        })
        .collect::<Vec<_>>();
    if let Some(mut kept) = world.get_resource_mut::<EditorViews>() {
        kept.0.extend(views);
    }
}

/// The render layer of the grid, on top of the layers of the app's camera.
const GRID_LAYER: usize = 14;

/// The render layer of the boxes around the selected entities.
pub(crate) const OUTLINE_LAYER: usize = 13;

/// The first of the render layers for the lights that the cameras of the viewports carry.
const LIGHT_LAYERS: usize = 64;

/// The orders of the editor's cameras, after every camera of the app, so that images the app draws
/// are up to date in the viewport. The handles of the gizmo take the order after the scene.
pub(crate) const SCENE_ORDER: isize = isize::MAX - 2;
const UI_ORDER: isize = isize::MAX;

/// The systems that spawn and change what the viewports are made of.
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
struct ViewportSystems;

impl Plugin for EditorViewportPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<EditorPlugin>() {
            app.add_plugins(EditorPlugin);
        }
        app.world_mut()
            .get_resource_or_init::<InspectorPresentations>()
            .update(EditorPlugin::KEY, |editor| {
                editor.with_center_body(InspectorCenterBody::new(|| editor_viewport("scene")))
            });
        app.init_resource::<EditorViews>()
            .init_resource::<PausedCameras>()
            .init_resource::<EditorViewportControls>()
            .init_resource::<EditorGrid>()
            .register_type::<EditorGrid>()
            .init_resource::<EditorGizmo>()
            .init_resource::<HandleDrag>()
            .init_resource::<BoxSelect>()
            .register_operation::<FrameSelection>()
            .register_operation::<ToggleGrid>()
            .register_operation::<SetGridCell>()
            .register_operation::<SetGridDistance>()
            .add_key_binding(
                KeyBinding::of::<FrameSelection>(KeyChord::character('f'))
                    .in_context(Self::KEY_CONTEXT),
            )
            .add_key_binding(
                KeyBinding::of::<ToggleGrid>(KeyChord::character('g'))
                    .in_context(Self::KEY_CONTEXT),
            )
            .add_key_binding(
                KeyBinding::of::<SelectTool>(KeyChord::character('q'))
                    .in_context(Self::KEY_CONTEXT),
            )
            .add_key_binding(
                KeyBinding::of::<MoveTool>(KeyChord::character('w')).in_context(Self::KEY_CONTEXT),
            )
            .add_key_binding(
                KeyBinding::of::<RotateTool>(KeyChord::character('e'))
                    .in_context(Self::KEY_CONTEXT),
            )
            .add_key_binding(
                KeyBinding::of::<ScaleTool>(KeyChord::character('r')).in_context(Self::KEY_CONTEXT),
            )
            .add_scene_pane_menu_entry(
                ScenePaneMenus::VIEW,
                EditorMenuEntry::operation::<FrameSelection>(),
            )
            .add_scene_pane_menu_entry(
                ScenePaneMenus::VIEW,
                EditorMenuEntry::operation::<ToggleGrid>(),
            )
            .add_systems(
                PreUpdate,
                (
                    activate_key_context.in_set(OperationContextSystems),
                    read_modifiers
                        .after(InputSystems)
                        .before(InspectorKeyboardSystems),
                    (
                        (control_cameras, hide_pointer_from_app)
                            .run_if(any_with_component::<EditorViewportCamera>),
                        draw_selection_box,
                    )
                        .after(InputSystems)
                        .after(PickingSystems::Last)
                        .before(SyncCameraPosition),
                ),
            )
            .add_systems(
                Update,
                (fill_overlay_menus, sync_tool_buttons)
                    .chain()
                    .run_if(any_with_component::<ToolChoice>),
            )
            .add_systems(
                PostUpdate,
                (
                    (
                        sync_viewports,
                        sync_ui_camera,
                        pause_app_cameras,
                        sync_grid,
                        sync_outline_layers,
                        light_unlit_scene,
                        hide_gizmo_entities,
                        sync_gizmo,
                    )
                        .chain()
                        .in_set(ViewportSystems)
                        .after(DockSystems::Panels)
                        .before(UiSystems::Prepare)
                        .before(TransformGizmoSystems),
                    drag_selection
                        .run_if(resource_exists::<TransformGizmoState>)
                        .in_set(TransformGizmoSystems)
                        .after(TransformGizmoDragSystems)
                        .before(TransformSystems::Propagate),
                    keep_handles_from_picking.after(TransformGizmoSystems),
                ),
            );
        add_tools(app);
        add_snapping(app);
        add_overlays(app);
        add_markers(app);
        #[cfg(feature = "bevy_settings")]
        save_on_change::<EditorGrid>(app);
    }

    fn finish(&self, app: &mut App) {
        if !app.is_plugin_added::<TransformGizmoPlugin>() {
            TransformGizmoPlugin.build(app);
        }
        if !app.is_plugin_added::<MinimalPanOrbitCameraPlugin>() {
            MinimalPanOrbitCameraPlugin.build(app);
        }
        if !app.is_plugin_added::<InfiniteGridPlugin>() {
            InfiniteGridPlugin.build(app);
            InfiniteGridPlugin.finish(app);
        }
        if let Some(render_app) = app.get_sub_app_mut(RenderApp)
            && let Some(mut extract) = render_app.take_extract()
        {
            render_app.set_extract(move |main_world, render_world| {
                with_paused_cameras(main_world, |main_world| extract(main_world, render_world));
            });
        }
    }
}

/// Saves the settings of the editor when `R` changes.
#[cfg(feature = "bevy_settings")]
pub(crate) fn save_on_change<R: Resource>(app: &mut App) {
    app.add_systems(PostUpdate, |resource: Res<R>, mut commands: Commands| {
        if resource.is_changed() && !resource.is_added() {
            commands.queue(bevy_settings::SaveSettingsDeferred::default());
        }
    });
}

/// A viewport for the scene pane or for an inspector panel, which shows the scene through an
/// editor camera of its own.
///
/// `key` names the position its camera is remembered under. While the viewport shows nothing, as
/// in [`InspectorMode::Preview`] or in another presentation, the node is empty and lets the pointer
/// through. Clicking in one
/// of several viewports, or moving the pointer over it, moves the handles of the selection to it.
pub fn editor_viewport(key: &str) -> impl Scene {
    let viewport = EditorViewport { key: key.into() };
    bsn! {
        viewport
        Node {
            flex_grow: 1.0,
            min_width: px(0),
            min_height: px(0),
        }
        Pickable::IGNORE
    }
}

type AppCamera = (Without<InspectorUi>, Without<TransformGizmoOverlayCamera>);

/// The app's cameras that draw to the primary window.
#[derive(SystemParam)]
struct AppCameras<'w, 's> {
    cameras: Query<
        'w,
        's,
        (
            Entity,
            &'static Camera,
            &'static RenderTarget,
            Has<Camera3d>,
            Has<Camera2d>,
            Option<&'static RenderLayers>,
        ),
        AppCamera,
    >,
    primary_window: Query<'w, 's, Entity, With<PrimaryWindow>>,
}

impl AppCameras<'_, '_> {
    fn on_window(&self) -> impl Iterator<Item = (Entity, &Camera, bool, bool, &RenderTarget)> {
        self.cameras
            .iter()
            .filter(|(_, _, target, ..)| match target {
                RenderTarget::Window(WindowRef::Primary) => true,
                RenderTarget::Window(WindowRef::Entity(window)) => {
                    self.primary_window.contains(*window)
                }
                _ => false,
            })
            .map(|(entity, camera, target, is_3d, is_2d, _)| (entity, camera, is_3d, is_2d, target))
    }

    fn active_3d(&self) -> Option<Entity> {
        self.on_window()
            .filter(|(_, camera, is_3d, ..)| camera.is_active && *is_3d)
            .min_by_key(|(_, camera, ..)| camera.order)
            .map(|(entity, ..)| entity)
    }

    fn only_2d(&self) -> bool {
        self.active_3d().is_none()
            && self
                .on_window()
                .any(|(_, camera, _, is_2d, _)| camera.is_active && is_2d)
    }

    fn layers(&self, camera: Entity) -> RenderLayers {
        self.cameras
            .get(camera)
            .ok()
            .and_then(|(.., layers)| layers.cloned())
            .unwrap_or_default()
    }
}

#[derive(SystemParam)]
struct Shown<'w, 's> {
    presentation: Res<'w, InspectorPresentation>,
    mode: Res<'w, InspectorMode>,
    sources: Res<'w, InspectorSources>,
    visibilities: Query<'w, 's, &'static Visibility>,
    nodes: Query<'w, 's, &'static Node>,
    parents: Query<'w, 's, &'static ChildOf>,
}

impl Shown<'_, '_> {
    fn contains(&self, node: Entity) -> bool {
        *self.presentation == EditorPlugin::PRESENTATION
            && *self.mode == InspectorMode::Edit
            && self.sources.sources.contains(&InspectorSource::Local)
            && core::iter::once(node)
                .chain(self.parents.iter_ancestors(node))
                .all(|entity| {
                    self.visibilities.get(entity) != Ok(&Visibility::Hidden)
                        && self
                            .nodes
                            .get(entity)
                            .is_ok_and(|node| node.display != Display::None)
                })
    }
}

/// Spawns a camera for each viewport that is shown and despawns the cameras of the others.
fn sync_viewports(
    viewports: Query<(Entity, &EditorViewport)>,
    mut cameras: Query<
        (
            Entity,
            &mut EditorViewportCamera,
            &Transform,
            &mut PanOrbitCamera,
            &mut RenderTarget,
            &mut RenderLayers,
            &LightLayer,
        ),
        With<InspectorUi>,
    >,
    app_cameras: AppCameras,
    shown: Shown,
    transforms: TransformHelper<'_, '_>,
    windows: Query<&Window, With<PrimaryWindow>>,
    documents: Option<Res<EditorDocuments>>,
    overlays: Res<EditorOverlays>,
    mut views: ResMut<EditorViews>,
    mut images: ResMut<Assets<Image>>,
    mut commands: Commands,
) {
    let only_2d = app_cameras.only_2d();
    let is_shown = |viewport: Entity| !only_2d && shown.contains(viewport);
    let scale_factor = windows.single().map_or(1.0, Window::scale_factor);
    let app_camera = app_cameras.active_3d();
    let place = || {
        let transform = first_place(app_camera, &transforms);
        let ahead = (-transform.translation).dot(*transform.forward());
        let depth = if ahead > 0.5 { ahead } else { 5.0 };
        (transform, depth)
    };
    let layers = app_camera
        .map(|camera| app_cameras.layers(camera))
        .unwrap_or_default()
        .with(GRID_LAYER);
    let layers = match overlays.is_shown(EditorOverlays::OUTLINES) {
        true => layers.with(OUTLINE_LAYER),
        false => layers.without(OUTLINE_LAYER),
    };

    let document = documents.as_ref().and_then(|documents| documents.active());
    if let Some(documents) = documents.filter(DetectChanges::is_changed) {
        views.0.retain(|(_, document), _| {
            document.is_none_or(|document| documents.iter().any(|open| open == document))
        });
    }
    let view_of = |views: &EditorViews, key: &str| match views.0.get(&(key.into(), document)) {
        Some(view) => (view.clone(), true),
        None => {
            let (transform, depth) = place();
            let orbit = PanOrbitCamera::default().with_initial_anchor_depth(f64::from(depth));
            ((transform, orbit), false)
        }
    };

    let mut with_camera = Vec::new();
    let mut light_layers = Vec::new();
    for (entity, mut camera, transform, mut orbit, mut target, mut camera_layers, light_layer) in
        &mut cameras
    {
        if viewports.contains(camera.viewport) && is_shown(camera.viewport) {
            with_camera.push(camera.viewport);
            light_layers.push(light_layer.0);
            let is_placed = camera
                .placed_like
                .is_some_and(|camera| app_cameras.cameras.contains(camera));
            if camera.document != document {
                views.keep(&camera, *transform, &orbit);
                let ((transform, view), moved) = view_of(&views, &camera.key);
                commands
                    .entity(entity)
                    .insert(transform)
                    .remove::<CameraDrag>();
                *orbit = view;
                camera.document = document;
                camera.placed_like = app_camera;
                camera.moved = moved;
            } else if !camera.moved && !is_placed && app_camera.is_some() {
                let (place, depth) = place();
                commands.entity(entity).insert(place);
                orbit.last_anchor_depth = -f64::from(depth);
                camera.placed_like = app_camera;
            }
            camera_layers.set_if_neq(layers.clone().with(light_layer.0));
            let changed = matches!(
                &*target,
                RenderTarget::Image(image) if image.scale_factor != scale_factor
            );
            if changed && let RenderTarget::Image(image) = &mut *target {
                image.scale_factor = scale_factor;
            }
            continue;
        }
        views.keep(&camera, *transform, &orbit);
        commands.entity(entity).despawn();
        if let Ok(mut viewport) = commands.get_entity(camera.viewport) {
            viewport
                .remove::<(
                    ViewportNode,
                    PointerId,
                    PointerLocation,
                    PointerPressState,
                    PointerInteraction,
                )>()
                .insert(Pickable::IGNORE);
        }
    }

    for (viewport, EditorViewport { key }) in &viewports {
        if with_camera.contains(&viewport) || !is_shown(viewport) {
            continue;
        }
        let (view, moved) = view_of(&views, key);
        let mut free = LIGHT_LAYERS..;
        let light_layer = free.find(|layer| !light_layers.contains(layer)).unwrap();
        light_layers.push(light_layer);
        let image: Handle<Image> = images.add(Image::new_target_texture(
            1,
            1,
            TextureFormat::Bgra8UnormSrgb,
            None,
        ));
        let camera = commands
            .spawn((
                EditorViewportCamera {
                    viewport,
                    key: key.clone(),
                    document,
                    placed_like: app_camera,
                    moved,
                },
                LightLayer(light_layer),
                InspectorUi,
                Camera3d::default(),
                Camera {
                    order: SCENE_ORDER,
                    ..Default::default()
                },
                RenderTarget::Image(ImageRenderTarget {
                    handle: image,
                    scale_factor,
                }),
                layers.clone().with(light_layer),
                view,
            ))
            .id();
        commands
            .entity(viewport)
            .insert((ViewportNode::new(camera), Pickable::default()));
    }
}

/// How the first viewport shows the scene.
#[cfg(feature = "remote")]
#[derive(Clone, Debug)]
pub(crate) struct SceneView {
    pub(crate) transform: Transform,
    pub(crate) projection: Projection,
    /// The render layers of the scene, without those of the editor.
    pub(crate) layers: RenderLayers,
}

/// The view of the first viewport, or the one it would have if none is shown.
#[cfg(feature = "remote")]
pub(crate) fn scene_view(world: &mut World) -> SceneView {
    let view = world.run_system_cached(find_scene_view);
    view.expect("the parameters of the system are always valid")
}

#[cfg(feature = "remote")]
fn find_scene_view(
    cameras: Query<(&Transform, &Projection), With<EditorViewportCamera>>,
    app_cameras: AppCameras,
    transforms: TransformHelper<'_, '_>,
    documents: Option<Res<EditorDocuments>>,
    views: Option<Res<EditorViews>>,
) -> SceneView {
    let app_camera = app_cameras.active_3d();
    let layers = app_camera.map(|camera| app_cameras.layers(camera));
    let shown = cameras.iter().next();
    let document = documents.and_then(|documents| documents.active());
    let kept = || {
        let views = views.as_ref()?;
        let mut kept = views.0.iter().filter(|((_, of), _)| *of == document);
        kept.next().map(|(_, (transform, _))| *transform)
    };
    SceneView {
        transform: shown
            .map(|(transform, _)| *transform)
            .or_else(kept)
            .unwrap_or_else(|| first_place(app_camera, &transforms)),
        projection: shown.map_or_else(Projection::default, |(_, projection)| projection.clone()),
        layers: layers.unwrap_or_default(),
    }
}

/// Where a camera of the editor starts: at the camera of the app, or beside the origin.
fn first_place(app_camera: Option<Entity>, transforms: &TransformHelper<'_, '_>) -> Transform {
    app_camera
        .and_then(|camera| transforms.compute_global_transform(camera).ok())
        .map(|transform| {
            Transform::from_translation(transform.translation()).with_rotation(transform.rotation())
        })
        .unwrap_or_else(|| Transform::from_xyz(4.0, 3.0, 6.0).looking_at(Vec3::ZERO, Vec3::Y))
}

/// Shows the boxes around the selected entities only to cameras with their layer while the editor has
/// cameras.
fn sync_outline_layers(
    cameras: Query<(), With<LightLayer>>,
    outlines: Option<ResMut<InspectorOutlineLayers>>,
) {
    if let Some(mut outlines) = outlines {
        let layer = (!cameras.is_empty()).then(|| RenderLayers::layer(OUTLINE_LAYER));
        outlines.set_if_neq(InspectorOutlineLayers(layer));
    }
}

/// Keeps a camera of the editor drawing the inspector's UI while no camera of the app does.
fn sync_ui_camera(
    viewport_cameras: Query<(), With<EditorViewportCamera>>,
    app_cameras: AppCameras,
    presentation: Res<InspectorPresentation>,
    overlays: Query<&Visibility, With<InspectorOverlay>>,
    ui_cameras: Query<Entity, With<EditorUiCamera>>,
    roots: Query<
        (Entity, Option<&UiTargetCamera>),
        (With<InspectorUi>, With<Node>, Without<ChildOf>),
    >,
    mut commands: Commands,
) {
    let editor_shown = *presentation == EditorPlugin::PRESENTATION
        && overlays
            .iter()
            .any(|visibility| *visibility != Visibility::Hidden);
    let needed = !viewport_cameras.is_empty()
        || (editor_shown
            && !app_cameras
                .on_window()
                .any(|(_, camera, ..)| camera.is_active));
    let existing = ui_cameras.iter().next();
    if !needed {
        let Some(camera) = existing else {
            return;
        };
        for (root, target) in &roots {
            if target.is_some_and(|target| target.0 == camera) {
                commands.entity(root).remove::<UiTargetCamera>();
            }
        }
        commands.entity(camera).despawn();
        return;
    }
    let camera = existing.unwrap_or_else(|| {
        commands
            .spawn((
                EditorUiCamera,
                InspectorUi,
                NeverDefaultUiCamera,
                Camera2d,
                Camera {
                    order: UI_ORDER,
                    clear_color: ClearColorConfig::Custom(ClearColor::default().0),
                    ..Default::default()
                },
                RenderLayers::none(),
                Msaa::Off,
            ))
            .id()
    });
    for (root, target) in &roots {
        if target.is_none() {
            commands.entity(root).insert(UiTargetCamera(camera));
        }
    }
}

type ScenePaneCamera = Or<(
    With<EditorViewportCamera>,
    With<TransformGizmoOverlayCamera>,
)>;

fn pause_app_cameras(
    viewport_cameras: Query<(), With<EditorViewportCamera>>,
    pane_cameras: Query<Entity, ScenePaneCamera>,
    shows_hidden: Query<(), With<ShowHidden>>,
    app_cameras: AppCameras,
    mut paused: ResMut<PausedCameras>,
) {
    let mut cameras = if viewport_cameras.is_empty() {
        Vec::new()
    } else {
        app_cameras
            .on_window()
            .filter(|(_, camera, ..)| camera.is_active)
            .map(|(entity, ..)| entity)
            .collect()
    };
    if !shows_hidden.is_empty() {
        cameras.extend(&pane_cameras);
    }
    paused.set_if_neq(PausedCameras(cameras));
}

/// Runs `extract` with the [`PausedCameras`] inactive and makes them active again after it, so
/// that no system of the app ever sees the difference.
fn with_paused_cameras(main_world: &mut World, extract: impl FnOnce(&mut World)) {
    let mut paused = main_world
        .get_resource::<PausedCameras>()
        .map(|paused| paused.0.clone())
        .unwrap_or_default();
    paused.retain(|camera| {
        main_world
            .get_mut::<Camera>(*camera)
            .is_some_and(|mut camera| {
                mem::replace(&mut camera.bypass_change_detection().is_active, false)
            })
    });
    extract(main_world);
    for camera in paused {
        if let Some(mut camera) = main_world.get_mut::<Camera>(camera) {
            camera.bypass_change_detection().is_active = true;
        }
    }
}

fn activate_key_context(
    cameras: Query<(), With<EditorViewportCamera>>,
    dragged: Query<(), With<CameraDrag>>,
    mut contexts: ResMut<ActiveOperationContexts>,
) {
    let shown = !cameras.is_empty() && dragged.is_empty();
    if contexts.is_active(EditorViewportPlugin::KEY_CONTEXT) != shown {
        contexts.set(EditorViewportPlugin::KEY_CONTEXT, shown);
    }
}
