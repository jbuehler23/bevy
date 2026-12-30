use alloc::{borrow::ToOwned, format, string::String, vec::Vec};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

use bevy_asset::{io::AssetSourceId, AssetPath, AssetServer, Assets, Handle};
use bevy_camera::visibility::{DynamicSkinnedMeshBounds, Visibility};
use bevy_ecs::{
    archetype::{Archetype, ArchetypeEntity},
    entity::EntityHashMap,
    prelude::*,
    reflect::AppTypeRegistry,
};
use bevy_mesh::{
    morph::{MeshMorphWeights, MorphWeights},
    skinning::SkinnedMesh,
    Mesh3d,
};
use bevy_reflect::TypeRegistry;
use bevy_transform::components::Transform;
use bevy_world_serialization::{DynamicWorld, DynamicWorldBuilder, WorldAsset, WorldFilter};
use serde_json::Value;

use super::{FilePicture, PictureProgress, PictureStage};

/// A model with more entities gets no picture.
const MOST_ENTITIES: usize = 2000;
/// The most bytes that are read to find the files a model uses.
const LONGEST_JSON: u64 = 32 * 1024 * 1024;

/// The model that is loaded for a stage.
#[derive(Component)]
pub(super) struct LoadedModel(pub(super) Handle<WorldAsset>);

/// The picture of the built-in type for models. It shows the meshes of the first scene in the file
/// without playing animations, and changes with the buffers and textures that a glTF file uses.
pub fn model_picture() -> FilePicture {
    FilePicture::new(show_model).with_used_files(files_of_model)
}

fn show_model(world: &mut World, stage: &PictureStage) -> PictureProgress {
    let assets = world.resource::<AssetServer>().clone();
    let Some(LoadedModel(model)) = world.get(stage.root) else {
        let model = assets.load(format!("{}#Scene0", stage.path));
        world.entity_mut(stage.root).insert(LoadedModel(model));
        return PictureProgress::Loading;
    };
    let model = model.id();
    if assets.load_state(model).is_failed()
        || assets.recursive_dependency_load_state(model).is_failed()
    {
        return PictureProgress::Nothing;
    }
    if !assets.is_loaded_with_dependencies(model) {
        return PictureProgress::Loading;
    }
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let models = world.resource::<Assets<WorldAsset>>();
    let Some(meshes) = models.get(model).and_then(|model| meshes(model, &registry)) else {
        return PictureProgress::Nothing;
    };
    let mut entities = EntityHashMap::default();
    let written = meshes.write_to_world_with(world, &mut entities, &registry);
    for entity in entities.values() {
        let mut entity = world.entity_mut(*entity);
        if !entity.contains::<ChildOf>() {
            entity.insert(ChildOf(stage.root));
        }
    }
    match written {
        Ok(()) => PictureProgress::Ready,
        Err(_) => PictureProgress::Nothing,
    }
}

/// What `model` draws, without its lights, cameras, animations and everything else.
fn meshes(model: &WorldAsset, registry: &TypeRegistry) -> Option<DynamicWorld> {
    let world = &model.world;
    if world.entities().count_spawned() as usize > MOST_ENTITIES {
        return None;
    }
    let shown = WorldFilter::deny_all()
        .allow::<Transform>()
        .allow::<Visibility>()
        .allow::<ChildOf>()
        .allow::<Children>()
        .allow::<Mesh3d>()
        .allow::<SkinnedMesh>()
        .allow::<DynamicSkinnedMeshBounds>()
        .allow::<MorphWeights>()
        .allow::<MeshMorphWeights>();
    let shown = registry
        .iter()
        .filter(|ty| ty.type_info().type_path_table().module_path() == Some(MATERIALS))
        .fold(shown, |shown, ty| shown.allow_by_id(ty.type_id()));
    let entities = world.archetypes().iter().flat_map(Archetype::entities);
    let meshes = DynamicWorldBuilder::from_world(world, registry)
        .with_component_filter(shown)
        .extract_entities(entities.map(ArchetypeEntity::id))
        .build();
    Some(meshes)
}

/// The module of the component that gives a mesh a material of any type.
pub(super) const MATERIALS: &str = "bevy_pbr::mesh_material";

/// The buffers and textures that the glTF file at `path` in `folder` names.
pub(super) fn files_of_model(folder: &Path, path: &str) -> Vec<PathBuf> {
    let model = read_json(&folder.join(path)).unwrap_or_default();
    let path = AssetPath::from_path(Path::new(path));
    let parts = ["buffers", "images"]
        .into_iter()
        .filter_map(|key| model.get(key)?.as_array())
        .flatten();
    parts
        .filter_map(|part| part.get("uri")?.as_str())
        .filter(|uri| !uri.starts_with("data:"))
        .filter_map(|uri| path.resolve_embed_str(&decode(uri)).ok())
        .filter(|used| *used.source() == AssetSourceId::Default)
        .map(|used| folder.join(used.path()))
        .collect()
}

/// Reads a glTF file, or the part of a binary one that describes it.
fn read_json(file: &Path) -> Option<Value> {
    let is_binary = file
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("glb"));
    if !is_binary {
        let is_short = fs::metadata(file).ok()?.len() <= LONGEST_JSON;
        return is_short
            .then(|| serde_json::from_slice(&fs::read(file).ok()?).ok())
            .flatten();
    }
    let mut file = File::open(file).ok()?;
    let mut header = [0; 20];
    file.read_exact(&mut header).ok()?;
    let length = u32::from_le_bytes(*header[12..].first_chunk()?);
    if !header.starts_with(b"glTF") || u64::from(length) > LONGEST_JSON {
        return None;
    }
    let mut json = Vec::new();
    file.take(length.into()).read_to_end(&mut json).ok()?;
    serde_json::from_slice(&json).ok()
}

/// Replaces each `%` and the two digits behind it by the byte they stand for.
fn decode(uri: &str) -> String {
    let mut bytes = Vec::with_capacity(uri.len());
    let mut rest = uri.as_bytes();
    while let Some((&first, behind)) = rest.split_first() {
        let digits = behind
            .get(..2)
            .and_then(|digits| str::from_utf8(digits).ok());
        let byte = digits.and_then(|digits| u8::from_str_radix(digits, 16).ok());
        match byte.filter(|_| first == b'%') {
            Some(byte) => {
                bytes.push(byte);
                rest = &behind[2..];
            }
            None => {
                bytes.push(first);
                rest = behind;
            }
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| uri.to_owned())
}
