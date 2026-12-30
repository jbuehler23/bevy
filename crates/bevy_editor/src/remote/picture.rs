use alloc::{
    borrow::ToOwned,
    collections::{BTreeMap, BTreeSet},
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::{any::TypeId, time::Duration};
use std::{io::Cursor, time::Instant};

use base64::{prelude::BASE64_STANDARD, Engine};
use bevy_app::{App, Last};
use bevy_asset::{
    AssetServer, Assets, Handle, LoadState, RecursiveDependencyLoadState, ReflectHandle,
    UntypedAssetId,
};
use bevy_camera::{visibility::RenderLayers, Camera, Camera3d, ClearColorConfig, RenderTarget};
use bevy_dev_tools::infinite_grid::{InfiniteGrid, InfiniteGridSettings};
use bevy_ecs::{
    component::ComponentInfo,
    prelude::*,
    reflect::{AppTypeRegistry, ReflectComponent},
    schedule::common_conditions::any_with_component,
};
use bevy_gizmos::transform_gizmo::TransformGizmoOverlayCamera;
use bevy_image::Image;
use bevy_inspector::{entity_tree::InspectorUi, InspectorHidden};
use bevy_math::{UVec2, Vec3};
use bevy_operations::remote::{invalid_params, read_params, OPERATION_UNAVAILABLE};
use bevy_reflect::{PartialReflect, ReflectRef, TypeRegistry};
use bevy_remote::{BrpError, BrpResponder, BrpResult};
use bevy_render::{
    render_resource::TextureFormat,
    view::screenshot::{Screenshot, ScreenshotCaptured},
};
use bevy_scene_document::{included_scenes, preview_of};
use bevy_tasks::AsyncComputeTaskPool;
use bevy_transform::components::Transform;
use bevy_window::PrimaryWindow;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    pipelines::{count_pipelines, WaitingPipelines},
    scene::{active_scene, ShowHidden},
    viewport::{grid_scale, scene_view, LightLayer, ShowMarkers, OUTLINE_LAYER, SCENE_ORDER},
    EditorGrid, EditorSnapping,
};

const DEFAULT_SIZE: UVec2 = UVec2::new(1280, 720);
const LARGEST_SIDE: u32 = 4096;
const DEFAULT_WAIT: f32 = 10.0;
const LONGEST_WAIT: f32 = 60.0;

/// How many pictures can be taken at once.
const MOST_PICTURES: usize = 4;

/// For how many frames in a row nothing may be missing before a picture is taken. An asset that is
/// loaded reaches the renderer some frames later.
const SETTLED_FRAMES: u32 = 6;

/// After how many frames a picture is taken at the earliest, so that the files of the last change are
/// known.
const FIRST_FRAME: u32 = 3;

/// How long a drawn picture may take to come back from the renderer.
const CAPTURE_LIMIT: Duration = Duration::from_secs(10);

/// The first of the render layers for the lights and the grids of the pictures.
const PICTURE_LAYERS: usize = 128;

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct PictureParams {
    position: Option<Vec3>,
    target: Option<Vec3>,
    size: UVec2,
    handles: bool,
    grid: bool,
    /// Whether the boxes around the selected entities are shown.
    outlines: bool,
    /// Whether the entities that draw nothing have a shape.
    markers: bool,
    /// Whether what is hidden in the editor is left out. The scene is shown as it is written without
    /// this.
    leave_out_hidden: bool,
    /// The most seconds to wait for what is loading.
    wait: f32,
}

impl Default for PictureParams {
    fn default() -> Self {
        Self {
            position: None,
            target: None,
            size: DEFAULT_SIZE,
            handles: false,
            grid: false,
            outlines: false,
            markers: false,
            leave_out_hidden: false,
            wait: DEFAULT_WAIT,
        }
    }
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct WindowPictureParams {
    /// The most seconds to wait for what is loading.
    wait: f32,
}

impl Default for WindowPictureParams {
    fn default() -> Self {
        Self { wait: DEFAULT_WAIT }
    }
}

/// What a picture shows.
enum Subject {
    /// The image a camera draws the scene to, which was in the active tab when the picture was asked
    /// for.
    Scene(Option<Entity>, Handle<Image>),
    /// The main window with all that is in it.
    Window(Entity),
}

/// A picture that is being taken. That of a scene is on its camera.
#[derive(Component)]
pub(super) struct Picture {
    responder: Option<BrpResponder>,
    subject: Subject,
    slot: usize,
    until: Instant,
    frames: u32,
    settled: u32,
    missing: Missing,
    leaves_out_hidden: bool,
    /// The grid and the camera for the handles.
    parts: Vec<Entity>,
    capture: Option<(Entity, Instant)>,
}

impl Picture {
    fn new(responder: BrpResponder, subject: Subject, slot: usize, wait: f32) -> Self {
        Self {
            responder: Some(responder),
            subject,
            slot,
            until: Instant::now() + Duration::from_secs_f32(wait),
            frames: 0,
            settled: 0,
            missing: Missing::default(),
            leaves_out_hidden: true,
            parts: Vec::new(),
            capture: None,
        }
    }
}

/// The files that are not in a picture.
#[derive(Clone, Debug, Default)]
struct Missing {
    loading: BTreeSet<String>,
    failed: BTreeMap<String, String>,
}

pub(super) fn build(app: &mut App) {
    count_pipelines(app);
    app.add_systems(Last, take_pictures.run_if(any_with_component::<Picture>));
}

pub(super) fn start_picture(
    In((params, responder)): In<(Option<Value>, BrpResponder)>,
    world: &mut World,
) {
    if let Err((responder, error)) = spawn_picture(world, params, responder) {
        responder.respond(Err(error));
    }
}

fn spawn_picture(
    world: &mut World,
    params: Option<Value>,
    responder: BrpResponder,
) -> Result<(), (BrpResponder, BrpError)> {
    let checked = read_params(params).and_then(|params: PictureParams| {
        check_params(&params)?;
        let slot = free_slot(world)?;
        let view = scene_view(world);
        let transform = place(&params, view.transform)?;
        Ok((params, slot, view, transform))
    });
    let (params, slot, view, transform) = match checked {
        Ok(checked) => checked,
        Err(error) => return Err((responder, error)),
    };

    let scene = active_scene(world);
    let format = TextureFormat::Bgra8UnormSrgb;
    let image = Image::new_target_texture(params.size.x, params.size.y, format, None);
    let image = world.resource_mut::<Assets<Image>>().add(image);
    let light_layer = PICTURE_LAYERS + 2 * slot;
    let grid_layer = light_layer + 1;
    let order = SCENE_ORDER - 2 * (slot as isize + 1);
    let mut projection = view.projection;
    projection.update(params.size.x as f32, params.size.y as f32);
    let target = RenderTarget::Image(image.clone().into());

    let mut parts = Vec::new();
    if params.grid {
        let zoom = projection.get_clip_from_view().y_axis.y;
        let snapping = world.get_resource::<EditorSnapping>().cloned();
        let settings = world.get_resource::<EditorGrid>().copied();
        let settings = settings.unwrap_or_default();
        let camera = (zoom, transform.translation, params.size.y as f32);
        let grid = world.spawn((
            Name::new("Picture Grid"),
            InfiniteGrid,
            InfiniteGridSettings {
                scale: grid_scale(&settings, &snapping.unwrap_or_default(), Some(camera)),
                fadeout_distance: settings.distance(),
                ..Default::default()
            },
            InspectorUi,
            RenderLayers::none().with(grid_layer),
        ));
        parts.push(grid.id());
    }
    if params.handles {
        let mut overlays =
            world.query_filtered::<&RenderLayers, With<TransformGizmoOverlayCamera>>();
        let layers = overlays.iter(world).next().cloned();
        if let Some(layers) = layers {
            let overlay = world.spawn((
                Name::new("Picture Handles"),
                InspectorUi,
                Camera3d::default(),
                Camera {
                    order: order + 1,
                    clear_color: ClearColorConfig::None,
                    ..Default::default()
                },
                target.clone(),
                projection.clone(),
                layers,
                transform,
            ));
            parts.push(overlay.id());
        }
    }
    let mut layers = view.layers.with(light_layer).with(grid_layer);
    if params.outlines {
        layers = layers.with(OUTLINE_LAYER);
    }
    let subject = Subject::Scene(scene, image);
    let mut camera = world.spawn((
        Name::new("Picture Camera"),
        Picture {
            parts,
            leaves_out_hidden: params.leave_out_hidden,
            ..Picture::new(responder, subject, slot, params.wait)
        },
        InspectorUi,
        Camera3d::default(),
        Camera {
            order,
            ..Default::default()
        },
        target,
        projection,
        layers,
        LightLayer(light_layer),
        transform,
    ));
    if params.markers {
        camera.insert(ShowMarkers);
    }
    Ok(())
}

pub(super) fn start_window_picture(
    In((params, responder)): In<(Option<Value>, BrpResponder)>,
    world: &mut World,
) {
    let checked = read_params(params).and_then(|params: WindowPictureParams| {
        check_wait(params.wait)?;
        let slot = free_slot(world)?;
        let mut windows = world.query_filtered::<Entity, With<PrimaryWindow>>();
        let window = windows.single(world);
        let window = window.map_err(|_| unavailable("The editor has no window"))?;
        Ok((params, slot, window))
    });
    match checked {
        Ok((params, slot, window)) => {
            world.spawn((
                Name::new("Window Picture"),
                Picture::new(responder, Subject::Window(window), slot, params.wait),
                InspectorUi,
            ));
        }
        Err(error) => responder.respond(Err(error)),
    }
}

/// A number that no other picture that is being taken has.
fn free_slot(world: &mut World) -> BrpResult<usize> {
    if !world.contains_resource::<WaitingPipelines>() {
        return Err(unavailable(
            "This program has no renderer to take a picture",
        ));
    }
    let mut taken = world.query::<&Picture>();
    let taken = taken.iter(world).map(|picture| picture.slot);
    let taken = taken.collect::<Vec<_>>();
    let slot = (0..MOST_PICTURES).find(|slot| !taken.contains(slot));
    slot.ok_or_else(|| unavailable("Too many pictures are being taken already"))
}

fn check_params(params: &PictureParams) -> BrpResult<()> {
    let sides = 1..=LARGEST_SIDE;
    if !sides.contains(&params.size.x) || !sides.contains(&params.size.y) {
        return Err(invalid_params(format!(
            "`size` has to be a width and a height from 1 to {LARGEST_SIDE}"
        )));
    }
    check_wait(params.wait)
}

fn check_wait(wait: f32) -> BrpResult<()> {
    if !(0.0..=LONGEST_WAIT).contains(&wait) {
        return Err(invalid_params(format!(
            "`wait` has to be from 0 to {LONGEST_WAIT} seconds"
        )));
    }
    Ok(())
}

/// Where the camera of a picture is, if that of the viewport is at `view`.
fn place(params: &PictureParams, view: Transform) -> BrpResult<Transform> {
    let position = match (params.position, params.target) {
        (None, None) => return Ok(view),
        (Some(_), None) => {
            return Err(invalid_params("`position` needs a `target` to look at"));
        }
        (position, Some(_)) => position.unwrap_or(view.translation),
    };
    let ahead = params.target.unwrap_or_default() - position;
    let Some(direction) = ahead.try_normalize() else {
        return Err(invalid_params("`position` and `target` are the same point"));
    };
    let up = match direction.y.abs() > 0.999 {
        true => Vec3::NEG_Z,
        false => Vec3::Y,
    };
    Ok(Transform::from_translation(position).looking_to(direction, up))
}

fn take_pictures(world: &mut World) {
    let mut pictures = world.query_filtered::<Entity, With<Picture>>();
    let pictures = pictures.iter(world).collect::<Vec<_>>();
    let missing = find_missing(world);
    let scene = active_scene(world);
    let waiting = world.get_resource::<WaitingPipelines>();
    let waiting = waiting.map_or(0, WaitingPipelines::count);
    let now = Instant::now();
    let mut hidden = world.query_filtered::<(), With<InspectorHidden>>();
    let hides_any = hidden.iter(world).next().is_some();
    let shows_hidden = pictures
        .iter()
        .any(|picture| world.get::<ShowHidden>(*picture).is_some());
    for entity in pictures {
        let shows_hidden_itself = world.get::<ShowHidden>(entity).is_some();
        let mut picture = world.get_mut::<Picture>(entity).unwrap();
        let is_closed = picture
            .responder
            .as_ref()
            .is_none_or(BrpResponder::is_closed);
        if is_closed {
            remove_picture(world, entity);
            continue;
        }
        if let Some((_, since)) = picture.capture {
            if now - since > CAPTURE_LIMIT {
                let error =
                    "The renderer returned no picture. Is the window hidden or the screen off?";
                answer(world, entity, Err(unavailable(error)));
            }
            continue;
        }
        if matches!(picture.subject, Subject::Scene(shown, _) if shown != scene) {
            let error =
                "The scene was closed or another tab was selected before the picture was taken";
            answer(world, entity, Err(unavailable(error)));
            continue;
        }
        let is_settled = missing.loading.is_empty() && waiting == 0;
        picture.settled = if is_settled { picture.settled + 1 } else { 0 };
        picture.frames += 1;
        let is_late = picture.frames >= FIRST_FRAME && now >= picture.until;
        if picture.settled < SETTLED_FRAMES && !is_late {
            continue;
        }
        let is_scene = matches!(picture.subject, Subject::Scene(..));
        if is_scene && picture.leaves_out_hidden && shows_hidden {
            continue;
        }
        if !picture.leaves_out_hidden && hides_any && !shows_hidden_itself {
            picture.frames = 0;
            picture.settled = 0;
            world.entity_mut(entity).insert(ShowHidden);
            continue;
        }
        picture.missing = missing.clone();
        let screenshot = match &picture.subject {
            Subject::Scene(_, image) => Screenshot::image(image.clone()),
            Subject::Window(window) => Screenshot::window(*window),
        };
        let capture = world
            .spawn((screenshot, InspectorUi))
            .observe(
                move |captured: On<ScreenshotCaptured>, mut commands: Commands| {
                    let image = captured.image.clone();
                    commands.queue(move |world: &mut World| send_picture(world, entity, image));
                },
            )
            .id();
        let mut picture = world.get_mut::<Picture>(entity).unwrap();
        picture.capture = Some((capture, now));
    }
}

fn send_picture(world: &mut World, entity: Entity, image: Image) {
    let Some(mut picture) = world.get_mut::<Picture>(entity) else {
        return;
    };
    let Missing { loading, failed } = core::mem::take(&mut picture.missing);
    let size = image.size();
    let is_complete = picture.settled >= SETTLED_FRAMES && failed.is_empty();
    let responder = picture.responder.take();
    remove_picture(world, entity);
    let Some(responder) = responder else {
        return;
    };
    let encode = async move {
        let answer = encode(image).map(|png| {
            json!({
                "png": png,
                "width": size.x,
                "height": size.y,
                "complete": is_complete,
                "still_loading": loading,
                "failed": failed,
            })
        });
        responder.respond(answer.map_err(BrpError::internal));
    };
    AsyncComputeTaskPool::get().spawn(encode).detach();
}

fn encode(image: Image) -> Result<String, String> {
    let picture = image
        .try_into_dynamic()
        .map_err(|error| error.to_string())?;
    let mut png = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(picture.to_rgb8())
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    Ok(BASE64_STANDARD.encode(png.into_inner()))
}

fn answer(world: &mut World, entity: Entity, result: BrpResult) {
    let picture = world.get_mut::<Picture>(entity);
    if let Some(responder) = picture.and_then(|mut picture| picture.responder.take()) {
        responder.respond(result);
    }
    remove_picture(world, entity);
}

fn remove_picture(world: &mut World, entity: Entity) {
    let Some(mut picture) = world.get_mut::<Picture>(entity) else {
        return;
    };
    let mut parts = core::mem::take(&mut picture.parts);
    parts.extend(picture.capture.map(|(capture, _)| capture));
    parts.push(entity);
    for part in parts {
        if let Ok(part) = world.get_entity_mut(part) {
            part.despawn();
        }
    }
}

/// The files of the scene in the active tab that are not loaded.
fn find_missing(world: &World) -> Missing {
    let mut missing = Missing::default();
    let (Some(scene), Some(assets)) = (active_scene(world), world.get_resource::<AssetServer>())
    else {
        return missing;
    };
    let mut ids = BTreeSet::new();
    for path in included_scenes(world, scene) {
        ids.extend(assets.get_path_id(&path));
    }
    let registry = world.resource::<AppTypeRegistry>().read();
    let mut waiting = preview_of(world, scene).into_iter().collect::<Vec<_>>();
    while let Some(entity) = waiting.pop() {
        waiting.extend(world.get::<Children>(entity).into_iter().flatten());
        find_handles(world, entity, &registry, &mut ids);
    }
    for id in ids {
        let Some((own, _, all)) = assets.get_load_states(id) else {
            continue;
        };
        let path = assets.get_path(id);
        let path = path.map_or_else(|| id.to_string(), |path| path.to_string());
        match (own, all) {
            (LoadState::Failed(error), _) | (_, RecursiveDependencyLoadState::Failed(error)) => {
                missing.failed.insert(path, error.to_string());
            }
            (LoadState::Loading, _) | (_, RecursiveDependencyLoadState::Loading) => {
                missing.loading.insert(path);
            }
            _ => {}
        }
    }
    missing
}

fn find_handles(
    world: &World,
    entity: Entity,
    registry: &TypeRegistry,
    ids: &mut BTreeSet<UntypedAssetId>,
) {
    let Ok(entity) = world.get_entity(entity) else {
        return;
    };
    for component in entity.archetype().components() {
        let info = world.components().get_info(*component);
        let ty = info.and_then(ComponentInfo::type_id);
        let is_tree = ty == Some(TypeId::of::<Children>()) || ty == Some(TypeId::of::<ChildOf>());
        let registration = ty.filter(|_| !is_tree).and_then(|ty| registry.get(ty));
        let reflect = registration.and_then(|ty| ty.data::<ReflectComponent>());
        if let Some(value) = reflect.and_then(|reflect| reflect.reflect(entity)) {
            visit_handles(value.as_partial_reflect(), registry, ids);
        }
    }
}

fn visit_handles(
    value: &dyn PartialReflect,
    registry: &TypeRegistry,
    ids: &mut BTreeSet<UntypedAssetId>,
) {
    if let Some(value) = value.try_as_reflect()
        && let Some(handle) =
            registry.get_type_data::<ReflectHandle>(value.reflect_type_info().type_id())
    {
        let handle = handle.downcast_handle_untyped(value.as_any());
        ids.extend(handle.map(|handle| handle.id()));
        return;
    }
    let mut visit = |value: &dyn PartialReflect| visit_handles(value, registry, ids);
    match value.reflect_ref() {
        ReflectRef::Struct(fields) => fields.iter_fields().for_each(|(_, field)| visit(field)),
        ReflectRef::TupleStruct(fields) => fields.iter_fields().for_each(visit),
        ReflectRef::Tuple(fields) => fields.iter_fields().for_each(visit),
        ReflectRef::List(items) => items.iter().for_each(visit),
        ReflectRef::Array(items) => items.iter().for_each(visit),
        ReflectRef::Map(entries) => entries.iter().for_each(|(_, value)| visit(value)),
        ReflectRef::Enum(fields) => fields.iter_fields().for_each(|field| visit(field.value())),
        _ => {}
    }
}

fn unavailable(message: &str) -> BrpError {
    BrpError {
        code: OPERATION_UNAVAILABLE,
        message: message.to_owned(),
        data: None,
    }
}
