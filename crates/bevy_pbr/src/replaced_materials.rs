use crate::{MeshMaterial3d, StandardMaterial};
use bevy_app::{App, PostUpdate};
use bevy_asset::{AssetEvent, AssetEventSystems, AssetId, AssetServer, Assets, Handle};
use bevy_ecs::{entity::EntityHashSet, prelude::*};
use bevy_gltf::GltfMaterialName;
use bevy_platform::collections::{HashMap, HashSet};
use bevy_reflect::{std_traits::ReflectDefault, Reflect};
use bevy_world_serialization::{WorldAssetRoot, WorldInstanceReady};
use wgpu_types::Face;

/// Replaces materials of a placed glTF model, without a change to the file of the model or to its other copies.
///
/// This goes on the entity with the [`WorldAssetRoot`]. Meshes that are added to the model later keep their materials until
/// this component changes.
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default, Clone, Debug, PartialEq)]
pub struct ReplacedMaterials(pub Vec<ReplacedMaterial>);

/// A material of a model and what is used in place of it, see [`ReplacedMaterials`].
#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Default, Clone, Debug, PartialEq)]
pub struct ReplacedMaterial {
    /// The name of the material in the model. One without a name is called after its place in the file, as in `Material0`.
    /// Materials with the same name are replaced together.
    pub slot: String,
    /// The material that is used.
    pub material: Handle<StandardMaterial>,
}

/// The material that a mesh of a model has in the file, while [`ReplacedMaterials`] puts another one in its place.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Clone, Debug, PartialEq)]
pub struct ModelMaterial(pub Handle<StandardMaterial>);

/// The material that a mirrored mesh of a model has a copy of. Its faces point the other way, so the copy hides the other side.
#[derive(Component)]
struct MirroredMaterial(Handle<StandardMaterial>);

const MIRRORED: &str = " (inverted)";

/// The label in the model of the material that `mesh` has there.
fn material_label(mesh: EntityRef, asset_server: &AssetServer) -> Option<String> {
    let material = match mesh.get::<ModelMaterial>() {
        Some(original) => &original.0,
        None => &mesh.get::<MeshMaterial3d<StandardMaterial>>()?.0,
    };
    let path = asset_server.get_path(material.id())?;
    Some(path.label()?.strip_suffix("/std")?.to_owned())
}

/// Whether `mesh`, an entity of a model, is mirrored and has a [`mirrored_material`] in the model.
pub fn is_mirrored_mesh(mesh: EntityRef, asset_server: &AssetServer) -> bool {
    material_label(mesh, asset_server).is_some_and(|label| label.ends_with(MIRRORED))
}

/// A copy of `material` for meshes that are mirrored by their transform. It hides the other side of each face.
pub fn mirrored_material(material: &StandardMaterial) -> StandardMaterial {
    StandardMaterial {
        cull_mode: material.cull_mode.map(|side| match side {
            Face::Front => Face::Back,
            Face::Back => Face::Front,
        }),
        ..material.clone()
    }
}

/// The name that [`ReplacedMaterial::slot`] has for the material of `mesh`, an entity of a model. Returns `None` if the entity
/// has no material from a model.
pub fn material_slot(mesh: EntityRef, asset_server: &AssetServer) -> Option<String> {
    let label = material_label(mesh, asset_server)?;
    let label = label.strip_suffix(MIRRORED).unwrap_or(&label);
    let name = mesh.get::<GltfMaterialName>();
    Some(name.map_or_else(|| label.to_owned(), |name| name.0.clone()))
}

/// The meshes of the model that is placed on `root`, without those of models that are placed on its parts.
pub fn model_meshes(world: &World, root: Entity) -> Vec<Entity> {
    let mut meshes = Vec::new();
    let mut open = Vec::new();
    let children = |entity| world.get::<Children>(entity).into_iter().flatten().copied();
    open.extend(children(root));
    while let Some(entity) = open.pop() {
        if world.get::<WorldAssetRoot>(entity).is_some() {
            continue;
        }
        if world
            .get::<MeshMaterial3d<StandardMaterial>>(entity)
            .is_some()
        {
            meshes.push(entity);
        }
        open.extend(children(entity));
    }
    meshes
}

pub(crate) fn add_replaced_materials(app: &mut App) {
    app.register_type::<ReplacedMaterials>()
        .register_type::<ModelMaterial>()
        .add_observer(replace_in_new_model)
        .add_systems(
            PostUpdate,
            (
                replace_changed,
                update_mirrored_materials.after(AssetEventSystems),
            ),
        );
}

fn replace_in_new_model(
    ready: On<WorldInstanceReady>,
    models: Query<(), With<ReplacedMaterials>>,
    mut commands: Commands,
) {
    let model = ready.entity;
    if models.contains(model) {
        commands.queue(move |world: &mut World| replace_materials(world, model));
    }
}

fn replace_changed(
    changed: Query<Entity, Changed<ReplacedMaterials>>,
    mut removed: RemovedComponents<ReplacedMaterials>,
    mut commands: Commands,
) {
    let models = changed.iter().chain(removed.read());
    for model in models.collect::<EntityHashSet>() {
        commands.queue(move |world: &mut World| replace_materials(world, model));
    }
}

fn update_mirrored_materials(
    mut events: MessageReader<AssetEvent<StandardMaterial>>,
    meshes: Query<(&MirroredMaterial, &MeshMaterial3d<StandardMaterial>)>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let changed = events.read().filter_map(|event| match event {
        AssetEvent::Added { id } | AssetEvent::Modified { id } => Some(*id),
        _ => None,
    });
    let changed = changed.collect::<HashSet<_>>();
    if changed.is_empty() {
        return;
    }
    let meshes = meshes
        .iter()
        .filter(|(source, _)| changed.contains(&source.0.id()));
    let copies = meshes.map(|(source, copy)| (copy.0.id(), source.0.id()));
    for (copy, source) in copies.collect::<HashMap<_, _>>() {
        mirror(&mut materials, source, copy);
    }
}

fn mirror(
    materials: &mut Assets<StandardMaterial>,
    source: AssetId<StandardMaterial>,
    copy: AssetId<StandardMaterial>,
) {
    if let Some(material) = materials.get(source).map(mirrored_material) {
        let _ = materials.insert(copy, material);
    }
}

fn replace_materials(world: &mut World, model: Entity) {
    if world.get_entity(model).is_err() {
        return;
    }
    let replaced = world.get::<ReplacedMaterials>(model).cloned();
    let replaced = replaced.unwrap_or_default().0;
    let mut copies = HashMap::<AssetId<StandardMaterial>, Handle<StandardMaterial>>::default();
    for mesh in model_meshes(world, model) {
        let assets = world.resource::<AssetServer>();
        let slot = material_slot(world.entity(mesh), assets);
        let is_mirrored = is_mirrored_mesh(world.entity(mesh), assets);
        let wanted = slot.and_then(|slot| replaced.iter().find(|replaced| replaced.slot == slot));
        let material = wanted.map(|wanted| {
            if !is_mirrored {
                return wanted.material.clone();
            }
            let copy = copies.entry(wanted.material.id()).or_insert_with(|| {
                let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
                let copy = materials.reserve_handle();
                mirror(&mut materials, wanted.material.id(), copy.id());
                copy
            });
            copy.clone()
        });
        let mut mesh = world.entity_mut(mesh);
        let original = mesh.get::<ModelMaterial>().cloned();
        let Some(current) = mesh.get::<MeshMaterial3d<StandardMaterial>>().cloned() else {
            continue;
        };
        match (material, original) {
            (Some(material), original) => {
                if original.is_none() {
                    mesh.insert(ModelMaterial(current.0.clone()));
                }
                if let Some(wanted) = wanted.filter(|_| is_mirrored) {
                    mesh.insert(MirroredMaterial(wanted.material.clone()));
                }
                if current.0 != material {
                    mesh.insert(MeshMaterial3d(material));
                }
            }
            (None, Some(original)) => {
                mesh.remove::<(ModelMaterial, MirroredMaterial)>();
                mesh.insert(MeshMaterial3d(original.0));
            }
            (None, None) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_app::TaskPoolPlugin;
    use bevy_asset::{AssetApp, AssetPlugin, Assets};
    use bevy_world_serialization::WorldInstanceSpawner;

    fn test_app() -> App {
        let mut app = App::new();
        app.add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()))
            .init_asset::<StandardMaterial>();
        add_replaced_materials(&mut app);
        app
    }

    fn mesh(app: &mut App, model: Entity, label: &str, name: Option<&str>) -> Entity {
        let path = format!("chair.glb#{label}/std");
        let material = app.world().resource::<AssetServer>().load(path);
        let mut mesh = app
            .world_mut()
            .spawn((MeshMaterial3d::<StandardMaterial>(material), ChildOf(model)));
        if let Some(name) = name {
            mesh.insert(GltfMaterialName(name.to_owned()));
        }
        mesh.id()
    }

    fn material(app: &App, mesh: Entity) -> Handle<StandardMaterial> {
        let material = app.world().get::<MeshMaterial3d<StandardMaterial>>(mesh);
        material.unwrap().0.clone()
    }

    fn new_material(app: &mut App) -> Handle<StandardMaterial> {
        let mut materials = app.world_mut().resource_mut::<Assets<StandardMaterial>>();
        materials.add(StandardMaterial::default())
    }

    fn replaced(slot: &str, material: &Handle<StandardMaterial>) -> ReplacedMaterial {
        ReplacedMaterial {
            slot: slot.to_owned(),
            material: material.clone(),
        }
    }

    #[test]
    fn materials_are_replaced_by_name_or_by_place() {
        let mut app = test_app();
        let model = app.world_mut().spawn_empty().id();
        let cloth = mesh(&mut app, model, "Material0", Some("Cloth"));
        let mirrored = mesh(&mut app, model, "Material0 (inverted)", Some("Cloth"));
        let unnamed = mesh(&mut app, model, "Material1", None);
        let wood = mesh(&mut app, model, "Material2", Some("Wood"));
        let wood_material = material(&app, wood);
        let (red, blue) = (new_material(&mut app), new_material(&mut app));
        let wanted = vec![replaced("Cloth", &red), replaced("Material1", &blue)];
        app.world_mut()
            .entity_mut(model)
            .insert(ReplacedMaterials(wanted));
        app.update();
        assert_eq!(material(&app, cloth), red);
        assert_eq!(material(&app, unnamed), blue);
        assert_eq!(material(&app, wood), wood_material);

        let cull_mode = |app: &App| {
            let materials = app.world().resource::<Assets<StandardMaterial>>();
            materials.get(&material(app, mirrored)).unwrap().cull_mode
        };
        assert_eq!(cull_mode(&app), Some(Face::Front));
        let mut materials = app.world_mut().resource_mut::<Assets<StandardMaterial>>();
        materials.get_mut(&red).unwrap().cull_mode = None;
        app.update();
        app.update();
        assert_eq!(cull_mode(&app), None);
    }

    #[test]
    fn a_model_gets_its_own_materials_back() {
        let mut app = test_app();
        let model = app.world_mut().spawn_empty().id();
        let cloth = mesh(&mut app, model, "Material0", Some("Cloth"));
        let original = material(&app, cloth);
        let (red, blue) = (new_material(&mut app), new_material(&mut app));
        for other in [&red, &blue] {
            let wanted = ReplacedMaterials(vec![replaced("Cloth", other)]);
            app.world_mut().entity_mut(model).insert(wanted);
            app.update();
            assert_eq!(material(&app, cloth), *other);
        }
        app.world_mut()
            .entity_mut(model)
            .insert(ReplacedMaterials::default());
        app.update();
        assert_eq!(material(&app, cloth), original);
        assert!(app.world().get::<ModelMaterial>(cloth).is_none());

        let wanted = ReplacedMaterials(vec![replaced("Cloth", &red)]);
        app.world_mut().entity_mut(model).insert(wanted);
        app.update();
        app.world_mut()
            .entity_mut(model)
            .remove::<ReplacedMaterials>();
        app.update();
        assert_eq!(material(&app, cloth), original);
    }

    #[test]
    fn a_model_that_is_ready_later_gets_the_materials() {
        let mut app = test_app();
        let red = new_material(&mut app);
        let wanted = ReplacedMaterials(vec![replaced("Cloth", &red)]);
        let model = app.world_mut().spawn(wanted).id();
        app.update();
        let cloth = mesh(&mut app, model, "Material0", Some("Cloth"));
        app.world_mut().trigger(WorldInstanceReady {
            entity: model,
            instance_id: WorldInstanceSpawner::default().spawn(Handle::default()),
        });
        app.update();
        assert_eq!(material(&app, cloth), red);
    }

    #[test]
    fn a_model_on_a_part_of_another_one_is_left_alone() {
        let mut app = test_app();
        let model = app.world_mut().spawn_empty().id();
        let other = app
            .world_mut()
            .spawn((WorldAssetRoot::default(), ChildOf(model)))
            .id();
        let cloth = mesh(&mut app, other, "Material0", Some("Cloth"));
        let original = material(&app, cloth);
        let red = new_material(&mut app);
        app.world_mut()
            .entity_mut(model)
            .insert(ReplacedMaterials(vec![replaced("Cloth", &red)]));
        app.update();
        assert_eq!(material(&app, cloth), original);
    }
}
