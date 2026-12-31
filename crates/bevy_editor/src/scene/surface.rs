//! Lets entities of a scene fall on what is below them.

use alloc::{format, string::ToString, vec::Vec};
use core::any::TypeId;

use bevy_app::App;
use bevy_asset::Assets;
use bevy_camera::{
    primitives::Aabb,
    visibility::{InheritedVisibility, RenderLayers},
};
use bevy_ecs::{entity::EntityHashSet, prelude::*, system::SystemParam};
use bevy_input::keyboard::KeyCode;
use bevy_inspector::{entity_tree::ENTITY_CONTEXT_MENU, is_marked, InspectorLocked};
use bevy_math::{Dir3, Quat, Vec2, Vec3, Vec3Swizzles};
use bevy_mesh::{Mesh, Mesh3d, VertexAttributeValues};
use bevy_operations::{
    keys::{KeyBinding, KeyChord, OperationKeymapAppExt},
    menu::OperationContextMenuAppExt,
    prelude::*,
};
use bevy_scene_document::{edit_component, preview_of};
use bevy_transform::components::{GlobalTransform, Transform};

use super::{
    active_scene,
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
        surfaces::{turn_to, SurfacePoint, Surfaces, FLATTEST},
    },
    EditorMenuAppExt, EditorMenuEntry, EditorPlugin, EditorSceneAppExt, EditorSnapping,
    EditorViewportCamera, ScenePaneMenus,
};

/// How far something can reach into the surface it falls on.
const TOLERANCE: f32 = 0.05;
/// How many points along each side of its footprint are looked at.
const SIDE: usize = 8;
/// How many parts of a unit the height is rounded to.
const ROUNDING: f32 = 1000.0;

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
    let mut falling = entities
        .iter()
        .filter_map(|entity| {
            let preview = preview_of(world, *entity)?;
            let bottom = world.run_system_cached_with(bottom_of, preview).ok()?;
            Some((*entity, preview, bottom))
        })
        .collect::<Vec<_>>();
    falling.sort_by(|(.., left), (.., right)| left.total_cmp(right));
    let settings = world.get_resource::<EditorSnapping>();
    let align = settings.is_some_and(|settings| settings.align);

    let mut landed = EntityHashSet::default();
    let mut fallen = Vec::new();
    for (entity, preview, _) in falling {
        let landing = world.run_system_cached_with(find_landing, (preview, align));
        let Some((by, turn)) = landing.ok().flatten() else {
            continue;
        };
        landed.insert(entity);
        let parent = world.get::<ChildOf>(preview).map(ChildOf::parent);
        let parent = parent.and_then(|parent| world.get::<GlobalTransform>(parent));
        let parent = parent.copied().unwrap_or_default();
        let Some(before) = world.get::<Transform>(preview).copied() else {
            continue;
        };
        let Some(axes) = ParentAxes::new(&parent) else {
            continue;
        };
        let mut after = before;
        after.translation += axes.to_parent * (Vec3::Y * by);
        axes.turn(&mut after, turn);
        if after != before {
            place_preview(world, preview, after, &parent);
            fallen.push(Fallen {
                entity,
                preview,
                before,
                after,
            });
        }
    }

    let stay = entities.iter().copied();
    let stay = stay.filter(|entity| !landed.contains(entity));
    let stay = stay.collect::<Vec<_>>();
    let problem =
        (!stay.is_empty()).then(|| format!("Nothing is below {}", label_of_all(world, &stay)));
    if let Some(problem) = &problem {
        notify(world, problem.clone());
    }
    match problem {
        Some(problem) if landed.is_empty() => return cancel_with(world, problem),
        _ if fallen.is_empty() => return OperationOutcome::Finished,
        _ => {}
    }
    write(world, fallen)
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
fn place_preview(world: &mut World, preview: Entity, place: Transform, parent: &GlobalTransform) {
    if let Some(mut transform) = world.get_mut::<Transform>(preview) {
        *transform = place;
    }
    let mut open = Vec::from([(preview, *parent)]);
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

/// The points that the meshes of an entity and those below it are made of.
#[derive(SystemParam)]
struct Shapes<'w, 's> {
    children: Query<'w, 's, &'static Children>,
    places: Query<'w, 's, &'static GlobalTransform>,
    drawn: Query<
        'w,
        's,
        (
            Option<&'static Mesh3d>,
            &'static Aabb,
            &'static GlobalTransform,
            &'static InheritedVisibility,
        ),
    >,
    meshes: Res<'w, Assets<Mesh>>,
}

impl Shapes<'_, '_> {
    fn all(&self, entity: Entity) -> EntityHashSet {
        core::iter::once(entity)
            .chain(self.children.iter_descendants(entity))
            .collect()
    }

    /// The origin of `entity` if nothing of it is drawn.
    fn points(&self, entity: Entity) -> Vec<Vec3> {
        let mut points = Vec::new();
        for entity in self.all(entity) {
            let Ok((mesh, aabb, transform, visibility)) = self.drawn.get(entity) else {
                continue;
            };
            if !visibility.get() {
                continue;
            }
            let mesh = mesh.and_then(|mesh| self.meshes.get(&mesh.0));
            let vertices = mesh.and_then(|mesh| mesh.attribute(Mesh::ATTRIBUTE_POSITION));
            match vertices {
                Some(VertexAttributeValues::Float32x3(vertices)) => points.extend(
                    vertices
                        .iter()
                        .map(|vertex| transform.transform_point(Vec3::from(*vertex))),
                ),
                _ => points.extend(corners(aabb, transform)),
            }
        }
        points.retain(|point| point.is_finite());
        if points.is_empty() {
            points.extend(self.places.get(entity).map(GlobalTransform::translation));
        }
        points
    }
}

fn extent(points: &[Vec3]) -> (Vec3, Vec3) {
    points
        .iter()
        .fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(min, max), point| {
            (min.min(*point), max.max(*point))
        })
}

fn bottom_of(In(entity): In<Entity>, shapes: Shapes) -> f32 {
    extent(&shapes.points(entity)).0.y
}

/// How far `entity` has to go up to lie on what is below it, and how it is turned then. The distance is
/// negative if it falls.
fn find_landing(
    In((entity, align)): In<(Entity, bool)>,
    shapes: Shapes,
    mut surfaces: Surfaces,
    cameras: Query<&RenderLayers, With<EditorViewportCamera>>,
) -> Option<(f32, Quat)> {
    let layers = cameras.iter().next().cloned().unwrap_or_default();
    let own = shapes.all(entity);
    let points = shapes.points(entity);
    let place = shapes.places.get(entity).ok()?;
    let origin = place.translation();
    let bottom = extent(&points).0.y;
    let under = |at: Vec2, surfaces: &mut Surfaces| {
        let from = Vec3::new(at.x, bottom - 1.0, at.y);
        let met = surfaces.along(from, Dir3::Y, &layers, |met| own.contains(&met));
        met.map(|met| met.point)
    };
    let below = |from: Vec3, surfaces: &mut Surfaces| {
        let from = from + Vec3::Y * TOLERANCE;
        surfaces.along(from, Dir3::NEG_Y, &layers, |met| !own.contains(&met))
    };

    let mut nearest = None::<(f32, SurfacePoint)>;
    for cell in footprint(&points) {
        let point = match cell {
            Cell::Lowest(point) => Some(point),
            Cell::Empty(at) => under(at, &mut surfaces),
        };
        let Some(point) = point else {
            continue;
        };
        if let Some(surface) = below(point, &mut surfaces) {
            let by = surface.point.y - point.y;
            if nearest.is_none_or(|(nearest, _)| by > nearest) {
                nearest = Some((by, surface));
            }
        }
    }
    let (by, surface) = nearest?;
    let round = |by: f32| match by.abs() < 0.5 / ROUNDING {
        true => 0.0,
        false => ((origin.y + by) * ROUNDING).round() / ROUNDING - origin.y,
    };
    if !align {
        return Some((round(by), Quat::IDENTITY));
    }

    let under_origin = under(origin.xz(), &mut surfaces);
    let under_origin = under_origin.and_then(|point| below(point, &mut surfaces));
    let surface = under_origin.unwrap_or(surface);
    let Some(normal) = surface.normal.filter(|normal| normal.y >= FLATTEST) else {
        return Some((round(by), Quat::IDENTITY));
    };
    let turn = turn_to(place.affine().transform_vector3(Vec3::Y), normal);
    if turn == Quat::IDENTITY {
        return Some((round(by), turn));
    }
    let heights = points
        .iter()
        .map(|point| (turn * (point - origin)).dot(normal));
    let lowest = heights.fold(f32::INFINITY, f32::min);
    let by = ((surface.point - origin).dot(normal) - lowest) / normal.y;
    Some((round(by), turn))
}

/// A part of the footprint of some points.
enum Cell {
    Lowest(Vec3),
    /// The middle of a part without points.
    Empty(Vec2),
}

fn footprint(points: &[Vec3]) -> impl Iterator<Item = Cell> {
    let (min, max) = extent(points);
    let size = (max - min).xz() / SIDE as f32;
    let index = |offset: f32, size: f32| match size > 0.0 {
        true => ((offset / size) as usize).min(SIDE - 1),
        false => 0,
    };
    let mut lowest = [None::<Vec3>; SIDE * SIDE];
    for point in points {
        let offset = (point - min).xz();
        let cell = &mut lowest[index(offset.x, size.x) + SIDE * index(offset.y, size.y)];
        if cell.is_none_or(|lowest| point.y < lowest.y) {
            *cell = Some(*point);
        }
    }
    let is_flat = size.min_element() <= 0.0;
    lowest
        .into_iter()
        .enumerate()
        .filter_map(move |(index, point)| match point {
            Some(point) => Some(Cell::Lowest(point)),
            None if is_flat => None,
            None => {
                let cell = Vec2::new((index % SIDE) as f32, (index / SIDE) as f32);
                Some(Cell::Empty(min.xz() + (cell + 0.5) * size))
            }
        })
}
