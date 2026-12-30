use alloc::{
    borrow::ToOwned,
    format,
    string::{String, ToString},
};
use core::any::TypeId;
use std::path::Component as PathPart;

use bevy_asset::AssetPath;
use bevy_bsn::types::{BsnEntry, BsnScene};
use bevy_camera::{visibility::RenderLayers, Camera};
use bevy_camera_controller::pan_orbit_camera::prelude::PanOrbitCamera;
use bevy_ecs::{entity::EntityHashSet, prelude::*};
use bevy_math::{Vec2, Vec3};
use bevy_operations::prelude::*;
use bevy_picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings};
use bevy_reflect::PartialReflect;
use bevy_scene_document::{
    add_scene_component, children_list, edit_scene_component, free_scene_name, has_scene_component,
    is_include_unknown, paste_scene_text, preview_of, rename_scene_entity, set_scene_field,
    SceneComponent, SceneNode, ScenePlace,
};
use bevy_transform::components::{GlobalTransform, Transform};

use super::{
    includes::include_problem,
    listing::{is_asset, name_of},
    target_path, FileDrop, FileTypes, ProjectFiles, NO_FILE, OUTSIDE, PATH,
};
use crate::{
    cancel_with, keep_view,
    scene::{active_scene, reply_with, try_edit, NO_OPEN_SCENE},
    snap_on_ground, EditorViewport, EditorViewportCamera,
};

/// How far from the camera a file can be placed on the grid.
const FARTHEST: f32 = 1000.0;
/// How many parts of a unit a point is rounded to.
const ROUNDING: f32 = 1000.0;

/// Opens a new scene in a tab and returns its root. A file that is placed while no scene is open goes
/// into that. Without this resource it cannot be placed then.
#[derive(Resource, Clone, Copy, Debug)]
pub struct StartScene(pub fn(&mut World) -> Option<Entity>);

/// Adds a file of the project to the open scene and selects the new entity, see
/// [`FileType::placed_as`](super::FileType::placed_as).
///
/// Without a parent and a transform it is placed in the middle of the viewport, on what is drawn there
/// or on the grid.
pub struct PlaceFile;

impl PlaceFile {
    /// The arguments that place the file at `path` in the folder of the project.
    pub fn args(path: impl Into<String>) -> OperationArgs {
        OperationArgs::new().with("path", path.into())
    }
}

impl Operation for PlaceFile {
    const ID: &'static str = "files.place";
    const LABEL: &'static str = "Place in Scene";
    const DESCRIPTION: &'static str = "Adds the selected file to the scene, in front of the camera";
    const PARAMETERS: &'static [OperationParam] = &[
        PATH,
        OperationParam::new::<Entity>(
            "parent",
            "The entity to add it to. The root of the scene if it is left out",
        )
        .optional(),
        OperationParam::new::<Transform>(
            "transform",
            "The transform relative to the parent. If it is left out, a file with a parent is placed \
             at its origin and one without in front of the camera",
        )
        .optional(),
        OperationParam::new::<Vec3>(
            "point",
            "The point of the world to place it at, in place of a transform",
        )
        .optional(),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(path) = target_path(world, args) else {
                return OperationOutcome::Canceled;
            };
            let parent = args.get::<Entity>("parent").copied();
            let transform = args.get::<Transform>("transform").copied();
            let point = args.get::<Vec3>("point").copied();
            let place = match (transform, point, parent) {
                (Some(transform), ..) => Place::Local(transform),
                (None, Some(point), _) => Place::Point(point),
                (None, None, Some(_)) => Place::Origin,
                (None, None, None) => Place::Point(point_ahead(world).unwrap_or_default()),
            };
            if let Some(problem) = placing_problem(world, &path, active_scene(world)) {
                world.resource_mut::<ProjectFiles>().refuse(&path, &problem);
                return cancel_with(world, problem);
            }
            let Some(parent) = parent.or_else(|| scene_or_new(world)) else {
                return OperationOutcome::Canceled;
            };
            let placed = place_file(world, &path, parent, place);
            let mut files = world.resource_mut::<ProjectFiles>();
            match placed {
                Ok(placed) => {
                    files.refusal = None;
                    reply_with(world, OperationOutcome::Finished, placed)
                }
                Err(problem) => {
                    files.refuse(&path, &problem);
                    cancel_with(world, problem)
                }
            }
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| cannot_place(world, args).is_none(),
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| cannot_place(world, args),
        ))
    }
}

fn cannot_place(world: &World, args: &OperationArgs) -> Option<String> {
    let Some(path) = target_path(world, args) else {
        return Some(NO_FILE.to_owned());
    };
    match args.get::<String>("path") {
        Some(path) => placing_problem(world, path, active_scene(world)),
        None => type_problem(world, &path, active_scene(world)),
    }
}

fn type_problem(world: &World, path: &str, scene: Option<Entity>) -> Option<String> {
    if !is_asset(path) {
        return Some(OUTSIDE.to_owned());
    }
    if scene.is_none() && !world.contains_resource::<StartScene>() {
        return Some(NO_OPEN_SCENE.to_owned());
    }
    let types = world.resource::<FileTypes>();
    if !types.of(path).is_some_and(|(_, ty)| ty.is_placeable()) {
        return Some("A file of this type cannot be placed in a scene".to_owned());
    }
    let is_plain = AssetPath::try_parse(path).is_ok_and(|parsed| {
        let mut parts = parsed.path().components();
        parsed.path().to_str() == Some(path)
            && parts.all(|part| matches!(part, PathPart::Normal(_)))
    });
    (!is_plain).then(|| format!("{path} is not a path that a scene can have"))
}

/// Why the file at `path` cannot be placed in `scene`, or in a new scene if that is `None`.
pub(super) fn placing_problem(world: &World, path: &str, scene: Option<Entity>) -> Option<String> {
    type_problem(world, path, scene).or_else(|| {
        let (_, ty) = world.resource::<FileTypes>().of(path)?;
        include_problem(world, &ty.entity_text(path)?, scene)
    })
}

/// Returns the open scene, or starts one that is seen from where the camera is.
pub(super) fn scene_or_new(world: &mut World) -> Option<Entity> {
    active_scene(world).or_else(|| {
        let start = world.get_resource::<StartScene>()?.0;
        let scene = start(world)?;
        keep_view(world, scene);
        Some(scene)
    })
}

/// Where a file is placed.
pub(super) enum Place {
    /// At a point of the world, with its own rotation and scale. While its file is not loaded these are
    /// not known, and it takes on those of the parent too.
    Point(Vec3),
    /// Relative to the parent.
    Local(Transform),
    /// Where the parent is.
    Origin,
}

/// Returns the new entity.
fn place_file(
    world: &mut World,
    path: &str,
    parent: Entity,
    place: Place,
) -> Result<Option<Entity>, String> {
    let (_, ty) = world
        .resource::<FileTypes>()
        .of(path)
        .ok_or("The type of the file is not known")?;
    let ty = ty.clone();
    let label = format!("Place {}", name_of(path));
    try_edit(world, parent, label, |world| {
        let parent_transform = transform_in_preview(world, parent);
        if let Some(drop) = ty.drop_handler() {
            let transform = match place {
                Place::Point(point) => {
                    Some(transform_at(point, Transform::IDENTITY, &parent_transform)?)
                }
                Place::Local(transform) => Some(transform),
                Place::Origin => None,
            };
            let drop_of = FileDrop {
                path: path.to_owned(),
                parent,
                transform,
            };
            return drop(world, &drop_of);
        }
        let text = ty.entity_text(path).ok_or("The type has no entity")?;
        let entity = add_entity(world, &text, path, ty.label(), parent)?;
        match place {
            Place::Point(point) if is_include_unknown(world, entity) => {
                let place = transform_at(point, Transform::IDENTITY, &parent_transform)?;
                for field in TRANSLATION {
                    set_transform(world, entity, Some(field), |own| {
                        Ok(own.with_translation(place.translation))
                    })?;
                }
            }
            Place::Point(point) => set_transform(world, entity, None, |own| {
                transform_at(point, own, &parent_transform)
            })?,
            Place::Local(transform) => {
                for field in TRANSLATION.into_iter().chain(ROTATION_AND_SCALE) {
                    set_transform(world, entity, Some(field), |_| Ok(transform))?;
                }
            }
            Place::Origin => {}
        }
        Ok(Some(entity))
    })
}

/// Adds the entity in `text` at the end of the children of `parent`. It gets a name and a
/// [`Transform`] if it has none.
fn add_entity(
    world: &mut World,
    text: &str,
    path: &str,
    type_label: &str,
    parent: Entity,
) -> Result<Entity, String> {
    let root = bevy_scene_document::scene_root(world, parent).ok_or(NO_OPEN_SCENE)?;
    let list = children_list(world, parent).ok_or(NO_OPEN_SCENE)?;
    let name = free_scene_name(world, root, &entity_name(path, type_label));
    let place = ScenePlace {
        parent,
        list,
        index: usize::MAX,
    };
    let entity = paste_scene_text(world, text, place).map_err(|error| error.to_string())?;
    let node = world.get::<SceneNode>(entity).ok_or(NO_OPEN_SCENE)?;
    let is_included = node
        .entries
        .iter()
        .any(|entry| matches!(entry.node, BsnEntry::CachedScene(BsnScene::Asset(_))));
    if node.name().is_none() {
        rename_scene_entity(world, entity, &name).map_err(|error| error.to_string())?;
    }
    let transform = SceneComponent::Own(TypeId::of::<Transform>());
    if !is_included && !has_scene_component(world, entity, &transform) {
        add_scene_component(world, entity, &transform).map_err(|error| error.to_string())?;
        let mut node = world.get_mut::<SceneNode>(entity).ok_or(NO_OPEN_SCENE)?;
        let is_list = |entry: &BsnEntry| matches!(entry, BsnEntry::RelatedSceneList { .. });
        let is_name = |entry: &BsnEntry| matches!(entry, BsnEntry::Name(_));
        let lists = node.entries.iter().position(|entry| is_list(&entry.node));
        let added = lists.unwrap_or(node.entries.len()).saturating_sub(1);
        let behind_name = node.entries.iter().position(|entry| is_name(&entry.node));
        let index = behind_name.map_or(0, |name| name + 1).min(added);
        let entry = node.entries.remove(added);
        node.entries.insert(index, entry);
    }
    Ok(entity)
}

/// A name for an entity made from that of a file.
fn entity_name(path: &str, type_label: &str) -> String {
    let file = name_of(path);
    let stem = file.split('.').find(|part| !part.is_empty());
    let valid = |letter: char| match letter {
        'a'..='z' | 'A'..='Z' | '0'..='9' => letter,
        _ => '_',
    };
    let mut name: String = stem.unwrap_or(file).chars().map(valid).collect();
    if !name.contains(|letter: char| letter != '_') {
        name = type_label.chars().map(valid).collect();
    }
    let is_reserved = matches!(name.as_str(), "" | "true" | "false");
    if is_reserved || name.starts_with(|letter: char| letter.is_ascii_digit()) {
        name.insert(0, '_');
    }
    name
}

const TRANSLATION: [&str; 3] = ["translation.x", "translation.y", "translation.z"];
const ROTATION_AND_SCALE: [&str; 7] = [
    "rotation.x",
    "rotation.y",
    "rotation.z",
    "rotation.w",
    "scale.x",
    "scale.y",
    "scale.z",
];

/// Changes the transform of an entity. `field` is also written if it stays the same while the scene that
/// the entity includes is not loaded.
fn set_transform(
    world: &mut World,
    entity: Entity,
    field: Option<&str>,
    change: impl FnOnce(Transform) -> Result<Transform, String>,
) -> Result<(), String> {
    let transform = SceneComponent::Own(TypeId::of::<Transform>());
    let mut changed = Ok(());
    let change = |value: &mut dyn PartialReflect| {
        if let Some(value) = value.try_downcast_mut::<Transform>() {
            match change(*value) {
                Ok(transform) => *value = transform,
                Err(error) => changed = Err(error),
            }
        }
    };
    match field {
        Some(field) => set_scene_field(world, entity, &transform, field, change),
        None => edit_scene_component(world, entity, &transform, change),
    }
    .map_err(|error| error.to_string())?;
    changed
}

/// Where the preview of `entity` is in the world.
pub(super) fn transform_in_preview(world: &World, entity: Entity) -> GlobalTransform {
    let preview = preview_of(world, entity);
    let transform = preview.and_then(|preview| world.get::<GlobalTransform>(preview));
    transform.copied().unwrap_or_default()
}

/// The transform below `parent` that puts something at a point of the world with the rotation and the
/// scale of `own`.
pub(super) fn transform_at(
    point: Vec3,
    own: Transform,
    parent: &GlobalTransform,
) -> Result<Transform, String> {
    let placed = own.with_translation(point);
    if *parent == GlobalTransform::IDENTITY {
        return Ok(placed);
    }
    let local = GlobalTransform::from(placed).reparented_to(parent);
    if local.is_finite() {
        Ok(local)
    } else {
        Err("The parent is scaled to nothing".to_owned())
    }
}

/// What the middle of the first viewport shows, on the grid if snapping is on.
fn point_ahead(world: &mut World) -> Option<Vec3> {
    let mut cameras = world.query_filtered::<Entity, With<EditorViewportCamera>>();
    let camera = cameras.iter(world).next()?;
    let point = point_in_view(world, camera, None, EntityHashSet::default())?;
    Some(snap_on_ground(world, point, false))
}

/// Moves an entity with a [`Transform`] to what the middle of the first viewport shows.
pub(crate) fn place_ahead(world: &mut World, entity: Entity) -> Result<(), String> {
    let transform = SceneComponent::Own(TypeId::of::<Transform>());
    if !has_scene_component(world, entity, &transform) {
        return Ok(());
    }
    let Some(point) = point_ahead(world) else {
        return Ok(());
    };
    let parent = world.get::<ChildOf>(entity).map(ChildOf::parent);
    let parent = parent.map_or_else(Default::default, |parent| {
        transform_in_preview(world, parent)
    });
    set_transform(world, entity, None, |own| {
        Ok(own.with_translation(transform_at(point, own, &parent)?.translation))
    })
}

/// The point that is seen at `position` of a viewport, or in its middle: on a drawn mesh, on the
/// ground, or else at the distance that the camera turns around. `ignored` meshes are looked through.
pub(super) fn point_in_view(
    world: &mut World,
    camera: Entity,
    position: Option<Vec2>,
    ignored: EntityHashSet,
) -> Option<Vec3> {
    let point = world.run_system_cached_with(cast_ray, (camera, position, ignored));
    let point = point.ok().flatten()?;
    Some((point * ROUNDING).round() / ROUNDING)
}

fn cast_ray(
    In((camera, position, ignored)): In<(Entity, Option<Vec2>, EntityHashSet)>,
    cameras: Query<(&Camera, &GlobalTransform, &RenderLayers, &PanOrbitCamera)>,
    layers: Query<&RenderLayers>,
    mut ray_cast: MeshRayCast,
) -> Option<Vec3> {
    let (camera, transform, camera_layers, orbit) = cameras.get(camera).ok()?;
    let position = match position {
        Some(position) => position,
        None => camera.logical_viewport_size()? / 2.0,
    };
    let ray = camera.viewport_to_world(transform, position).ok()?;
    let seen = |entity: Entity| {
        let layers = layers.get(entity);
        !ignored.contains(&entity)
            && camera_layers.intersects(layers.unwrap_or(&RenderLayers::default()))
    };
    let settings = MeshRayCastSettings::default().with_filter(&seen);
    if let Some((_, hit)) = ray_cast.cast_ray(ray, &settings).first() {
        return Some(hit.point);
    }
    let to_ground = -ray.origin.y / ray.direction.y;
    let distance = if to_ground > 0.0 && to_ground < FARTHEST {
        to_ground
    } else {
        let ahead = transform.forward().dot(*ray.direction).max(0.1);
        (orbit.last_anchor_depth.abs() as f32) / ahead
    };
    let point = ray.origin + ray.direction * distance;
    Some(if distance == to_ground {
        point.with_y(0.0)
    } else {
        point
    })
}

/// The camera of a viewport that is shown.
pub(super) fn camera_of(world: &mut World, viewport: Entity) -> Option<Entity> {
    world.get::<EditorViewport>(viewport)?;
    let mut cameras = world.query::<(Entity, &EditorViewportCamera)>();
    let mut cameras = cameras.iter(world);
    cameras
        .find(|(_, camera)| camera.viewport == viewport)
        .map(|(entity, _)| entity)
}

#[cfg(test)]
mod tests {
    use super::entity_name;

    #[test]
    fn names_from_files_are_valid() {
        for (file, name) in [
            ("a/rock.glb", "rock"),
            ("Old Oak (2).glb", "Old_Oak__2_"),
            ("2nd-floor.glb", "_2nd_floor"),
            ("arbre-\u{e9}t\u{e9}.glb", "arbre__t_"),
            ("\u{6728}.glb", "Model"),
            ("true.glb", "_true"),
            ("room.v2.bsn", "room"),
        ] {
            assert_eq!(entity_name(file, "Model"), name);
        }
    }
}
