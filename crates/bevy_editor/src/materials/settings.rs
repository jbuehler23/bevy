//! The settings of materials that are drawn by a shader file.

use alloc::{
    borrow::ToOwned,
    boxed::Box,
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_asset::{AssetId, AssetServer, Assets, Handle};
use bevy_color::{ColorToComponents, LinearRgba};
use bevy_ecs::prelude::*;
use bevy_image::Image;
use bevy_inspector::details_panel::{FieldEntry, FieldMark, FieldValue};
use bevy_math::Vec2;
use bevy_pbr::{
    shader_settings, MeshMaterial3d, ShaderMaterial, ShaderMaterialShaders, ShaderSetting,
    ShaderSettingInfo, ShaderSettingType, ShaderValue,
};
use bevy_platform::collections::HashMap;
use bevy_reflect::{PartialReflect, TypePath};
use bevy_scene_document::{
    edit_scene, edit_scene_component, reset_scene_field, value_text, value_to_bsn, SceneEdit,
};
use bevy_shader::Shader;
use bevy_ui_widgets::{NumericRange, NumericValue};

use super::{
    panel::{is_material_file, Edited},
    sections::{Row, RowValue, Section, Texture, SETTINGS},
};
use crate::{
    files::name_of,
    scene::{component_of_key, field_value, label_of, readable_path},
    ProjectFiles,
};

/// The fields of a [`ShaderMaterial`] in the component of a document.
const SHADER: &str = "0.0.shader";
const LIST: &str = "0.0.settings";

/// What a row changes of a setting.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SettingPart {
    /// The name of the setting.
    pub(super) name: String,
    pub(super) kind: PartKind,
    /// Whether the rows for how the value is shown are open. `None` if there is no choice.
    pub(super) is_open: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum PartKind {
    Value,
    /// How the value is shown.
    Look,
    Lowest,
    Highest,
    /// A texture that the material has no field for yet.
    NoTexture,
    /// A value that the shader has no setting for.
    Unknown,
}

fn is_shader_material(place: &Edited) -> bool {
    place.component == MeshMaterial3d::<ShaderMaterial>::type_path()
}

/// The settings that the material at `place` sets, if it is drawn by a shader.
pub(super) fn settings_at(world: &World, place: &Edited) -> Option<Vec<ShaderSetting>> {
    if !is_shader_material(place) {
        return None;
    }
    let component = component_of_key(world, &place.component).ok()?;
    field_value(world, place.entity, &component, LIST)
}

/// The shader of the material at `place`, with its path.
fn shader_at(world: &World, place: &Edited) -> Option<(String, AssetId<Shader>)> {
    if !is_shader_material(place) {
        return None;
    }
    let component = component_of_key(world, &place.component).ok()?;
    let shader = field_value::<Handle<Shader>>(world, place.entity, &component, SHADER)?;
    let path = shader.path()?.clone_owned();
    let loaded = world.resource::<AssetServer>().get_handle::<Shader>(&path);
    Some((path.to_string(), loaded.map_or(shader.id(), |it| it.id())))
}

/// What is wrong with the shader of the material at `place`.
pub(super) fn shader_problem(world: &World, place: &Edited) -> Option<String> {
    let (path, shader) = shader_at(world, place)?;
    let problem = world
        .get_resource::<ShaderMaterialShaders>()?
        .error(shader)?;
    Some(format!("{}, {problem}", name_of(&path)))
}

/// The settings that the shader of the material at `place` declares, if it is compiled.
fn infos_at(world: &World, place: &Edited) -> Option<Vec<ShaderSettingInfo>> {
    let (_, shader) = shader_at(world, place)?;
    let layout = world
        .get_resource::<ShaderMaterialShaders>()?
        .layout(shader)?;
    Some(layout.settings().to_vec())
}

/// The ways in which a value of the type `ty` can be shown.
fn looks(ty: ShaderSettingType) -> &'static [&'static str] {
    match ty {
        ShaderSettingType::Float => &["Number", "Slider"],
        ShaderSettingType::Int | ShaderSettingType::UInt => &["Number", "Checkbox"],
        ShaderSettingType::Vec3 | ShaderSettingType::Vec4 => &["Vector", "Color"],
        ShaderSettingType::Vec2 | ShaderSettingType::Texture => &[],
    }
}

/// The position in [`looks`] of how `setting` is shown.
fn look_of(setting: &ShaderSetting) -> usize {
    let is_second = match &setting.value {
        ShaderValue::Float(_) => setting.limits.is_some(),
        value => matches!(value, ShaderValue::Toggle(_) | ShaderValue::Color(_)),
    };
    usize::from(is_second)
}

/// `value` in the other way in which a setting of the type `ty` can be shown.
fn with_look(ty: ShaderSettingType, value: &ShaderValue, look: usize) -> ShaderValue {
    match (ty, value, look) {
        (_, ShaderValue::Int(number), 1) => ShaderValue::Toggle(*number != 0),
        (_, ShaderValue::UInt(number), 1) => ShaderValue::Toggle(*number != 0),
        (ShaderSettingType::Int, ShaderValue::Toggle(is_on), 0) => {
            ShaderValue::Int(i32::from(*is_on))
        }
        (_, ShaderValue::Toggle(is_on), 0) => ShaderValue::UInt(u32::from(*is_on)),
        (_, ShaderValue::Vec3(rgb), 1) => ShaderValue::Color(LinearRgba::from_vec3(*rgb).into()),
        (_, ShaderValue::Vec4(rgba), 1) => ShaderValue::Color(LinearRgba::from_vec4(*rgba).into()),
        (ShaderSettingType::Vec3, ShaderValue::Color(color), 0) => {
            ShaderValue::Vec3(color.to_linear().to_vec3())
        }
        (_, ShaderValue::Color(color), 0) => ShaderValue::Vec4(color.to_linear().to_vec4()),
        _ => value.clone(),
    }
}

/// The limits that a slider for `value` starts with.
fn first_limits(value: f32) -> Vec2 {
    let highest = if value.abs() <= 1.0 {
        1.0
    } else {
        (value.abs() * 2.0).ceil()
    };
    Vec2::new(if value < 0.0 { -highest } else { 0.0 }, highest)
}

/// Whether two values are the same numbers.
fn is_same(ty: ShaderSettingType, a: &ShaderValue, b: &ShaderValue) -> bool {
    match (with_look(ty, a, 0), with_look(ty, b, 0)) {
        (ShaderValue::Vec3(a), ShaderValue::Vec3(b)) => a.abs_diff_eq(b, 1e-5),
        (ShaderValue::Vec4(a), ShaderValue::Vec4(b)) => a.abs_diff_eq(b, 1e-5),
        (a, b) => a == b,
    }
}

fn entry(path: String, value: FieldValue) -> FieldEntry {
    let mut entry = FieldEntry::text("", String::new());
    entry.annotations.read_only = false;
    entry.path = path;
    entry.value = value;
    entry
}

fn number(value: f32) -> FieldValue {
    FieldValue::Number(NumericValue::F32(value))
}

fn row_value(path: &str, value: &ShaderValue, limits: Option<Vec2>) -> RowValue {
    let field = |value: FieldValue| entry(path.to_owned(), value);
    let axes = |axes: &[f32]| {
        let axes = axes.iter().zip(["x", "y", "z", "w"]);
        RowValue::Axes(
            axes.map(|(value, axis)| entry(format!("{path}.{axis}"), number(*value)))
                .collect(),
        )
    };
    let mut field = match value {
        ShaderValue::Float(value) => field(number(*value)),
        ShaderValue::Int(value) => field(FieldValue::Number(NumericValue::I32(*value))),
        ShaderValue::UInt(value) => field(FieldValue::Number(NumericValue::I64((*value).into()))),
        ShaderValue::Toggle(value) => field(FieldValue::Bool(*value)),
        ShaderValue::Vec2(value) => return axes(&value.to_array()),
        ShaderValue::Vec3(value) => return axes(&value.to_array()),
        ShaderValue::Vec4(value) => return axes(&value.to_array()),
        ShaderValue::Color(value) => field(FieldValue::Color(*value)),
        ShaderValue::Texture(_) => return RowValue::Nothing,
    };
    field.limit = match value {
        ShaderValue::UInt(_) => Some(NumericRange::I64(0..=u32::MAX.into())),
        _ => limits.map(|limits| NumericRange::F32(limits.x..=limits.y.max(limits.x))),
    };
    RowValue::Field(field.into())
}

/// The section for the settings of a shader. `open` says for which settings the rows for how they are shown
/// are open.
pub(super) fn settings_section(
    world: &World,
    place: &Edited,
    entries: &mut Vec<FieldEntry>,
    filter: &str,
    open: &HashMap<String, bool>,
) -> Option<Section> {
    let settings = settings_at(world, place)?;
    let shader = entries.iter().find(|entry| entry.path == SHADER).cloned();
    entries.retain(|entry| entry.path != SHADER && !entry.path.starts_with(LIST));
    let infos = infos_at(world, place);
    let mut rows = Vec::new();
    rows.extend(shader.map(|shader| Row {
        label: "Shader".into(),
        paths: [SHADER.to_owned()].into(),
        mark: FieldMark::Default,
        texture: None,
        value: RowValue::Field(shader.into()),
        is_indented: false,
        setting: None,
    }));
    rows.extend(setting_rows(infos.as_deref(), &settings, open));
    rows.retain(|row| row.fits(SETTINGS, filter));
    (!rows.is_empty()).then(|| Section {
        name: SETTINGS.into(),
        rows,
    })
}

/// The rows for the settings `infos` of a shader, with the values in `settings`. Without `infos` the shader is not
/// compiled.
pub(super) fn setting_rows(
    infos: Option<&[ShaderSettingInfo]>,
    settings: &[ShaderSetting],
    open: &HashMap<String, bool>,
) -> Vec<Row> {
    let mut rows = Vec::new();
    let fits = |info: &ShaderSettingInfo, set: &ShaderSetting| {
        info.name == set.name && info.ty.fits(&set.value)
    };
    for info in infos.unwrap_or_default() {
        let index = settings.iter().position(|set| set.name == info.name);
        let set = index.map(|index| &settings[index]);
        let set = set.filter(|set| info.ty.fits(&set.value));
        let value = set.map_or(&info.default, |set| &set.value);
        let limits = set.and_then(|set| set.limits);
        let is_open = open.get(&open_key(&info.name)).copied();
        let is_open = (!looks(info.ty).is_empty()).then(|| is_open.unwrap_or(false));
        let path = match (index, set) {
            (Some(index), Some(_)) => format!("{LIST}[{index}].value.0"),
            _ => String::new(),
        };
        let part = |kind| SettingPart {
            name: info.name.clone(),
            kind,
            is_open,
        };
        let texture = match value {
            ShaderValue::Texture(image) if set.is_some() => Some(Texture {
                field: FieldEntry {
                    mark: match image {
                        Some(_) => FieldMark::Set,
                        None => FieldMark::Default,
                    },
                    ..entry(path.clone(), image_field(image.as_ref()))
                },
            }),
            _ => None,
        };
        let kind = match info.ty {
            ShaderSettingType::Texture if texture.is_none() => PartKind::NoTexture,
            _ => PartKind::Value,
        };
        let row = Row {
            label: readable_path(&info.name),
            paths: Vec::new(),
            mark: match is_same(info.ty, value, &info.default) {
                true => FieldMark::Default,
                false => FieldMark::Set,
            },
            texture,
            value: row_value(&path, value, limits),
            is_indented: false,
            setting: Some(part(kind)),
        };
        let extra = |label: &str, kind, value| Row {
            label: label.to_owned(),
            paths: Vec::new(),
            mark: FieldMark::Default,
            texture: None,
            value: RowValue::Field(entry(String::new(), value).into()),
            is_indented: true,
            setting: Some(SettingPart {
                is_open: None,
                ..part(kind)
            }),
        };
        rows.push(row);
        if is_open == Some(true) {
            let variants = looks(info.ty).iter().map(ToString::to_string).collect();
            let selected = set.map_or(0, look_of);
            let value = FieldValue::Variant { variants, selected };
            rows.push(extra("Show As", PartKind::Look, value));
            if let Some(limits) = limits.filter(|_| info.ty == ShaderSettingType::Float) {
                rows.push(extra("Lowest", PartKind::Lowest, number(limits.x)));
                rows.push(extra("Highest", PartKind::Highest, number(limits.y)));
            }
        }
    }
    let unknown = settings.iter().filter(|set| {
        let mut infos = infos.unwrap_or_default().iter();
        !infos.any(|info| fits(info, set))
    });
    rows.extend(unknown.map(|set| {
        let is_compiled = infos.is_some();
        let text = match is_compiled {
            true => "Not in the shader",
            false => "The shader is not compiled",
        };
        Row {
            label: readable_path(&set.name),
            paths: Vec::new(),
            mark: match is_compiled {
                true => FieldMark::Set,
                false => FieldMark::Default,
            },
            texture: None,
            value: RowValue::Field(entry(String::new(), FieldValue::Label(text.into())).into()),
            is_indented: false,
            setting: Some(SettingPart {
                name: set.name.clone(),
                kind: PartKind::Unknown,
                is_open: None,
            }),
        }
    }));
    rows
}

/// The key under which the panel remembers that the rows for how a setting is shown are open.
pub(super) fn open_key(name: &str) -> String {
    format!("setting {name}")
}

fn image_field(image: Option<&Handle<Image>>) -> FieldValue {
    FieldValue::Asset {
        asset_type: Image::type_path().into(),
        path: image.and_then(|image| Some(image.path()?.to_string())),
        value: None,
    }
}

/// Changes the settings that the material at `place` sets.
fn edit_settings(
    world: &mut World,
    place: &Edited,
    step: SceneEdit,
    change: impl FnOnce(&mut Vec<ShaderSetting>),
) -> Result<(), String> {
    let mut settings = settings_at(world, place).ok_or("the material has no shader")?;
    change(&mut settings);
    let is_empty = settings.is_empty();
    edit_scene(world, place.entity, step, |world| {
        let component = component_of_key(world, &place.component)?;
        let mut is_written = false;
        edit_scene_component(world, place.entity, &component, |value| {
            is_written = replace_list(value, settings);
        })
        .map_err(|error| error.to_string())?;
        if !is_written {
            return Err("the settings cannot be written".to_owned());
        }
        if is_empty {
            reset_scene_field(world, place.entity, &component, LIST)
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    })
}

fn replace_list(component: &mut dyn PartialReflect, settings: Vec<ShaderSetting>) -> bool {
    use bevy_reflect::ReflectPath;

    let Ok(list) = LIST.reflect_element_mut(component) else {
        return false;
    };
    if let Some(list) = list.try_downcast_mut::<Vec<ShaderSetting>>() {
        *list = settings;
        return true;
    }
    let bevy_reflect::ReflectMut::List(list) = list.reflect_mut() else {
        return false;
    };
    while list.pop().is_some() {}
    for setting in settings {
        list.push(Box::new(setting));
    }
    true
}

/// Writes what a control for `part` of a setting shows. `axis` is that of a vector.
pub(super) fn change_setting(
    world: &mut World,
    place: &Edited,
    part: &SettingPart,
    axis: Option<usize>,
    value: &FieldValue,
) -> Result<(), String> {
    let infos = infos_at(world, place).unwrap_or_default();
    let info = infos.into_iter().find(|info| info.name == part.name);
    let info = info.ok_or("the shader has no such setting")?;
    let name = readable_path(&part.name);
    let label = match part.kind {
        PartKind::Value | PartKind::NoTexture => {
            format!("Edit {name} of {}", label_of(world, place.entity))
        }
        _ => format!("Change How {name} Is Shown"),
    };
    let gesture = format!("{}.{}.{:?}", place.component, part.name, part.kind);
    let step = SceneEdit::new(label).in_gesture(place.entity, gesture);
    edit_settings(world, place, step, |settings| {
        let known = settings.iter().position(|set| set.name == info.name);
        let index = known.unwrap_or_else(|| {
            settings.push(ShaderSetting {
                name: info.name.clone(),
                value: info.default.clone(),
                limits: None,
            });
            settings.len() - 1
        });
        let setting = &mut settings[index];
        if !info.ty.fits(&setting.value) {
            setting.value = info.default.clone();
            setting.limits = None;
        }
        change_part(setting, &info, part.kind, axis.unwrap_or(0), value);
        if is_plain(setting, &info) {
            settings.remove(index);
        }
    })
}

/// Whether the material would be the same without `setting`.
fn is_plain(setting: &ShaderSetting, info: &ShaderSettingInfo) -> bool {
    info.ty != ShaderSettingType::Texture && look_of(setting) == 0 && setting.value == info.default
}

fn change_part(
    setting: &mut ShaderSetting,
    info: &ShaderSettingInfo,
    kind: PartKind,
    axis: usize,
    value: &FieldValue,
) {
    let as_float = match value {
        FieldValue::Number(number) => Some(number.as_f64() as f32),
        _ => None,
    };
    match (kind, value) {
        (PartKind::Look, FieldValue::Variant { selected, .. }) => {
            if let ShaderValue::Float(value) = setting.value {
                let limits = setting.limits.unwrap_or_else(|| first_limits(value));
                setting.limits = (*selected == 1).then_some(limits);
            } else {
                setting.value = with_look(info.ty, &setting.value, *selected);
            }
        }
        (PartKind::Lowest | PartKind::Highest, _) => {
            if let (Some(limits), Some(number)) = (&mut setting.limits, as_float) {
                match kind {
                    PartKind::Lowest => limits.x = number,
                    _ => limits.y = number,
                }
            }
        }
        (PartKind::Value, _) => match (&mut setting.value, value) {
            (ShaderValue::Toggle(old), FieldValue::Bool(new)) => *old = *new,
            (ShaderValue::Color(old), FieldValue::Color(new)) => *old = *new,
            (ShaderValue::Float(old), _) => *old = as_float.unwrap_or(*old),
            (ShaderValue::Int(old), FieldValue::Number(new)) => *old = new.as_f64() as i32,
            (ShaderValue::UInt(old), FieldValue::Number(new)) => *old = new.as_f64() as u32,
            (ShaderValue::Vec2(old), _) if axis < 2 => old[axis] = as_float.unwrap_or(old[axis]),
            (ShaderValue::Vec3(old), _) if axis < 3 => old[axis] = as_float.unwrap_or(old[axis]),
            (ShaderValue::Vec4(old), _) if axis < 4 => old[axis] = as_float.unwrap_or(old[axis]),
            _ => {}
        },
        _ => {}
    }
}

/// Gives a setting the default of the shader. How it is shown stays.
pub(super) fn reset_setting(
    world: &mut World,
    place: &Edited,
    part: &SettingPart,
) -> Result<(), String> {
    let infos = infos_at(world, place).unwrap_or_default();
    let info = infos.into_iter().find(|info| info.name == part.name);
    let name = readable_path(&part.name);
    let label = format!("Reset {name} of {}", label_of(world, place.entity));
    edit_settings(world, place, SceneEdit::new(label), |settings| {
        let known = settings.iter().position(|set| set.name == part.name);
        let Some(index) = known else {
            return;
        };
        let setting = &mut settings[index];
        match info.filter(|info| info.ty.fits(&setting.value)) {
            Some(info) => {
                let look = look_of(setting);
                setting.value = with_look(info.ty, &info.default, look);
                if is_plain(setting, &info) {
                    settings.remove(index);
                }
            }
            None => {
                settings.remove(index);
            }
        }
    })
}

/// The path that stands for the texture `name` of a shader, for which the material may have no setting yet.
pub(super) fn texture_path(name: &str) -> String {
    format!("{LIST}.{name}")
}

/// The name of the texture that `path` from [`texture_path`] stands for.
pub(crate) fn texture_at(path: &str) -> Option<&str> {
    path.strip_prefix(LIST)?.strip_prefix('.')
}

/// Sets the texture `name` of the shader to the image at `path`, and returns the path of its field.
pub(crate) fn set_texture(
    world: &mut World,
    entity: Entity,
    component: &str,
    name: &str,
    path: &str,
) -> Result<String, String> {
    let place = Edited {
        entity,
        component: component.to_owned(),
    };
    let infos = infos_at(world, &place).unwrap_or_default();
    let is_texture =
        |info: &ShaderSettingInfo| info.name == name && info.ty == ShaderSettingType::Texture;
    if !infos.iter().any(is_texture) {
        return Err(format!("the shader has no texture `{name}`"));
    }
    let image = world
        .resource::<AssetServer>()
        .load::<Image>(path.to_owned());
    let label = format!(
        "Edit {} of {}",
        readable_path(name),
        label_of(world, entity)
    );
    edit_settings(world, &place, SceneEdit::new(label), |settings| {
        settings.retain(|set| set.name != name);
        settings.push(ShaderSetting {
            name: name.to_owned(),
            value: ShaderValue::Texture(Some(image)),
            limits: None,
        });
    })?;
    let settings = settings_at(world, &place).unwrap_or_default();
    let index = settings.iter().position(|set| set.name == name);
    let index = index.ok_or("the material has no such setting")?;
    Ok(format!("{LIST}[{index}].value.0"))
}

/// The text of a new file for a material that is drawn by the shader file at `path`. Its settings are shown like those of
/// another material with the same shader.
pub(super) fn new_material_text(world: &mut World, path: &str) -> Result<String, String> {
    let shown = shown_settings(world, path);
    let settings = match declared_settings(world, path) {
        Ok(infos) => infos
            .iter()
            .filter_map(|info| first_setting(info, &shown))
            .collect::<Vec<_>>(),
        Err(_) => Vec::new(),
    };
    let registry = world.resource::<AppTypeRegistry>().read();
    let shader = value_text(&bevy_scene_document::BsnValue::String(path.to_owned()));
    let mut text = format!("ShaderMaterial {{\n    shader: {shader},\n");
    if !settings.is_empty() {
        let settings = value_to_bsn(&settings, &registry).map_err(|error| error.to_string())?;
        text += &format!("    settings: {},\n", value_text(&settings));
    }
    Ok(text + "}\n")
}

/// The entry for a setting in a new material, if it needs one.
fn first_setting(info: &ShaderSettingInfo, shown: &[ShaderSetting]) -> Option<ShaderSetting> {
    let like = shown.iter().find(|set| set.name == info.name);
    let like = like.filter(|set| info.ty.fits(&set.value));
    let look = like.map_or(0, look_of);
    let setting = ShaderSetting {
        name: info.name.clone(),
        value: with_look(info.ty, &info.default, look),
        limits: like.and_then(|like| like.limits),
    };
    (!is_plain(&setting, info)).then_some(setting)
}

/// The settings that the shader file at `path` declares now.
fn declared_settings(world: &World, path: &str) -> Result<Vec<ShaderSettingInfo>, String> {
    let file = world.resource::<ProjectFiles>().place(path);
    let source = std::fs::read_to_string(file).map_err(|error| error.to_string())?;
    let shader = Shader::from_wesl(source, path.to_owned());
    let library = world.get_resource::<Assets<Shader>>();
    let library = library.ok_or("no shaders are loaded")?;
    shader_settings(&shader, library).map_err(|error| error.to_string())
}

/// The settings of the first material file with the shader file at `path`.
fn shown_settings(world: &mut World, path: &str) -> Vec<ShaderSetting> {
    let quoted = value_text(&bevy_scene_document::BsnValue::String(path.to_owned()));
    let files = world.resource::<ProjectFiles>();
    let paths = files.read_files().into_iter().map(|file| file.path);
    let paths = paths.filter(|file| is_material_file(world, file));
    let uses_it = |file: &String| {
        let text = std::fs::read_to_string(files.place(file)).unwrap_or_default();
        text.contains("ShaderMaterial") && text.contains(&quoted)
    };
    let paths = paths.filter(uses_it).collect::<Vec<_>>();
    paths
        .into_iter()
        .find_map(|path| {
            let place = super::operations::open_file(world, &path).ok()?;
            settings_at(world, &place).filter(|settings| !settings.is_empty())
        })
        .unwrap_or_default()
}
