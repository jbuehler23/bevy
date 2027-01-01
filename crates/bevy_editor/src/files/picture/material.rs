use alloc::{
    string::{String, ToString},
    vec::Vec,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

use bevy_asset::{io::AssetSourceId, AssetPath, AssetServer, Assets, Handle, LoadedUntypedAsset};
use bevy_ecs::prelude::*;
use bevy_mesh::{Mesh, Mesh3d, Meshable};
use bevy_shape::Sphere;
use bevy_transform::components::Transform;

use super::{FilePicture, PictureProgress, PictureStage};
use crate::{materials::give_material, FileTypes};

/// A material file with more bytes is not searched for the files it uses.
const LONGEST_TEXT: u64 = 1024 * 1024;

/// The material that is loaded for a stage.
#[derive(Component)]
struct LoadedMaterial(Handle<LoadedUntypedAsset>);

/// The picture of the built-in type for materials. It shows a sphere with the material, and changes with the
/// textures the material names.
pub fn material_picture() -> FilePicture {
    FilePicture::new(show_material).with_used_files(files_of_material)
}

fn show_material(world: &mut World, stage: &PictureStage) -> PictureProgress {
    let assets = world.resource::<AssetServer>().clone();
    let Some(LoadedMaterial(loaded)) = world.get(stage.root) else {
        let material = assets.load_builder().load_untyped(stage.path.to_string());
        let material = LoadedMaterial(material);
        world.entity_mut(stage.root).insert(material);
        return PictureProgress::Loading;
    };
    let loaded = loaded.id();
    if assets.load_state(loaded).is_failed() {
        return PictureProgress::Nothing;
    }
    let materials = world.get_resource::<Assets<LoadedUntypedAsset>>();
    let Some(material) = materials.and_then(|materials| materials.get(loaded)) else {
        return PictureProgress::Loading;
    };
    let material = material.handle.clone();
    let state = assets.recursive_dependency_load_state(&material);
    if !state.is_loaded() && !state.is_failed() {
        return PictureProgress::Loading;
    }
    let mesh = preview_sphere();
    let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
    let shown = world
        .spawn((Mesh3d(mesh), Transform::default(), ChildOf(stage.root)))
        .id();
    match give_material(world, shown, &material) {
        true => PictureProgress::Ready,
        false => PictureProgress::Nothing,
    }
}

/// A sphere on which a material can be judged, with tangents for its normal map.
pub(crate) fn preview_sphere() -> Mesh {
    let sphere = Sphere::new(0.5).mesh().uv(64, 32);
    let mut sphere = sphere.rotated_by(bevy_math::Quat::from_rotation_x(
        -core::f32::consts::FRAC_PI_2,
    ));
    let _ = sphere.generate_tangents();
    sphere
}

/// The files that the material at `path` in `folder` names, such as its textures.
fn files_of_material(folder: &Path, path: &str) -> Vec<PathBuf> {
    let file = folder.join(path);
    let is_short = fs::metadata(&file).is_ok_and(|file| file.len() <= LONGEST_TEXT);
    let text = is_short.then(|| fs::read_to_string(file).ok()).flatten();
    let text: String = text.unwrap_or_default();
    let types = FileTypes::default();
    let named = text.split('"').skip(1).step_by(2);
    let named = named.filter(|name| types.of(name).is_some());
    let named = named.filter_map(|name| AssetPath::try_parse(name).ok());
    named
        .filter(|used| *used.source() == AssetSourceId::Default)
        .map(|used| folder.join(used.path()))
        .flat_map(|file| {
            let mut settings = file.clone().into_os_string();
            settings.push(".meta");
            let settings = PathBuf::from(settings);
            [Some(file), settings.is_file().then_some(settings)]
        })
        .flatten()
        .collect()
}
