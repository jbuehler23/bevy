use alloc::{
    borrow::ToOwned,
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::any::TypeId;

use bevy_asset::{
    meta::{AssetAction, AssetMeta, AssetMetaDyn},
    Asset, AssetLoader, AssetServer, Handle,
};
use bevy_ecs::prelude::*;
use bevy_inspector::{details_panel::FieldValue, open_palette_with, PaletteChoices};
use bevy_log::warn;
use bevy_operations::{palette::PaletteEntry, prelude::*};
use bevy_pbr::{
    is_mirrored_mesh, mirrored_material, MeshMaterial3d, ReplacedMaterial, ReplacedMaterials,
    ShaderMaterial, StandardMaterial,
};
use bevy_reflect::{PartialReflect, TypePath};
use bevy_scene::BsnAssetLoader;
use bevy_scene_document::{
    add_scene_component, edit_component, preview_of, remove_scene_component, SceneComponent,
    SceneEdit,
};

use super::{
    panel::{is_material_file, keep_file, slots_of, users_of, Edited, MaterialPanel},
    rows::{fields_at, write_fields},
    settings::new_material_text,
    slots::is_image,
    textures::{images_of_set, name_of_set, settle_images, texture_set},
    value::{held_materials, material_text, material_type, MATERIALS},
    MaterialFiles, MaterialsPlugin,
};
use crate::{
    cancel_with,
    files::{fill_symbol, folder_of, name_of},
    is_unattended, save_documents,
    scene::{
        component_of_key, details_groups, has_component, label_of, label_of_all, no_target,
        select_entities, target, try_edit, with_target, write, ENTITY,
    },
    show_panel, ProjectFiles,
};

const NO_FILES: &str = "Material files cannot be edited here";
/// The ending of the shaders that materials can have.
const WESL: &str = ".wesl";
const NO_MATERIAL: &str = "No material file is selected";

/// Shows the material file at `path` in the Material panel.
pub(crate) fn show_material_file(world: &mut World, path: &str) {
    if let Some(mut panel) = world.get_resource_mut::<MaterialPanel>() {
        panel.show_file(path.to_owned());
        show_panel(world, MaterialsPlugin::PANEL);
    }
}

pub(super) fn open_file(world: &mut World, path: &str) -> Result<Edited, String> {
    let files = world.get_resource::<MaterialFiles>().copied();
    let root = (files.ok_or(NO_FILES)?.open)(world, path)?;
    material_at(world, root).ok_or_else(|| format!("{path} holds no material"))
}

fn material_at(world: &World, entity: Entity) -> Option<Edited> {
    let groups = details_groups(world, entity).into_iter();
    let mut groups = groups.filter(|group| group.key.0.starts_with(MATERIALS));
    let component = groups.next()?.key.0.to_string();
    Some(Edited { entity, component })
}

fn create_file(world: &mut World, path: &str, text: &str) -> Result<String, String> {
    let files = world.get_resource::<MaterialFiles>().copied();
    let path = (files.ok_or(NO_FILES)?.create)(world, path, text)?;
    if let Some(mut files) = world.get_resource_mut::<ProjectFiles>() {
        files.select(Some(path.clone()));
    }
    Ok(path)
}

/// A path for a new file called `name` in the folder that Project Files shows.
fn path_in_folder(world: &World, name: &str) -> String {
    let files = world.get_resource::<ProjectFiles>();
    let folder = files.map_or("", ProjectFiles::shown_folder);
    match folder.is_empty() || folder.starts_with('/') {
        true => name.to_owned(),
        false => format!("{folder}/{name}"),
    }
}

/// `name` in the way files are called, in small letters with underscores.
fn file_name_of(name: &str) -> String {
    let mut is_small = false;
    let mut spaced = String::new();
    for letter in name.chars() {
        if is_small && letter.is_uppercase() {
            spaced.push(' ');
        }
        is_small = letter.is_lowercase();
        spaced.push(letter);
    }
    let words = spaced.split(|letter: char| !letter.is_alphanumeric());
    let words = words.filter(|word| !word.is_empty());
    let words = words.map(str::to_lowercase).collect::<Vec<_>>();
    match words.is_empty() {
        true => "material".into(),
        false => words.join("_"),
    }
}

/// Gives `entity` of a scene the material file at `path`.
pub(crate) fn use_file(world: &mut World, entities: &[Entity], path: &str) -> Result<(), String> {
    let Some(last) = entities.last().copied() else {
        return Ok(());
    };
    name_loader(world, path);
    let ty = material_type(world, path);
    let (key, asset_type) = match ty {
        Some(ty) => (ty.component, ty.asset_path),
        None => (
            MeshMaterial3d::<StandardMaterial>::type_path(),
            StandardMaterial::type_path(),
        ),
    };
    let label = format!("Set Material of {}", label_of_all(world, entities));
    let value = FieldValue::Asset {
        asset_type: asset_type.into(),
        path: Some(path.to_owned()),
        value: None,
    };
    try_edit(world, last, label, |world| {
        for entity in entities.iter().copied() {
            if let Some(old) = material_at(world, entity).filter(|old| old.component != key) {
                let old = component_of_key(world, &old.component)?;
                remove_scene_component(world, entity, &old).map_err(|error| error.to_string())?;
            }
            let component = component_of_key(world, key)?;
            if !has_component(world, entity, &component) {
                add_scene_component(world, entity, &component)
                    .map_err(|error| error.to_string())?;
            }
            if !write(world, entity, &component, "0", &value)? {
                return Err(format!("{path} does not fit the entity"));
            }
        }
        Ok(entities.to_vec())
    })
    .map(|_| ())
}

/// Names the loader of the material file at `path` in the file with its settings. A standard material needs no such file,
/// but one can be left from another material.
pub(crate) fn name_loader(world: &World, path: &str) {
    let Some(files) = world.get_resource::<ProjectFiles>() else {
        return;
    };
    let file = files.place(&format!("{path}.meta"));
    let named = match std::fs::read(&file) {
        Ok(bytes) => match AssetMeta::<BsnAssetLoader<ShaderMaterial>, ()>::deserialize(&bytes) {
            Ok(meta) => Some(meta.asset),
            Err(error) => {
                warn!("The settings of {path} cannot be read: {error}");
                return;
            }
        },
        Err(_) => None,
    };
    let ty = material_type(world, path).map(|ty| ty.asset);
    let (loader, text) = if ty == Some(TypeId::of::<ShaderMaterial>()) {
        loader_settings::<ShaderMaterial>()
    } else if ty == Some(TypeId::of::<StandardMaterial>()) && named.is_some() {
        loader_settings::<StandardMaterial>()
    } else {
        return;
    };
    match named {
        Some(AssetAction::Load { loader: named, .. }) if named == loader => return,
        Some(AssetAction::Load { loader: named, .. }) if named.contains("BsnAssetLoader<") => {}
        Some(_) => {
            warn!("{path} is not loaded as a material, since {path}.meta says something else");
            return;
        }
        None => {}
    }
    match std::fs::write(&file, text) {
        Ok(()) => {
            if let Some(assets) = world.get_resource::<AssetServer>() {
                assets.reload(path.to_owned());
            }
        }
        Err(error) => warn!("The settings of {path} cannot be written: {error}"),
    }
}

/// The name of the loader for files with an asset of the type `A`, and the settings that name it.
fn loader_settings<A: Asset>() -> (&'static str, Vec<u8>)
where
    BsnAssetLoader<A>: AssetLoader<Settings = ()> + TypePath,
{
    let loader = BsnAssetLoader::<A>::type_path();
    let meta = AssetMeta::<BsnAssetLoader<A>, ()>::new(AssetAction::Load {
        loader: loader.to_owned(),
        settings: (),
    });
    (loader, meta.serialize())
}

/// Uses the material file at `path` for the material `slot` of the model that `entity` shows, or the one of the
/// model again without a path.
fn replace_in_model(
    world: &mut World,
    entity: Entity,
    slot: &str,
    path: Option<&str>,
) -> Result<(), String> {
    let ty = path.and_then(|path| material_type(world, path));
    if ty.is_some_and(|ty| ty.asset != TypeId::of::<StandardMaterial>()) {
        return Err("A material with a shader cannot replace one of a model".into());
    }
    let component = SceneComponent::Own(TypeId::of::<ReplacedMaterials>());
    let material = path.map(|path| {
        let assets = world.resource::<AssetServer>();
        assets.load::<StandardMaterial>(path.to_owned())
    });
    let action = if path.is_some() { "Replace" } else { "Reset" };
    let label = format!("{action} {slot} of {}", label_of(world, entity));
    try_edit(world, entity, label, |world| {
        if !has_component(world, entity, &component) {
            if material.is_none() {
                return Ok([entity]);
            }
            add_scene_component(world, entity, &component).map_err(|error| error.to_string())?;
        }
        let mut is_empty = false;
        let mut is_known = false;
        edit_component(world, entity, component_type(), |value| {
            if let Some(ReplacedMaterials(replaced)) = value.as_any_mut().downcast_mut() {
                is_known = true;
                set_slot(replaced, slot, material);
                is_empty = replaced.is_empty();
            }
        })
        .map_err(|error| error.to_string())?;
        if !is_known {
            return Err("The replaced materials of the entity cannot be changed".into());
        }
        if is_empty {
            remove_scene_component(world, entity, &component).map_err(|error| error.to_string())?;
        }
        Ok([entity])
    })
    .map(|_| ())
}

fn component_type() -> TypeId {
    TypeId::of::<ReplacedMaterials>()
}

fn set_slot(
    replaced: &mut Vec<ReplacedMaterial>,
    slot: &str,
    material: Option<Handle<StandardMaterial>>,
) {
    let known = replaced.iter().position(|replaced| replaced.slot == slot);
    match (known, material) {
        (Some(known), Some(material)) => replaced[known].material = material,
        (Some(known), None) => {
            replaced.remove(known);
        }
        (None, Some(material)) => replaced.push(ReplacedMaterial {
            slot: slot.to_owned(),
            material,
        }),
        (None, None) => {}
    }
}

/// Sets the textures of the material at `place` to the images that belong to the one at `path`. Returns the
/// images without a place.
fn set_textures(world: &mut World, place: &Edited, path: &str) -> Result<Vec<String>, String> {
    let images = images_of_set(world, path);
    let entries = fields_at(world, place);
    let set = texture_set(&images, &entries);
    if set.fields.is_empty() {
        return Err(format!("The material has no texture that {path} fits"));
    }
    let label = format!("Set Textures of {}", label_of(world, place.entity));
    let is_image = |value: &FieldValue| matches!(value, FieldValue::Asset { .. });
    let fields = set.fields.iter().filter(|(_, value)| is_image(value));
    let images = fields.map(|(path, _)| path.clone()).collect::<Vec<_>>();
    write_fields(world, place, SceneEdit::new(label), set.fields)?;
    settle_images(world, &fields_at(world, place), &images);
    for image in &set.left_out {
        warn!("{image} was left out, since the material has no texture for it");
    }
    Ok(set.left_out)
}

/// Makes a new material file, and uses it for an entity if there is one in the arguments.
pub struct NewMaterial;

impl Operation for NewMaterial {
    const ID: &'static str = "material.new";
    const LABEL: &'static str = "New Material";
    const DESCRIPTION: &'static str =
        "Makes a material file in the folder that Project Files shows";
    const PARAMETERS: &'static [OperationParam] = &[
        OperationParam::new::<String>("path", "The path of the new file in the asset folder")
            .optional(),
        OperationParam::new::<Entity>("entity", "An entity of the scene that gets the material")
            .optional(),
        OperationParam::new::<String>(
            "textures",
            "The path of an image. It and those that belong to it by name become the textures",
        )
        .optional(),
        OperationParam::new::<String>(
            "shader",
            "The path of a `.wesl` file that works out the surface",
        )
        .optional(),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let entity = args.get::<Entity>("entity").copied();
            let shader = args.get::<String>("shader").cloned();
            let textures = args.get::<String>("textures").cloned();
            let path = match (args.get::<String>("path"), &textures, entity) {
                (Some(path), ..) => path.clone(),
                _ if let Some(shader) = &shader => {
                    let name = name_of(shader);
                    let name = name.strip_suffix(WESL).unwrap_or(name);
                    path_in_folder(world, name)
                }
                (None, Some(image), _) => name_of_set(image),
                (None, None, Some(entity)) => {
                    path_in_folder(world, &file_name_of(&label_of(world, entity)))
                }
                _ => path_in_folder(world, "material"),
            };
            match new_material(world, &path, entity, textures.as_deref(), shader.as_deref()) {
                Ok(path) => {
                    world
                        .get_resource_or_init::<OperationReply>()
                        .set_value(path);
                    OperationOutcome::Finished
                }
                Err(problem) => cancel_with(world, problem),
            }
        })
    }
}

fn new_material(
    world: &mut World,
    path: &str,
    entity: Option<Entity>,
    textures: Option<&str>,
    shader: Option<&str>,
) -> Result<String, String> {
    if let Some(shader) = shader.filter(|shader| !shader.ends_with(WESL)) {
        return Err(format!("{shader} is not a `{WESL}` file"));
    }
    if let Some(image) = textures.filter(|image| !is_image(world, image)) {
        return Err(format!("{image} is not an image"));
    }
    let text = match shader {
        Some(shader) => new_material_text(world, shader)?,
        None => "StandardMaterial\n".to_owned(),
    };
    let path = create_file(world, path, &text)?;
    name_loader(world, &path);
    if let Some(image) = textures {
        let place = open_file(world, &path)?;
        set_textures(world, &place, image)?;
        save_documents(world, [place.entity].into(), |_| {});
    }
    if let Some(entity) = entity {
        use_file(world, &[entity], &path)?;
    }
    show_material_file(world, &path);
    Ok(path)
}

/// Makes a material file of an image in Project Files and of those that belong to it.
pub struct NewMaterialFromTextures;

impl Operation for NewMaterialFromTextures {
    const ID: &'static str = "material.new_from_textures";
    const LABEL: &'static str = "New Material from Textures";
    const DESCRIPTION: &'static str =
        "Makes a material of this image and of those with the same name for other textures";
    const PARAMETERS: &'static [OperationParam] = &[FILE];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(image) = file_in(world, args) else {
                return cancel_with(world, "No image is selected");
            };
            let args = OperationArgs::new().with("textures", image);
            match world.run_operation_for_reply(NewMaterial::ID, args) {
                Ok((outcome, reply)) => {
                    world.insert_resource(reply);
                    outcome
                }
                Err(error) => cancel_with(world, error.to_string()),
            }
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| {
                file_in(world, args).is_some_and(|file| is_image(world, &file))
            },
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(|_: InRef<OperationArgs>| {
            Some("The file is not an image".to_string())
        }))
    }
}

/// Makes a material file of a shader in Project Files.
pub struct NewMaterialFromShader;

impl Operation for NewMaterialFromShader {
    const ID: &'static str = "material.new_from_shader";
    const LABEL: &'static str = "New Material from Shader";
    const DESCRIPTION: &'static str = "Makes a material whose surface this shader works out";
    const PARAMETERS: &'static [OperationParam] = &[FILE];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(shader) = file_in(world, args) else {
                return cancel_with(world, "No shader is selected");
            };
            let args = OperationArgs::new().with("shader", shader);
            match world.run_operation_for_reply(NewMaterial::ID, args) {
                Ok((outcome, reply)) => {
                    world.insert_resource(reply);
                    outcome
                }
                Err(error) => cancel_with(world, error.to_string()),
            }
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| {
                file_in(world, args).is_some_and(|file| file.ends_with(WESL))
            },
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(|_: InRef<OperationArgs>| {
            Some(format!("The file is not a `{WESL}` shader"))
        }))
    }
}

const FILE: OperationParam = OperationParam::new::<String>(
    "path",
    "The path of the file in the asset folder. The selected one if it is left out",
)
.optional();

fn file_in(world: &World, args: &OperationArgs) -> Option<String> {
    let path = args.get::<String>("path").cloned();
    path.or_else(|| {
        let files = world.get_resource::<ProjectFiles>()?;
        files.selected().map(ToOwned::to_owned)
    })
}

/// The material file in the argument `path`, or the selected one.
fn material_in(world: &World, args: &OperationArgs) -> Option<String> {
    file_in(world, args).filter(|path| is_material_file(world, path))
}

fn with_material() -> AvailabilitySystem {
    AvailabilitySystem::new(|InRef(args): InRef<OperationArgs>, world: &World| {
        material_in(world, args).is_some()
    })
}

fn no_material() -> ReasonSystem {
    ReasonSystem::new(|_: InRef<OperationArgs>| Some(NO_MATERIAL.to_string()))
}

/// Saves a material file.
pub struct SaveMaterial;

impl Operation for SaveMaterial {
    const ID: &'static str = "material.save";
    const LABEL: &'static str = "Save Material";
    const DESCRIPTION: &'static str = "Saves the material to its file";
    const PARAMETERS: &'static [OperationParam] = &[FILE];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(path) = material_in(world, args) else {
                return cancel_with(world, NO_MATERIAL);
            };
            match open_file(world, &path) {
                Ok(place) => match save_documents(world, [place.entity].into(), |_| {}) {
                    true => OperationOutcome::Finished,
                    false => OperationOutcome::Canceled,
                },
                Err(problem) => cancel_with(world, problem),
            }
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_material())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_material())
    }
}

/// Selects the entities of the open scene that use a material file.
pub struct SelectMaterialUsers;

impl Operation for SelectMaterialUsers {
    const ID: &'static str = "material.select_users";
    const LABEL: &'static str = "Select Objects with the Material";
    const DESCRIPTION: &'static str = "Selects every entity of the scene that uses the material";
    const PARAMETERS: &'static [OperationParam] = &[FILE];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(path) = material_in(world, args) else {
                return cancel_with(world, NO_MATERIAL);
            };
            let users = users_of(world, &path);
            if users.is_empty() {
                return cancel_with(world, "Nothing in the scene uses the material");
            }
            if !is_unattended(world) {
                select_entities(world, users.iter().copied());
                if world.contains_resource::<MaterialPanel>() {
                    keep_file(world, path);
                }
            }
            world
                .get_resource_or_init::<OperationReply>()
                .set_value(users);
            OperationOutcome::Finished
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_material())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_material())
    }
}

/// Sets the textures of a material to an image and those that belong to it.
pub struct SetMaterialTextures;

impl SetMaterialTextures {
    /// The arguments that use the image at `path`.
    pub fn args(path: impl Into<String>) -> OperationArgs {
        OperationArgs::new().with("path", path.into())
    }
}

impl Operation for SetMaterialTextures {
    const ID: &'static str = "material.set_textures";
    const LABEL: &'static str = "Set Textures";
    const DESCRIPTION: &'static str =
        "Sets each texture of a material to the image that is called after it, such as stone_normal.png";
    const PARAMETERS: &'static [OperationParam] = &[
        OperationParam::new::<String>("path", "The path of one of the images"),
        OperationParam::new::<String>("material", "The path of the material file").optional(),
        OperationParam::new::<Entity>(
            "entity",
            "The entity whose material is written in the scene, without a file",
        )
        .optional(),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let image = args.required::<String>("path");
            if !is_image(world, image) {
                return cancel_with(world, format!("{image} is not an image"));
            }
            let place = match args.get::<String>("material") {
                Some(path) => open_file(world, path),
                None => {
                    let entity = args.get::<Entity>("entity").copied();
                    let place = entity.and_then(|entity| material_at(world, entity));
                    place.ok_or_else(|| "There is no material to change".to_owned())
                }
            };
            match place.and_then(|place| set_textures(world, &place, image)) {
                Ok(left_out) => {
                    world
                        .get_resource_or_init::<OperationReply>()
                        .set_value(left_out);
                    OperationOutcome::Finished
                }
                Err(problem) => cancel_with(world, problem),
            }
        })
    }
}

/// Uses another material for one of a placed model, without a change to the file of the model.
pub struct SetModelMaterial;

impl SetModelMaterial {
    /// The arguments that replace the material `material` of the model of `entity`.
    pub fn args(entity: Entity, material: impl Into<String>) -> OperationArgs {
        let args = OperationArgs::new().with("entity", entity);
        args.with("material", material.into())
    }
}

impl Operation for SetModelMaterial {
    const ID: &'static str = "material.replace_in_model";
    const LABEL: &'static str = "Replace Material";
    const DESCRIPTION: &'static str = "Uses another material on this copy of the model";
    const PARAMETERS: &'static [OperationParam] = &[
        ENTITY,
        OperationParam::new::<String>("material", "The name of the material in the model"),
        OperationParam::new::<String>(
            "path",
            "The path of a material file. An empty text brings back the material of the model",
        )
        .optional(),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(entity) = target(world, args) else {
                return OperationOutcome::Canceled;
            };
            let slot = args.required::<String>("material");
            if !slots_of(world, entity)
                .iter()
                .any(|known| known.name == *slot)
            {
                return cancel_with(world, format!("The model has no material `{slot}`"));
            }
            let Some(path) = args.get::<String>("path") else {
                if is_unattended(world) {
                    return cancel_with(world, "The parameter `path` is missing");
                }
                open_choices(world, entity, slot);
                return OperationOutcome::Finished;
            };
            if !path.is_empty() && !is_material_file(world, path) {
                return cancel_with(world, format!("{path} is not a material file"));
            }
            let path = Some(&**path).filter(|path| !path.is_empty());
            match replace_in_model(world, entity, slot, path) {
                Ok(()) => OperationOutcome::Finished,
                Err(problem) => cancel_with(world, problem),
            }
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_target())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_target())
    }
}

fn open_choices(world: &mut World, entity: Entity, slot: &str) {
    let args = SetModelMaterial::args(entity, slot);
    let files = world.get_resource::<ProjectFiles>();
    let files = files.map_or_else(Vec::new, ProjectFiles::read_files);
    let files = files.into_iter().map(|file| file.path);
    let files = files.filter(|path| is_material_file(world, path));
    let files = files.map(|path| {
        PaletteEntry::of::<SetModelMaterial>(name_of(&path))
            .with_description(folder_of(&path))
            .with_tooltip(path.clone())
            .with_args(args.clone().with("path", path))
    });
    let model = PaletteEntry::of::<SetModelMaterial>("Use the Model's Material")
        .with_args(args.clone().with("path", String::new()))
        .with_description("Removes the replacement");
    let copy = PaletteEntry::of::<SaveMaterialAsFile>("Edit a Copy")
        .with_args(args.clone())
        .with_description("Makes a material file of it");
    let entries = files.chain([copy, model]).collect();
    let choices = PaletteChoices::new("Search for a material...", entries).with_pictures(
        |world, node, entry| {
            let path = entry
                .args
                .get::<String>("path")
                .filter(|path| !path.is_empty());
            if let Some(path) = path.cloned() {
                fill_symbol(world, node, &path);
            }
        },
    );
    open_palette_with(world, choices);
}

/// Writes the material of an entity to a new file, which the entity then uses.
pub struct SaveMaterialAsFile;

impl Operation for SaveMaterialAsFile {
    const ID: &'static str = "material.save_as_file";
    const LABEL: &'static str = "Edit a Copy of the Material";
    const DESCRIPTION: &'static str =
        "Writes the material to a new file that other objects can use, and uses it here";
    const PARAMETERS: &'static [OperationParam] = &[
        ENTITY,
        OperationParam::new::<String>(
            "material",
            "The name of a material of the model that the entity shows",
        )
        .optional(),
        OperationParam::new::<String>("path", "The path of the new file in the asset folder")
            .optional(),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(entity) = target(world, args) else {
                return OperationOutcome::Canceled;
            };
            let slot = args.get::<String>("material").map(String::as_str);
            let path = args.get::<String>("path").map(String::as_str);
            match save_as_file(world, entity, slot, path) {
                Ok(path) => {
                    world
                        .get_resource_or_init::<OperationReply>()
                        .set_value(path);
                    OperationOutcome::Finished
                }
                Err(problem) => cancel_with(world, problem),
            }
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_target())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_target())
    }
}

fn save_as_file(
    world: &mut World,
    entity: Entity,
    slot: Option<&str>,
    path: Option<&str>,
) -> Result<String, String> {
    let shown = match slot {
        Some(slot) => {
            let mut slots = slots_of(world, entity).into_iter();
            let slot = slots.find(|known| known.name == slot);
            slot.map(|slot| slot.mesh)
        }
        None => preview_of(world, entity),
    };
    let shown = shown.ok_or("The material is not loaded")?;
    let held = held_materials(world, shown).into_iter().next();
    let held = held.ok_or("The entity has no material")?;
    let material = held.get(world).ok_or("The material is not loaded")?;
    let assets = world.resource::<AssetServer>();
    let is_mirrored = slot.is_some() && is_mirrored_mesh(world.entity(shown), assets);
    let mirrored = material.try_downcast_ref::<StandardMaterial>();
    let mirrored = mirrored.filter(|_| is_mirrored).map(mirrored_material);
    let material = mirrored
        .as_ref()
        .map_or(material, |it| it as &dyn PartialReflect);
    let text = material_text(world, material)?;
    let path = match path {
        Some(path) => path.to_owned(),
        None => {
            let label = label_of(world, entity);
            let name = slot.map_or(label, ToOwned::to_owned);
            path_in_folder(world, &file_name_of(&name))
        }
    };
    let path = create_file(world, &path, &text)?;
    match slot {
        Some(slot) => replace_in_model(world, entity, slot, Some(&path))?,
        None => use_file(world, &[entity], &path)?,
    }
    if !is_unattended(world) {
        show_material_file(world, &path);
    }
    Ok(path)
}
