//! Lets entities of a scene fall on what is below them.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::any::TypeId;

use bevy_app::App;
use bevy_asset::{AssetServer, Assets, LoadState, UntypedAssetId};
use bevy_camera::{
    primitives::Aabb,
    visibility::{InheritedVisibility, RenderLayers},
};
use bevy_ecs::{entity::EntityHashSet, prelude::*, system::SystemParam};
use bevy_input::keyboard::KeyCode;
use bevy_inspector::{entity_tree::ENTITY_CONTEXT_MENU, is_marked, InspectorLocked};
use bevy_math::{Quat, Vec3};
use bevy_mesh::{Mesh, Mesh2d, Mesh3d};
use bevy_operations::{
    keys::{KeyBinding, KeyChord, OperationKeymapAppExt},
    menu::OperationContextMenuAppExt,
    prelude::*,
};
use bevy_picking::mesh_picking::ray_cast::{RayCastBackfaces, SimplifiedMesh};
use bevy_scene_document::{edit_component, preview_of};
use bevy_transform::components::{GlobalTransform, Transform};
use bevy_world_serialization::{WorldAsset, WorldAssetRoot};

use super::{
    active_scene,
    footprint::{extent, positions, Footprint},
    notice::{clear_notice, notify},
    operations::{
        change_each, edit, label_of, label_of_all, selected_entities, targets, whole_selection,
        ENTITY, NO_OPEN_SCENE, WITH_SELECTION_PARAM,
    },
};
use crate::{
    cancel_with,
    viewport::{
        bounds::corners,
        drag::ParentAxes,
        surfaces::{turn_to, FLATTEST},
    },
    EditorMenuAppExt, EditorMenuEntry, EditorPlugin, EditorSceneAppExt, EditorSnapping,
    EditorViewportCamera, ScenePaneMenus,
};

/// How many parts of a unit the height is rounded to.
pub(super) const ROUNDING: f32 = 1000.0;

pub(super) fn add_drop_to_surface(app: &mut App) {
    app.register_operation::<DropToSurface>()
        .add_scene_edit_operation::<DropToSurface>()
        .add_key_binding(
            KeyBinding::of::<DropToSurface>(KeyChord::code(KeyCode::End))
                .in_context(EditorPlugin::KEY_CONTEXT),
        )
        .add_scene_pane_menu_entry(ScenePaneMenus::ENTITY, EditorMenuEntry::Separator)
        .add_scene_pane_menu_entry(
            ScenePaneMenus::ENTITY,
            EditorMenuEntry::operation::<DropToSurface>(),
        )
        .add_context_menu_entry(ENTITY_CONTEXT_MENU, EditorMenuEntry::Separator)
        .add_context_menu_entry(
            ENTITY_CONTEXT_MENU,
            EditorMenuEntry::operation::<DropToSurface>().with_args(whole_selection()),
        );
}

/// Moves each selected entity straight down until it touches what is drawn below it. The one that is
/// lowest falls first, so that others can land on it.
///
/// With [`EditorSnapping::align`] it is also turned to the normal of the surface.
pub struct DropToSurface;

impl Operation for DropToSurface {
    const ID: &'static str = "scene.entity.drop_to_surface";
    const LABEL: &'static str = "Drop to Surface";
    const DESCRIPTION: &'static str = "Lets the selected entities fall on what is below them";
    const PARAMETERS: &'static [OperationParam] = &[ENTITY, WITH_SELECTION_PARAM];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let entities = unlocked_targets(world, args);
            clear_notice(world);
            drop_all(world, entities)
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| {
                !unlocked_targets(world, args).is_empty()
            },
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| {
                let reason = match (active_scene(world), targets(world, args).is_empty()) {
                    (None, _) => NO_OPEN_SCENE,
                    (_, true) => "No entity of the scene is selected",
                    _ => "What is selected is locked",
                };
                Some(reason.to_string())
            },
        ))
    }
}

fn unlocked_targets(world: &World, args: &OperationArgs) -> Vec<Entity> {
    let mut entities = targets(world, args);
    entities.retain(|entity| !is_marked::<InspectorLocked>(world, *entity));
    entities
}

/// An entity that fell, where its preview was and where it is now.
struct Fallen {
    entity: Entity,
    preview: Entity,
    before: Transform,
    after: Transform,
}

fn drop_all(world: &mut World, entities: Vec<Entity>) -> OperationOutcome {
    let mut falling = Vec::new();
    let mut staying = Vec::new();
    for entity in entities {
        let Some(preview) = preview_of(world, entity) else {
            continue;
        };
        let bottom = world.run_system_cached_with(bottom_of, preview);
        match bottom.ok().flatten() {
            Some(bottom) => falling.push((entity, preview, bottom)),
            None => staying.push((entity, Obstacle::Loading)),
        }
    }
    falling.sort_by(|(.., left), (.., right)| left.total_cmp(right));
    let settings = world.get_resource::<EditorSnapping>();
    let align = settings.is_some_and(|settings| settings.align);

    let mut fallen = Vec::new();
    let mut has_landed = false;
    for (entity, preview, _) in falling {
        let landing = world.run_system_cached_with(find_landing, (preview, align));
        let after = match landing {
            Ok(Ok(after)) => after,
            Ok(Err(obstacle)) => {
                staying.push((entity, obstacle));
                continue;
            }
            Err(_) => continue,
        };
        has_landed = true;
        let Some(before) = world.get::<Transform>(preview).copied() else {
            continue;
        };
        if after != before {
            place_preview(world, preview, after);
            fallen.push(Fallen {
                entity,
                preview,
                before,
                after,
            });
        }
    }

    if !staying.is_empty() {
        let kinds = [
            Obstacle::NothingBelow,
            Obstacle::Loading,
            Obstacle::FlatParent,
        ];
        let problems = kinds.into_iter().filter_map(|kind| {
            let of_kind = staying.iter().filter(|(_, obstacle)| *obstacle == kind);
            let of_kind = of_kind.map(|(entity, _)| *entity).collect::<Vec<_>>();
            (!of_kind.is_empty()).then(|| kind.describe(world, &of_kind))
        });
        let problem = problems.collect::<Vec<_>>().join(". ");
        notify(world, problem.clone());
        if !has_landed {
            return cancel_with(world, problem);
        }
    }
    match fallen.is_empty() {
        true => OperationOutcome::Finished,
        false => write(world, fallen),
    }
}

fn write(world: &mut World, fallen: Vec<Fallen>) -> OperationOutcome {
    let entities = fallen.iter().map(|fallen| fallen.entity);
    let entities = entities.collect::<Vec<_>>();
    let label = format!("Drop {}", label_of_all(world, &entities));
    let places = fallen.iter().map(|fallen| (fallen.entity, fallen.after));
    let places = places.collect::<Vec<_>>();
    let mut refused = EntityHashSet::default();
    let outcome = edit(world, entities[0], label, |world| {
        change_each(world, places, |world, entity, place| {
            let written = edit_component(world, entity, TypeId::of::<Transform>(), |value| {
                if let Some(value) = value.downcast_mut::<Transform>() {
                    *value = place;
                }
            });
            written.map(|_| ()).map_err(|error| {
                refused.insert(entity);
                format!("{} was not moved: {error}", label_of(world, entity))
            })
        })?;
        Ok(selected_entities(world).collect::<Vec<_>>())
    });
    for fallen in fallen {
        let is_back = outcome != OperationOutcome::Finished || refused.contains(&fallen.entity);
        if is_back && let Some(mut place) = world.get_mut::<Transform>(fallen.preview) {
            *place = fallen.before;
        }
    }
    outcome
}

/// Moves a preview, and what is below it at once, so that the next entity can fall on it.
fn place_preview(world: &mut World, preview: Entity, place: Transform) {
    let parent = world.get::<ChildOf>(preview).map(ChildOf::parent);
    let parent = parent.and_then(|parent| world.get::<GlobalTransform>(parent));
    let parent = parent.copied().unwrap_or_default();
    if let Some(mut transform) = world.get_mut::<Transform>(preview) {
        *transform = place;
    }
    let mut open = Vec::from([(preview, parent)]);
    while let Some((entity, parent)) = open.pop() {
        let Some(transform) = world.get::<Transform>(entity) else {
            continue;
        };
        let place = parent.mul_transform(*transform);
        if let Some(mut global) = world.get_mut::<GlobalTransform>(entity) {
            global.set_if_neq(place);
        }
        let children = world.get::<Children>(entity).into_iter().flatten();
        open.extend(children.map(|child| (*child, place)));
    }
}

/// Why an entity stays where it is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Obstacle {
    NothingBelow,
    Loading,
    FlatParent,
}

impl Obstacle {
    fn describe(self, world: &World, entities: &[Entity]) -> String {
        let label = label_of_all(world, entities);
        let is = if entities.len() == 1 { "is" } else { "are" };
        match self {
            Self::NothingBelow => format!("Nothing is below {label}"),
            Self::Loading => format!("{label} {is} still loading"),
            Self::FlatParent => format!("{label} {is} below a parent with a scale of zero"),
        }
    }
}

/// The meshes that something is made of, and those it can fall on.
#[derive(SystemParam)]
struct Shapes<'w, 's> {
    children: Query<'w, 's, &'static Children>,
    places: Query<'w, 's, &'static GlobalTransform>,
    own: Query<
        'w,
        's,
        (
            Option<&'static Mesh3d>,
            Option<&'static Aabb>,
            &'static GlobalTransform,
        ),
        Or<(With<Mesh3d>, With<Aabb>)>,
    >,
    models: Query<'w, 's, &'static WorldAssetRoot>,
    drawn: Query<
        'w,
        's,
        (
            Entity,
            &'static InheritedVisibility,
            &'static Aabb,
            &'static GlobalTransform,
            Option<&'static RenderLayers>,
            AnyOf<(&'static SimplifiedMesh, &'static Mesh3d, &'static Mesh2d)>,
            Has<RayCastBackfaces>,
        ),
    >,
    cameras: Query<'w, 's, &'static RenderLayers, With<EditorViewportCamera>>,
    meshes: Res<'w, Assets<Mesh>>,
    worlds: Option<Res<'w, Assets<WorldAsset>>>,
    server: Option<Res<'w, AssetServer>>,
}

impl Shapes<'_, '_> {
    fn all(&self, entity: Entity) -> EntityHashSet {
        core::iter::once(entity)
            .chain(self.children.iter_descendants(entity))
            .collect()
    }

    fn is_loading(&self, all: &EntityHashSet) -> bool {
        let is_awaited = |id: UntypedAssetId| {
            let state = self.server.as_ref()?.get_load_state(id)?;
            Some(!matches!(state, LoadState::Failed(_)))
        };
        all.iter().any(|entity| {
            let mesh = self.own.get(*entity).ok().and_then(|(mesh, ..)| mesh);
            let mesh = mesh.filter(|mesh| !self.meshes.contains(&mesh.0));
            let model = self.models.get(*entity).ok().filter(|model| {
                let worlds = self.worlds.as_ref();
                worlds.is_some_and(|worlds| !worlds.contains(&model.0))
            });
            let mesh = mesh.map(|mesh| mesh.id().untyped());
            let missing = mesh.or_else(|| model.map(|model| model.id().untyped()));
            missing.and_then(is_awaited) == Some(true)
        })
    }

    /// The origin of `entity` if it draws nothing.
    fn points(&self, entity: Entity, all: &EntityHashSet) -> Vec<Vec3> {
        let mut points = Vec::new();
        for (mesh, aabb, transform) in all.iter().filter_map(|entity| self.own.get(*entity).ok()) {
            let mesh = mesh.and_then(|mesh| self.meshes.get(&mesh.0));
            match (mesh.and_then(positions), aabb) {
                (Some(positions), _) => points.extend(
                    positions
                        .iter()
                        .map(|position| transform.transform_point(Vec3::from(*position))),
                ),
                (None, Some(aabb)) => points.extend(corners(aabb, transform)),
                _ => {}
            }
        }
        points.retain(|point| point.is_finite());
        if points.is_empty() {
            points.extend(self.places.get(entity).map(GlobalTransform::translation));
        }
        points
    }

    /// The footprint of `points`, with what they are part of and what is above and below them.
    fn footprint(&self, points: &[Vec3], origin: Vec3, all: &EntityHashSet) -> Footprint {
        let mut footprint = Footprint::new(points, origin);
        for (mesh, aabb, transform) in all.iter().filter_map(|entity| self.own.get(*entity).ok()) {
            let mesh = mesh.and_then(|mesh| self.meshes.get(&mesh.0));
            footprint.add_own(mesh, aabb, transform);
        }
        let layers = self.cameras.iter().next().cloned().unwrap_or_default();
        for (entity, visibility, aabb, transform, own_layers, mesh, has_backfaces) in &self.drawn {
            if !visibility.get()
                || !footprint.is_over(aabb, transform)
                || !layers.intersects(own_layers.unwrap_or(&RenderLayers::default()))
                || all.contains(&entity)
            {
                continue;
            }
            let (simplified, mesh, flat) = mesh;
            let handle = simplified.map(|mesh| &mesh.0).or(mesh.map(|mesh| &mesh.0));
            let handle = handle.or(flat.map(|mesh| &mesh.0));
            if let Some(mesh) = handle.and_then(|mesh| self.meshes.get(mesh)) {
                footprint.add_surfaces(mesh, transform, has_backfaces || flat.is_some());
            }
        }
        footprint
    }
}

/// The lowest and the highest corner of what `entity` and everything below it draw.
pub(super) fn extent_of(world: &mut World, entity: Entity) -> Option<(Vec3, Vec3)> {
    let points_of = |In(entity): In<Entity>, shapes: Shapes| {
        let points = shapes.points(entity, &shapes.all(entity));
        (!points.is_empty()).then(|| extent(&points))
    };
    world
        .run_system_cached_with(points_of, entity)
        .ok()
        .flatten()
}

fn bottom_of(In(entity): In<Entity>, shapes: Shapes) -> Option<f32> {
    let all = shapes.all(entity);
    let is_loading = shapes.is_loading(&all);
    (!is_loading).then(|| extent(&shapes.points(entity, &all)).0.y)
}

/// Where a preview is after it fell on what is below it.
fn find_landing(
    In((entity, align)): In<(Entity, bool)>,
    transforms: Query<&Transform>,
    parents: Query<&ChildOf>,
    shapes: Shapes,
) -> Result<Transform, Obstacle> {
    const NOTHING: Obstacle = Obstacle::NothingBelow;
    let mut after = *transforms.get(entity).map_err(|_| NOTHING)?;
    let place = shapes.places.get(entity).map_err(|_| NOTHING)?;
    let parent = parents.get(entity).ok();
    let parent = parent.and_then(|parent| shapes.places.get(parent.parent()).ok());
    let parent = ParentAxes::new(parent.unwrap_or(&GlobalTransform::IDENTITY));
    let parent = parent.ok_or(Obstacle::FlatParent)?;

    let all = shapes.all(entity);
    let points = shapes.points(entity, &all);
    let origin = place.translation();
    let footprint = shapes.footprint(&points, origin, &all);
    let (mut by, surface) = footprint.landing(origin.y).ok_or(NOTHING)?;
    if align {
        let surface = footprint.under_origin(origin.y).unwrap_or(surface);
        let normal = surface.normal.filter(|normal| normal.y >= FLATTEST);
        let up = place.affine().transform_vector3(Vec3::Y);
        let turn = normal.map_or(Quat::IDENTITY, |normal| turn_to(up, normal));
        if let Some(normal) = normal
            && turn != Quat::IDENTITY
        {
            let turned = parent.turn(&mut after, turn);
            let heights = points
                .iter()
                .map(|point| (turned * (point - origin)).dot(normal));
            let lowest = heights.fold(f32::INFINITY, f32::min);
            by = ((surface.point - origin).dot(normal) - lowest) / normal.y;
        }
    }
    if by.abs() >= 0.5 / ROUNDING {
        let by = ((origin.y + by) * ROUNDING).round() / ROUNDING - origin.y;
        after.translation += parent.to_parent * (Vec3::Y * by);
    }
    Ok(after)
}
