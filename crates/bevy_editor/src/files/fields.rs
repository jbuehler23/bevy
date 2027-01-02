//! The fields of the details panel that point to an asset.

use alloc::{
    borrow::ToOwned,
    format,
    string::{String, ToString},
    vec::Vec,
};
use std::path::Component as PathPart;

use bevy_asset::{AssetPath, AssetServer, ReflectHandle};
use bevy_ecs::{prelude::*, world::CommandQueue};
use bevy_feathers::{
    constants::{fonts, size},
    controls::FeathersButton,
    font_styles::InheritableFont,
    theme::{ThemeBorderColor, ThemeTextColor, ThemedText},
    tokens,
};
use bevy_image::Image;
use bevy_inspector::{
    details_panel::{AssetFieldWidget, FieldMark, FieldValue, InspectorAsset, InspectorField},
    open_palette_with,
    operation_tooltip::{described_tooltip, TooltipParts},
    InspectorSelection, PaletteChoices,
};
use bevy_log::warn;
use bevy_operations::{palette::PaletteEntry, prelude::*, ui::OperationUnavailableReason};
use bevy_pbr::{ShaderMaterial, StandardMaterial};
use bevy_picking::Pickable;
use bevy_reflect::{convert::ReflectConvert, prelude::ReflectDefault, TypePath};
use bevy_scene::prelude::*;
use bevy_scene_document::{reset_scene_field, scene_root, SceneTypes};
use bevy_tasks::futures::now_or_never;
use bevy_text::{FontSourceTemplate, FontWeight};
use bevy_ui::{px, AlignItems, BorderRadius, JustifyContent, Node, Overflow, PositionType, UiRect};
use bevy_ui_widgets::popover::PopoverSide;
use bevy_utils::prelude::ShortName;

use super::{
    listing::{folder_of, is_asset, name_of},
    panel::{symbol, text, LIST_SYMBOL, ONE_LINE},
    picture::PictureNode,
    FileType, FileTypes, ProjectFile, ProjectFiles, OUTSIDE,
};
use crate::{
    cancel_with, is_unattended,
    materials::{
        is_material_file, material_type, set_texture, settle_images, texture_at, use_file,
        MATERIALS,
    },
    scene::{
        change_each, changed_entities, component_name, component_of_key, details_groups, edit,
        has_component, hidden_scene_problem, label_of_all, no_target, readable_path, selected,
        type_path_of, with_target, write, ENTITY, WITH_SELECTION, WITH_SELECTION_PARAM,
    },
};

/// A node with the picture of a file outside of the panel.
#[derive(Component, Clone, Debug, Default)]
pub(super) struct FileSymbol;

/// The button of a field that points to an asset.
#[derive(Component, Clone, Debug, Default)]
pub(super) struct AssetFieldButton;

/// The entity of a scene whose field a node is for. Without it that is the selected entity.
#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct FieldOf(pub(crate) Entity);

/// A node that files can be dropped on.
#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct FileDropArea {
    /// Why the file at a path cannot be dropped on the node.
    pub(crate) problem: fn(&World, Entity, &str) -> Option<String>,
    /// Takes the file at a path, or returns why it does not.
    pub(crate) drop: fn(&mut World, Entity, &str) -> Result<(), String>,
}

pub(super) fn widget() -> AssetFieldWidget {
    AssetFieldWidget::new(fill_field)
}

/// The part of a path before the label.
fn file_of(path: &str) -> &str {
    path.split_once('#').map_or(path, |(file, _)| file)
}

/// Shows the picture and the name of the asset in the button of the field `node`.
pub(crate) fn fill_field(world: &mut World, node: Entity) {
    let (Some(asset), Some(field)) = (
        world.get::<InspectorAsset>(node).cloned(),
        world.get::<InspectorField>(node),
    ) else {
        return;
    };
    let args = field_args(world, node, field);
    let children = world.get::<Children>(node).into_iter().flatten().copied();
    let mut buttons = children.filter(|child| world.get::<AssetFieldButton>(*child).is_some());
    let known = buttons.next();
    let button = known.or_else(|| match world.spawn_scene(field_button(node, args)) {
        Ok(mut button) => Some(button.insert(ChildOf(node)).id()),
        Err(error) => {
            warn!("The field of an asset cannot be shown: {error}");
            None
        }
    });
    let Some(button) = button else {
        return;
    };
    world.entity_mut(button).despawn_children();

    let types = world.resource::<FileTypes>();
    let path = asset.path.as_deref().filter(|_| !asset.mixed);
    let none = if asset.mixed { "Mixed" } else { "None" };
    let name = path.map_or(none.to_owned(), |path| {
        let file = file_of(path);
        let is_usual = types.asset_path(file, &asset.asset_type).as_deref() == Some(path);
        let label = &path[file.len()..];
        format!("{}{}", name_of(file), if is_usual { "" } else { label })
    });
    let value = asset.value.as_deref().filter(|_| !asset.mixed);
    let name = value.map_or(name, |value| ShortName(value).to_string());
    let color = match path.or(value) {
        Some(_) => tokens::BUTTON_TEXT,
        None => tokens::TEXT_DIM,
    };
    if let Some(path) = path {
        let picture = Node {
            width: px(24),
            height: px(18),
            flex_shrink: 0.0,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            overflow: Overflow::clip(),
            ..Default::default()
        };
        let picture = world.spawn((picture, ThemedText, Pickable::IGNORE, ChildOf(button)));
        let picture = picture.id();
        fill_symbol(world, picture, path);
    }
    world.spawn((
        text(name, size::SMALL_FONT, ONE_LINE),
        ThemeTextColor(color),
        ChildOf(button),
    ));
}

/// The arguments of [`SetAsset`] for the field that `node` shows.
fn field_args(world: &World, node: Entity, field: &InspectorField) -> OperationArgs {
    let args = SetAsset::args(&*field.component.0, field.path.clone());
    match world.get::<FieldOf>(node) {
        Some(FieldOf(entity)) => args.with("entity", *entity),
        None => args.with(WITH_SELECTION, true),
    }
}

/// The small button of a field for an image, which `node` shows.
pub(crate) fn texture_button(
    node: Entity,
    entity: Entity,
    component: &str,
    field: Option<String>,
) -> impl Scene {
    let args = SetAsset::args(component, field.unwrap_or_default()).with("entity", entity);
    let run = RunOperation::new::<SetAsset>().with_args(args);
    let tooltip = described_tooltip(PopoverSide::Bottom, move |_, world| {
        let asset = world.get::<InspectorAsset>(node);
        let path = asset.and_then(|asset| asset.path.clone().or_else(|| asset.value.clone()));
        let field = world.get::<InspectorField>(node);
        let name = field.map(|field| readable_path(&field.path));
        TooltipParts {
            label: path.or(name),
            description: Some("Chooses the image. A file can also be dropped here".into()),
            ..Default::default()
        }
    });
    bsn! {
        @FeathersButton
        AssetFieldButton
        Node {
            flex_grow: 1.0,
            min_width: px(0),
            height: px(22),
            justify_content: JustifyContent::Center,
            padding: UiRect::all(px(1)),
            overflow: Overflow::clip(),
        }
        template(move |_| Ok(run.clone()))
        @{tooltip}
    }
}

fn field_button(node: Entity, args: OperationArgs) -> impl Scene {
    let run = RunOperation::new::<SetAsset>().with_args(args);
    let tooltip = described_tooltip(PopoverSide::Bottom, move |button, world| {
        let asset = world.get::<InspectorAsset>(node);
        let reason = world.get::<OperationUnavailableReason>(button);
        TooltipParts {
            label: asset.and_then(|asset| match asset.mixed {
                true => Some("The entities have different assets".into()),
                false => asset.path.clone().or_else(|| asset.value.clone()),
            }),
            description: Some("Chooses the asset. A file can also be dropped here".into()),
            reason: reason.map(ToString::to_string),
            ..Default::default()
        }
    });
    bsn! {
        @FeathersButton
        AssetFieldButton
        Node {
            flex_grow: 1.0,
            min_width: px(0),
            height: px(22),
            justify_content: JustifyContent::Start,
            column_gap: px(6),
            padding: UiRect::horizontal(px(4)),
            overflow: Overflow::clip(),
        }
        InheritableFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: size::SMALL_FONT,
            weight: FontWeight::NORMAL,
        }
        template(move |_| Ok(run.clone()))
        @{tooltip}
    }
}

/// Shows the picture, the icon or the badge of the file at `path` in `node`.
pub(crate) fn fill_symbol(world: &mut World, node: Entity, path: &str) {
    let file = ProjectFile::new(file_of(path).to_owned(), None);
    let assets = world.resource::<AssetServer>().clone();
    let types = world.resource::<FileTypes>();
    let ty = types.of(&file.path).map(|(_, ty)| ty.clone());
    let badge = types.badge(&file.path);
    world.entity_mut(node).insert(FileSymbol);
    let preview = || ty.as_ref().and_then(|ty| ty.preview(&file));
    if let Some(preview) = preview() {
        let mut node = world.entity_mut(node);
        let spawned = node.spawn_related_scenes::<Children>(Vec::from([preview]));
        if spawned.is_ok() {
            return;
        }
    }
    let mut queue = CommandQueue::default();
    let mut commands = Commands::new(&mut queue, world);
    if let Some(preview) = preview() {
        commands
            .entity(node)
            .queue_spawn_related_scenes::<Children>(Vec::from([preview]));
    } else {
        let ty = ty.as_ref();
        let symbol = symbol(&mut commands, node, &file, ty, badge, LIST_SYMBOL, &assets);
        if ty.is_some_and(|ty| ty.picture().is_some()) && file.asset_path().is_some() {
            commands
                .entity(node)
                .insert(PictureNode::new(&file.path, symbol));
        }
    }
    queue.apply(world);
}

/// Outlines the field that a file is dragged over.
pub(super) fn mark_field(world: &mut World, node: Entity) -> Entity {
    let marker = Node {
        position_type: PositionType::Absolute,
        left: px(0),
        right: px(0),
        top: px(0),
        bottom: px(0),
        border: UiRect::all(px(1)),
        border_radius: BorderRadius::all(px(5)),
        ..Default::default()
    };
    let color = ThemeBorderColor(tokens::TEXT_ACCENT);
    let marker = world.spawn((marker, color, Pickable::IGNORE, ChildOf(node)));
    marker.id()
}

/// The node of the field that `entity` is in, if it is of an entity of a scene.
pub(super) fn field_of(world: &World, entity: Entity) -> Option<Entity> {
    let mut node = entity;
    while world.get::<InspectorAsset>(node).is_none() && world.get::<FileDropArea>(node).is_none() {
        node = world.get::<ChildOf>(node)?.parent();
    }
    if world.get::<FieldOf>(node).is_some() || world.get::<FileDropArea>(node).is_some() {
        return Some(node);
    }
    scene_root(world, selected(world.resource::<InspectorSelection>())?)?;
    Some(node)
}

/// Why the file at `path` cannot be dropped on the field `node`.
pub(super) fn drop_problem(world: &World, node: Entity, path: &str) -> Option<String> {
    if let Some(area) = world.get::<FileDropArea>(node) {
        return plain_problem(path).or_else(|| (area.problem)(world, node, path));
    }
    let asset = world.get::<InspectorAsset>(node)?;
    plain_problem(path).or_else(|| asset_path(world, path, &asset.asset_type).err())
}

/// Sets the field `node` to the file at `path`, or returns why it stays as it is.
pub(super) fn drop_file(world: &mut World, node: Entity, path: &str) -> Result<(), String> {
    if let Some(problem) = hidden_scene_problem(world) {
        return Err(problem);
    }
    if let Some(area) = world.get::<FileDropArea>(node).copied() {
        return (area.drop)(world, node, path);
    }
    let Some(field) = world.get::<InspectorField>(node) else {
        return Ok(());
    };
    let args = field_args(world, node, field).with("path", path.to_owned());
    let (outcome, reply) = world
        .run_operation_for_reply(SetAsset::ID, args)
        .map_err(|error| error.to_string())?;
    match (outcome, reply.problem) {
        (OperationOutcome::Canceled, Some(problem)) => Err(problem),
        _ => Ok(()),
    }
}

/// Why a scene cannot have the path of a file.
pub(super) fn plain_problem(path: &str) -> Option<String> {
    let is_plain = AssetPath::try_parse(path).is_ok_and(|parsed| {
        let mut parts = parsed.path().components();
        parsed.path().to_str() == Some(path)
            && parts.all(|part| matches!(part, PathPart::Normal(_)))
    });
    (is_asset(path) && !is_plain).then(|| format!("{path} is not a path that a scene can have"))
}

/// How well a file fits a field.
#[derive(Debug, PartialEq)]
enum Fit {
    /// It gives the asset at this path.
    Yes(String),
    /// Neither the types of files nor the loaders tell.
    Unknown,
    No,
}

/// Whether the loader of the file at `path` gives an asset of the type `asset_type`, if it is known.
fn is_loaded_as(world: &World, path: &str, asset_type: &str) -> Option<bool> {
    let assets = world.get_resource::<AssetServer>()?;
    let loader = now_or_never(assets.get_asset_loader_with_path(path.to_owned()))?.ok()?;
    let registry = world.resource::<AppTypeRegistry>().read();
    let asset = registry
        .get_with_type_path(&format!("bevy_asset::handle::Handle<{asset_type}>"))
        .and_then(|handle| handle.data::<ReflectHandle>())
        .map(ReflectHandle::asset_type_id);
    Some(match asset {
        Some(asset) => loader.asset_type_id() == asset,
        None => loader.asset_type_name() == asset_type,
    })
}

fn fit(world: &World, path: &str, asset_type: &str) -> Fit {
    if asset_type.is_empty() {
        return Fit::Unknown;
    }
    let materials = [StandardMaterial::type_path(), ShaderMaterial::type_path()];
    if materials.contains(&asset_type) && is_material_file(world, path) {
        return Fit::Yes(path.to_owned());
    }
    let loaded = is_loaded_as(world, path, asset_type);
    if loaded == Some(true) {
        return Fit::Yes(path.to_owned());
    }
    let types = world.resource::<FileTypes>();
    let given = types.asset_path(path, asset_type);
    if let Some(given) = given.filter(|given| given != path || loaded.is_none()) {
        return Fit::Yes(given);
    }
    let is_type_known = types
        .iter()
        .any(|(_, ty)| ty.label_of(asset_type).is_some());
    match loaded.is_none() && (!is_type_known || types.of(path).is_none()) {
        true => Fit::Unknown,
        false => Fit::No,
    }
}

/// The path of the asset of the type `asset_type` that `path` stands for, or why there is none. A path
/// with a label is taken as it is.
fn asset_path(world: &World, path: &str, asset_type: &str) -> Result<String, String> {
    if !is_asset(path) {
        return Err(OUTSIDE.to_owned());
    }
    let parsed = AssetPath::try_parse(path);
    let parsed = parsed.map_err(|_| format!("{path} is not the path of an asset"))?;
    if parsed.label().is_some() {
        return Ok(path.to_owned());
    }
    match fit(world, path, asset_type) {
        Fit::Yes(path) => Ok(path),
        Fit::Unknown => Ok(path.to_owned()),
        Fit::No => {
            let ty = world.resource::<FileTypes>().of(path);
            let ty = ty.map_or("this type", |(_, ty)| ty.label());
            let asset = short_name(asset_type);
            Err(format!("A file of the type {ty} has no {asset} in it"))
        }
    }
}

fn short_name(asset_type: &str) -> &str {
    let name = asset_type.split('<').next().unwrap_or(asset_type);
    name.rsplit("::").next().unwrap_or(name)
}

/// The paths of the assets that a field for the type `asset_type` can point to, by file. These are all
/// files that may fit if nothing is known to give the type.
fn choices(world: &World, asset_type: &str) -> Vec<String> {
    let files = world.resource::<ProjectFiles>().read_files();
    let files = files.into_iter().map(|file| file.path);
    let mut fitting = Vec::new();
    let mut others = Vec::new();
    for path in files.filter(|path| plain_problem(path).is_none()) {
        match fit(world, &path, asset_type) {
            Fit::Yes(path) => fitting.push(path),
            Fit::Unknown => others.push(path),
            Fit::No => {}
        }
    }
    let types = world.resource::<FileTypes>();
    let is_known = types
        .iter()
        .any(|(_, ty)| ty.label_of(asset_type).is_some());
    match fitting.is_empty() && !is_known {
        true => others,
        false => fitting,
    }
}

/// Points a field of a component of an entity of the scene to an asset.
///
/// Without the argument `path` it opens a list of the files that fit, see [`FileType::gives`]. A path
/// that is not in the list can be typed into its search box.
pub struct SetAsset;

impl SetAsset {
    /// The arguments for the field `field` of `component`, which is a type path or a name.
    pub fn args(component: impl Into<String>, field: impl Into<String>) -> OperationArgs {
        OperationArgs::new()
            .with("component", component.into())
            .with("field", field.into())
    }
}

impl Operation for SetAsset {
    const ID: &'static str = "scene.asset.set";
    const LABEL: &'static str = "Set Asset...";
    const DESCRIPTION: &'static str = "Points a field of a component to an asset";
    const PARAMETERS: &'static [OperationParam] = &[
        ENTITY,
        WITH_SELECTION_PARAM,
        OperationParam::new::<String>("component", "The type path or the name of the component"),
        OperationParam::new::<String>(
            "field",
            "The path of the field. The first one for an asset if it is left out",
        )
        .optional(),
        OperationParam::new::<String>(
            "path",
            "The path of a file, or of an asset in it with a label. An empty text resets the field",
        )
        .optional(),
        OperationParam::new::<String>(
            "value",
            "The name of a type to write the asset in the scene with, such as Cuboid for a mesh",
        )
        .optional(),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let entities = changed_entities(world, args);
            let Some(entity) = entities.last().copied() else {
                return OperationOutcome::Canceled;
            };
            let key = args.required::<String>("component");
            let field = args.get::<String>("field").map(String::as_str);
            let texture = field.and_then(texture_at).map(ToOwned::to_owned);
            let found = match (&texture, field) {
                (Some(_), Some(field)) => Ok((field.to_owned(), Image::type_path().to_owned())),
                _ => find_field(world, entity, key, field),
            };
            let (field, asset_type) = match found {
                Ok(found) => found,
                Err(problem) => return cancel_with(world, problem),
            };
            let kind = args.get::<String>("value");
            let path = args.get::<String>("path");
            let Some(path) = path.or(kind.and(Some(&String::new()))).cloned() else {
                if is_unattended(world) {
                    return cancel_with(world, "The parameter `path` is missing");
                }
                let is_set = is_field_set(world, entity, key, &field);
                let mut args = SetAsset::args(key, field).with("entity", entity);
                if entities.len() > 1 {
                    args = args.with(WITH_SELECTION, true);
                }
                open_choices(world, args, &asset_type, is_set);
                return OperationOutcome::Finished;
            };
            let value = match path.as_str() {
                _ if let Some(kind) = kind => match find_kind(world, kind, &asset_type) {
                    Some(kind) => Some(FieldValue::Asset {
                        asset_type,
                        path: None,
                        value: Some(kind),
                    }),
                    None => {
                        let asset = short_name(&asset_type);
                        return cancel_with(world, format!("`{kind}` cannot become a {asset}"));
                    }
                },
                "" => None,
                path => match asset_path(world, path, &asset_type) {
                    Ok(path) => Some(FieldValue::Asset {
                        asset_type,
                        path: Some(path),
                        value: None,
                    }),
                    Err(problem) => return cancel_with(world, problem),
                },
            };
            if let Some(name) = texture {
                let Some(FieldValue::Asset {
                    path: Some(path), ..
                }) = value
                else {
                    return cancel_with(world, format!("`{name}` needs the path of an image"));
                };
                return match set_texture(world, entity, key, &name, &path) {
                    Ok(field) => {
                        settle_images_of(world, &[entity], key, &field);
                        OperationOutcome::Finished
                    }
                    Err(problem) => cancel_with(world, problem),
                };
            }
            let mut entities = entities;
            if let Some(path) = other_material(world, value.as_ref()) {
                let component = component_of_key(world, key);
                let held = component.ok().and_then(|it| type_path_of(world, &it));
                if !held.is_some_and(|held| held.starts_with(MATERIALS)) {
                    let problem = format!("{path} has another type of material than `{field}`");
                    return cancel_with(world, problem);
                }
                if let Ok(component) = component_of_key(world, key) {
                    entities.retain(|entity| has_component(world, *entity, &component));
                }
                return match use_file(world, &entities, &path) {
                    Ok(()) => OperationOutcome::Finished,
                    Err(problem) => cancel_with(world, problem),
                };
            }
            if let Ok(component) = component_of_key(world, key) {
                entities.retain(|entity| has_component(world, *entity, &component));
            }
            let action = if value.is_some() { "Set" } else { "Reset" };
            let name = component_name(world, key);
            let label = format!(
                "{action} Asset in {name} of {}",
                label_of_all(world, &entities)
            );
            let edited = entities.clone();
            let outcome = edit(world, entity, label, |world| {
                let component = component_of_key(world, key)?;
                let entities = entities.into_iter().map(|entity| (entity, ()));
                change_each(world, entities, |world, entity, ()| match &value {
                    Some(value) => write(world, entity, &component, &field, value)?
                        .then_some(())
                        .ok_or_else(|| format!("the asset does not fit `{field}`")),
                    None => reset_scene_field(world, entity, &component, &field)
                        .map(|_| ())
                        .map_err(|error| error.to_string()),
                })?;
                Ok(Some(entity))
            });
            if outcome == OperationOutcome::Finished {
                settle_images_of(world, &edited, key, &field);
            }
            outcome
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_target())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_target())
    }
}

/// The path of the file in `value` if it is a material of another type than the field is for.
fn other_material(world: &World, value: Option<&FieldValue>) -> Option<String> {
    let Some(FieldValue::Asset {
        path: Some(path),
        asset_type,
        ..
    }) = value
    else {
        return None;
    };
    let is_file = is_material_file(world, path);
    let ty = material_type(world, path).filter(|_| is_file)?;
    (ty.asset_path != asset_type).then(|| path.clone())
}

/// Writes the settings of the image that was set for `field` of the material `key` of `entities`.
fn settle_images_of(world: &World, entities: &[Entity], key: &str, field: &str) {
    let Ok(component) = component_of_key(world, key) else {
        return;
    };
    let type_path = type_path_of(world, &component).unwrap_or_default();
    if !type_path.starts_with(MATERIALS) {
        return;
    }
    for entity in entities {
        let groups = details_groups(world, *entity).into_iter();
        for group in groups.filter(|group| *group.key.0 == *type_path) {
            settle_images(world, &group.fields, &[field.to_owned()]);
        }
    }
}

/// Whether the scene has a value for the field at `path`.
fn is_field_set(world: &World, entity: Entity, key: &str, path: &str) -> bool {
    let Ok(component) = component_of_key(world, key) else {
        return false;
    };
    let type_path = type_path_of(world, &component).unwrap_or_default();
    let groups = details_groups(world, entity).into_iter();
    let fields = groups.filter(|group| *group.key.0 == *type_path);
    let mut fields = fields.flat_map(|group| group.fields);
    fields.any(|field| field.path == path && field.mark == FieldMark::Set)
}

/// The path of the field and the type of its asset.
fn find_field(
    world: &World,
    entity: Entity,
    key: &str,
    field: Option<&str>,
) -> Result<(String, String), String> {
    let component = component_of_key(world, key)?;
    let type_path = type_path_of(world, &component).unwrap_or_default();
    let groups = details_groups(world, entity).into_iter();
    let mut group = groups.filter(|group| *group.key.0 == *type_path);
    let group = group
        .next()
        .ok_or_else(|| format!("the entity has no component `{key}`"))?;
    let mut fields = group.fields.into_iter().filter_map(|entry| {
        let FieldValue::Asset { asset_type, .. } = entry.value else {
            return None;
        };
        field
            .is_none_or(|field| field == entry.path)
            .then_some((entry.path, asset_type))
    });
    fields.next().ok_or_else(|| match field {
        Some(field) => format!("`{field}` in `{key}` is not a field for an asset"),
        None => format!("`{key}` has no field for an asset"),
    })
}

/// The type paths of what an asset can be written in a scene with. These are the types that can be converted to it, and the
/// asset itself.
fn kinds(world: &World, asset_type: &str) -> Vec<String> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let types = world.get_resource::<SceneTypes>();
    let types = types.filter(|types| !types.is_empty());
    let Some(asset) = registry.get_with_type_path(asset_type) else {
        return Vec::new();
    };
    let sources = asset.data::<ReflectConvert>().into_iter();
    let sources = sources.flat_map(ReflectConvert::source_types);
    let mut kinds = sources
        .filter_map(|source| registry.get(source))
        .filter(|source| source.type_id() != asset.type_id())
        .collect::<Vec<_>>();
    kinds.sort_by_key(|kind| kind.type_info().type_path_table().short_path());
    if !kinds.is_empty() {
        kinds.insert(0, asset);
    }
    let kinds = kinds
        .into_iter()
        .filter(|kind| kind.contains::<ReflectDefault>());
    let paths = kinds.map(|kind| kind.type_info().type_path());
    paths
        .filter(|path| types.is_none_or(|types| types.get(path).is_some()))
        .map(ToString::to_string)
        .collect()
}

/// The type path of the kind with the type path or the short name `name`.
fn find_kind(world: &World, name: &str, asset_type: &str) -> Option<String> {
    let mut kinds = kinds(world, asset_type).into_iter();
    kinds.find(|kind| kind == name || ShortName(kind).to_string() == name)
}

fn open_choices(world: &mut World, args: OperationArgs, asset_type: &str, is_set: bool) {
    let entry = |path: &str, label: String, description: String| {
        PaletteEntry::of::<SetAsset>(label)
            .with_args(args.clone().with("path", path.to_owned()))
            .with_description(description)
            .with_tooltip(path)
    };
    let entries = choices(world, asset_type).into_iter().map(|path| {
        let file = file_of(&path);
        entry(&path, name_of(file).into(), folder_of(file).into())
    });
    let kinds = kinds(world, asset_type).into_iter().map(|kind| {
        PaletteEntry::of::<SetAsset>(ShortName(&kind).to_string())
            .with_args(args.clone().with("value", kind.clone()))
            .with_description("Written in the scene")
            .with_tooltip(kind)
    });
    let none = is_set.then(|| {
        PaletteEntry::of::<SetAsset>("None")
            .with_args(args.clone().with("path", String::new()))
            .with_description("Resets the field")
    });
    let entries = kinds.chain(entries).chain(none).collect();
    let placeholder = match short_name(asset_type) {
        "" => "Search files or type a path...".to_owned(),
        name => format!("Search for a {name} or type a path..."),
    };
    let typed = args.clone();
    let choices = PaletteChoices::new(placeholder, entries)
        .with_pictures(|world, node, entry| {
            if let Some(path) = entry.args.get::<String>("path").cloned() {
                fill_symbol(world, node, &path);
            }
        })
        .with_typed(move |text| {
            let is_path = text.contains(['.', '#']) && is_asset(text);
            (is_path && AssetPath::try_parse(text).is_ok()).then(|| {
                PaletteEntry::of::<SetAsset>(text)
                    .with_args(typed.clone().with("path", text.to_owned()))
                    .with_description("The typed path")
            })
        });
    open_palette_with(world, choices);
}

impl FileType {
    /// Lets the fields for assets of the type with the type path `asset_type` point to files of this type.
    /// `label` is that of the asset in the file, or empty if it is the file itself. The loaders in the
    /// [`AssetServer`] tell that too, for files without a label.
    pub fn gives(mut self, asset_type: impl Into<String>, label: impl Into<String>) -> Self {
        self.assets.push((asset_type.into(), label.into()));
        self
    }

    /// Like [`gives`](Self::gives), for the asset `A`.
    pub fn gives_asset<A: TypePath>(self, label: impl Into<String>) -> Self {
        self.gives(A::type_path(), label)
    }

    /// The label of the asset of the type `asset_type` in files of this type.
    pub fn label_of(&self, asset_type: &str) -> Option<&str> {
        let mut assets = self.assets.iter().rev();
        assets
            .find(|(given, _)| given == asset_type)
            .map(|(_, label)| label.as_str())
    }
}

impl FileTypes {
    /// The path of the asset of the type `asset_type` that the file at `path` gives, with its label.
    pub fn asset_path(&self, path: &str, asset_type: &str) -> Option<String> {
        let (_, ty) = self.of(path)?;
        Some(match ty.label_of(asset_type)? {
            "" => path.to_owned(),
            label => format!("{path}#{label}"),
        })
    }
}
