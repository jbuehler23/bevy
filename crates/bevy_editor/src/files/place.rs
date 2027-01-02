use alloc::{
    borrow::ToOwned,
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::any::TypeId;

use bevy_bsn::types::{BsnEntry, BsnScene};
use bevy_ecs::{entity::EntityHashSet, prelude::*, reflect::AppTypeRegistry};
use bevy_math::{Vec2, Vec3};
use bevy_mesh::{Mesh, Mesh3d};
use bevy_operations::prelude::*;
use bevy_reflect::{PartialReflect, ReflectPath};
use bevy_scene::convert_to_asset;
use bevy_scene_document::{
    add_scene_component, children_list, edit_scene_component, free_scene_name, has_scene_component,
    is_include_unknown, paste_scene_text, preview_of, rename_scene_entity, scene_parts,
    set_scene_field, AssetValue, SceneComponent, SceneNode, ScenePart, ScenePlace,
};
use bevy_transform::components::{GlobalTransform, Transform};

use super::{
    fields::plain_problem,
    includes::include_problem,
    listing::{is_asset, name_of},
    target_path, FileDrop, FileTypes, ProjectFiles, NO_FILE, OUTSIDE, PATH,
};
use crate::{
    cancel_with, keep_view,
    scene::{active_scene, hidden_scene_problem, reply_with, try_edit, NO_OPEN_SCENE},
    snap_on_ground,
    viewport::{
        drag::ParentAxes,
        surfaces::{turn_to, SurfacePoint, Surfaces},
    },
    EditorSnapping, EditorViewport, EditorViewportCamera,
};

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
        OperationParam::new::<Vec3>(
            "normal",
            "The direction in the world that its up axis is turned to, together with a point",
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
            let normal = args.get::<Vec3>("normal").copied();
            let place = match (transform, point, parent) {
                (Some(transform), ..) => Place::Local(transform),
                (None, Some(point), _) => Place::Point(SurfacePoint { point, normal }),
                (None, None, Some(_)) => Place::Origin,
                (None, None, None) => Place::Point(point_ahead(world).unwrap_or(SurfacePoint {
                    point: Vec3::ZERO,
                    normal: None,
                })),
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
    plain_problem(path)
}

/// Why the file at `path` cannot be placed in `scene`, or in a new scene if that is `None`.
pub(super) fn placing_problem(world: &World, path: &str, scene: Option<Entity>) -> Option<String> {
    let problem = hidden_scene_problem(world).or_else(|| type_problem(world, path, scene));
    problem.or_else(|| {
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
    /// At a point of the world, with its own rotation and scale, turned to the normal if there is one.
    /// While its file is not loaded these are not known, and it takes on those of the parent too.
    Point(SurfacePoint),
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
                let rotation = point.normal.map(|_| ROTATION);
                for field in rotation.into_iter().flatten() {
                    set_transform(world, entity, Some(field), |own| {
                        Ok(own.with_rotation(place.rotation))
                    })?;
                }
            }
            Place::Point(point) => set_transform(world, entity, None, |own| {
                transform_at(point, own, &parent_transform)
            })?,
            Place::Local(transform) => {
                for field in TRANSLATION.into_iter().chain(ROTATION).chain(SCALE) {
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
pub(crate) fn entity_name(path: &str, type_label: &str) -> String {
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
const ROTATION: [&str; 4] = ["rotation.x", "rotation.y", "rotation.z", "rotation.w"];
const SCALE: [&str; 3] = ["scale.x", "scale.y", "scale.z"];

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
/// scale of `own`. If the point has a normal, the up axis is turned to it.
pub(super) fn transform_at(
    place: SurfacePoint,
    own: Transform,
    parent: &GlobalTransform,
) -> Result<Transform, String> {
    let mut placed = own.with_translation(place.point);
    if let Some(normal) = place.normal {
        let turn = turn_to(own.rotation * Vec3::Y, normal);
        placed.rotation = (turn * own.rotation).normalize();
    }
    if *parent == GlobalTransform::IDENTITY {
        return Ok(placed);
    }
    let mut local = GlobalTransform::from(placed).reparented_to(parent);
    if let (Some(normal), Some(axes)) = (place.normal, ParentAxes::new(parent)) {
        axes.turn_up(&mut local, normal);
    }
    if local.is_finite() {
        Ok(local)
    } else {
        Err("The parent is scaled to nothing".to_owned())
    }
}

/// What the middle of the first viewport shows, on the grid if snapping is on.
fn point_ahead(world: &mut World) -> Option<SurfacePoint> {
    let mut cameras = world.query_filtered::<Entity, With<EditorViewportCamera>>();
    let camera = cameras.iter(world).next()?;
    let seen = point_in_view(world, camera, None, EntityHashSet::default())?;
    Some(SurfacePoint {
        point: snap_on_ground(world, seen.point, false),
        ..seen
    })
}

/// Moves an entity with a [`Transform`] to what the middle of the first viewport shows.
pub(crate) fn place_ahead(world: &mut World, entity: Entity) -> Result<(), String> {
    let transform = SceneComponent::Own(TypeId::of::<Transform>());
    if !has_scene_component(world, entity, &transform) {
        return Ok(());
    }
    let Some(place) = point_ahead(world) else {
        return Ok(());
    };
    let parent = world.get::<ChildOf>(entity).map(ChildOf::parent);
    let parent = parent.map_or_else(Default::default, |parent| {
        transform_in_preview(world, parent)
    });
    let points = mesh_points(world, entity);
    set_transform(world, entity, None, |own| {
        let turned = parent.affine() * own.compute_affine();
        let heights = points
            .iter()
            .map(|point| turned.transform_vector3(*point).y);
        let lowest = heights.reduce(f32::min).unwrap_or_default();
        let lift = (-lowest * ROUNDING).round() / ROUNDING;
        let place = SurfacePoint {
            point: place.point + Vec3::Y * lift,
            normal: None,
        };
        Ok(own.with_translation(transform_at(place, own, &parent)?.translation))
    })
}

/// The vertices of the mesh that is written in the scene for `entity`.
fn mesh_points(world: &World, entity: Entity) -> Vec<Vec3> {
    let parts = scene_parts(world, entity).into_iter();
    let mut meshes = parts.filter_map(|part| match part {
        ScenePart::Component(part) if part.component == TypeId::of::<Mesh3d>() => {
            let registry = world.resource::<AppTypeRegistry>().read();
            let value = "0".reflect_element(part.value()).ok()?;
            let value = value.try_downcast_ref::<AssetValue>()?.value();
            let value = value.reflect_clone().ok()?;
            let mesh = convert_to_asset(&registry, TypeId::of::<Mesh>(), value).ok()?;
            mesh.take::<Mesh>().ok()
        }
        _ => None,
    });
    let mesh = meshes.next();
    let points = mesh
        .as_ref()
        .and_then(|mesh| mesh.attribute(Mesh::ATTRIBUTE_POSITION)?.as_float3());
    points
        .into_iter()
        .flatten()
        .map(|point| Vec3::from_array(*point))
        .collect()
}

/// What is seen at `position` of a viewport, or in its middle, see [`Surfaces::seen`]. It has a normal
/// only if things are aligned to it.
pub(super) fn point_in_view(
    world: &mut World,
    camera: Entity,
    position: Option<Vec2>,
    ignored: EntityHashSet,
) -> Option<SurfacePoint> {
    let seen = world.run_system_cached_with(
        |In((camera, position, ignored)): In<(Entity, Option<Vec2>, EntityHashSet)>,
         mut surfaces: Surfaces| surfaces.seen(camera, position, &ignored),
        (camera, position, ignored),
    );
    let seen = seen.ok().flatten()?;
    let settings = world.get_resource::<EditorSnapping>();
    let is_aligned = settings.is_some_and(|settings| settings.align);
    Some(SurfacePoint {
        point: (seen.point * ROUNDING).round() / ROUNDING,
        normal: seen.normal.filter(|_| is_aligned),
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
