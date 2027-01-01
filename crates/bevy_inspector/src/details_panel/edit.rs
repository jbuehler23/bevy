//! Field edits from the details panel widgets, and writing them into the inspected entity.

use core::{any::Any, mem};

use alloc::{
    borrow::Cow,
    string::{String, ToString},
    vec::Vec,
};

use bevy_asset::{AssetPath, AssetServer};
use bevy_color::{
    Color, ColorToComponents, Hsla, Hsva, Hwba, Laba, Lcha, LinearRgba, Okhsla, Okhsva, Okhwba,
    Oklaba, Oklcha, Srgba, Xyza,
};
use bevy_ecs::{
    change_detection::DetectChangesMut,
    component::ComponentInfo,
    entity::Entity,
    event::EntityEvent,
    observer::On,
    reflect::{AppTypeRegistry, ReflectComponent},
    system::{Commands, Query, ResMut},
    world::World,
};
use bevy_feathers::controls::{NumberInputShift, OptionIndex};
use bevy_input::{
    keyboard::{KeyCode, KeyboardInput},
    ButtonState,
};
use bevy_input_focus::{FocusLost, FocusedInput};
use bevy_log::{warn, warn_once};
use bevy_math::DVec3;
use bevy_reflect::{
    enums::{DynamicVariant, VariantInfo},
    prelude::ReflectDefault,
    structs::DynamicStruct,
    tuple::DynamicTuple,
    Access, GetPath, ParsedPath, PartialReflect, Reflect, ReflectPath, ReflectRef, TypeRegistry,
};
use bevy_remote::schemas::index::TypeSchema;
use bevy_text::{EditableText, TextEditChange};
use bevy_ui_widgets::{NumericValue, ValueChange};

use super::{
    annotations::{clamp_to_range, FieldAnnotations},
    asset::{asset_of, write_asset, write_optional_asset},
    rotation::{angles_of, same_angles, shown_angle, write_angles},
    rows::{color_to_hex, replace_text, show_value},
    several::shift_values,
    shown::Shown,
    sync::refresh_details_panel,
    ticks::record_inspector_write,
    types::FieldType,
    walk::{scalar_value, walk_entries},
    ComponentKey, DetailsIndex, FieldEdit, FieldMixed, FieldValue, FieldWidget, InspectorAngle,
    InspectorField,
};
use crate::{InspectorDetails, InspectorSources};

/// Records a widget's new value, writes it back into the widget and emits a [`FieldEdit`] for the
/// entities the panel was built for.
///
/// `value` maps what the widget last showed to the new value, or returns `None` to skip the
/// change. The feathers controls do not update themselves when the user changes them, so the
/// widget only shows the new value once it is written back.
pub(super) fn emit_field_edit(
    widget: Entity,
    is_final: bool,
    value: impl FnOnce(&FieldWidget) -> Option<FieldValue>,
    fields: &Query<&InspectorField>,
    index: &mut DetailsIndex,
    commands: &mut Commands,
) {
    emit_edit(widget, is_final, None, None, value, fields, index, commands);
}

/// Like [`emit_field_edit`], for only the angle around `axis` of a rotation. With a `shift`, the value of
/// each entity is moved by it.
fn emit_edit(
    widget: Entity,
    is_final: bool,
    axis: Option<usize>,
    shift: Option<NumberInputShift>,
    value: impl FnOnce(&FieldWidget) -> Option<FieldValue>,
    fields: &Query<&InspectorField>,
    index: &mut DetailsIndex,
    commands: &mut Commands,
) {
    let Ok(field) = fields.get(widget) else {
        return;
    };
    let Some(selection) = index.selection.clone() else {
        return;
    };
    let Some(stored) = index
        .fields
        .get_mut(&(field.component.clone(), field.path.clone()))
    else {
        return;
    };
    let Some(value) = value(stored) else {
        return;
    };

    let before = mem::replace(&mut stored.value, value.clone());
    if shift.is_none() {
        stored.mixed = match axis {
            Some(axis) => stored.mixed.without_angle(axis),
            None => FieldMixed::No,
        };
    }
    let displayed = stored.clone();
    commands.queue(move |world: &mut World| show_value(world, &displayed));
    let mut edit = FieldEdit {
        entity: selection.entity,
        source: selection.source,
        component: field.component.0.to_string(),
        path: field.path.clone(),
        value,
        others: Vec::new(),
        is_at_start: false,
        is_final,
    };
    match shift {
        Some(shift) => commands.queue(move |world: &mut World| {
            shift_values(world, widget, axis, shift, before, &mut edit);
            world.trigger(edit);
        }),
        None => {
            edit.others = index.values_for_others(&field.component, &field.path, &edit.value, axis);
            commands.trigger(edit);
        }
    }
}

/// Observer that turns a details panel checkbox change into a [`FieldEdit`].
pub(crate) fn inspector_field_bool_changed(
    change: On<ValueChange<bool>>,
    fields: Query<&InspectorField>,
    mut index: ResMut<DetailsIndex>,
    mut commands: Commands,
) {
    let value = FieldValue::Bool(change.value);
    emit_field_edit(
        change.source,
        change.is_final,
        |_| Some(value),
        &fields,
        &mut index,
        &mut commands,
    );
}

macro_rules! number_changed_observer {
    ($name:ident, $number:ty, $variant:ident) => {
        /// Observer that turns a details panel number input change into a [`FieldEdit`].
        pub(crate) fn $name(
            change: On<ValueChange<$number>>,
            fields: Query<&InspectorField>,
            angles: Query<&InspectorAngle>,
            shifts: Query<&NumberInputShift>,
            mut index: ResMut<DetailsIndex>,
            mut commands: Commands,
        ) {
            let value = NumericValue::$variant(change.value);
            let axis = angles.get(change.source).ok().map(|axis| axis.0);
            emit_edit(
                change.source,
                change.is_final,
                axis,
                shifts.get(change.source).ok().copied(),
                |current| match (&current.value, axis) {
                    (FieldValue::Rotation(angles), Some(axis)) => {
                        Some(FieldValue::Rotation(with_angle(*angles, axis, value)))
                    }
                    _ => Some(FieldValue::Number(value)),
                },
                &fields,
                &mut index,
                &mut commands,
            );
        }
    };
}

/// `angles` with `value` as the one at `axis`, unless that is what is shown for it already.
fn with_angle(mut angles: DVec3, axis: usize, value: NumericValue) -> DVec3 {
    let value = value.as_f64();
    if value != shown_angle(angles[axis]) {
        angles[axis] = value;
    }
    angles
}

number_changed_observer!(inspector_field_f32_changed, f32, F32);
number_changed_observer!(inspector_field_f64_changed, f64, F64);
number_changed_observer!(inspector_field_i32_changed, i32, I32);
number_changed_observer!(inspector_field_i64_changed, i64, I64);

/// Observer that turns a details panel text input edit into a [`FieldEdit`].
///
/// Text equal to the value the input last showed is skipped, since it is the panel writing that
/// value into the input. The inputs for a hexadecimal color or the path of an asset are committed by
/// [`inspector_field_text_entered`] and [`inspector_field_text_focus_lost`] instead.
pub(crate) fn inspector_field_text_changed(
    change: On<TextEditChange>,
    texts: Query<&EditableText>,
    fields: Query<&InspectorField>,
    mut index: ResMut<DetailsIndex>,
    mut commands: Commands,
) {
    let widget = change.event_target();
    let Ok(editable) = texts.get(widget) else {
        return;
    };
    let text = editable.value().to_string();
    emit_field_edit(
        widget,
        false,
        |current| match &current.value {
            FieldValue::Text(shown) if *shown == text && current.mixed.is_same() => None,
            FieldValue::Text(_) if text.is_empty() && !current.mixed.is_same() => None,
            FieldValue::Color(_) | FieldValue::Asset { .. } => None,
            _ => Some(FieldValue::Text(text)),
        },
        &fields,
        &mut index,
        &mut commands,
    );
}

/// Observer that commits what is typed into an input for a hexadecimal color or an asset path when Enter
/// is pressed.
pub(crate) fn inspector_field_text_entered(
    key: On<FocusedInput<KeyboardInput>>,
    texts: Query<&EditableText>,
    fields: Query<&InspectorField>,
    mut index: ResMut<DetailsIndex>,
    mut commands: Commands,
) {
    if key.input.state != ButtonState::Pressed
        || !matches!(key.input.key_code, KeyCode::Enter | KeyCode::NumpadEnter)
    {
        return;
    }
    commit_text(
        key.event_target(),
        &texts,
        &fields,
        &mut index,
        &mut commands,
    );
}

/// Observer that commits what is typed into an input for a hexadecimal color or an asset path when it
/// loses focus.
pub(crate) fn inspector_field_text_focus_lost(
    focus_lost: On<FocusLost>,
    texts: Query<&EditableText>,
    fields: Query<&InspectorField>,
    mut index: ResMut<DetailsIndex>,
    mut commands: Commands,
) {
    commit_text(
        focus_lost.event_target(),
        &texts,
        &fields,
        &mut index,
        &mut commands,
    );
}

/// Emits a [`FieldEdit`] for the color or the asset path typed into the input `widget`.
///
/// Text that does not parse, or that names the stored value, is replaced by the text of the stored
/// value.
fn commit_text(
    widget: Entity,
    texts: &Query<&EditableText>,
    fields: &Query<&InspectorField>,
    index: &mut DetailsIndex,
    commands: &mut Commands,
) {
    let Ok(editable) = texts.get(widget) else {
        return;
    };
    let text = editable.value().to_string();
    let mut restore = None;
    emit_field_edit(
        widget,
        true,
        |current| match &current.value {
            _ if text.is_empty() && !current.mixed.is_same() => None,
            FieldValue::Color(stored) => match parse_hex_color(&text) {
                Some(color)
                    if color_to_hex(color) != color_to_hex(*stored) || !current.mixed.is_same() =>
                {
                    edited_color(*stored, color)
                }
                _ => {
                    restore = Some(match current.mixed.is_same() {
                        true => color_to_hex(*stored),
                        false => String::new(),
                    });
                    None
                }
            },
            FieldValue::Asset {
                asset_type,
                path: stored,
                ..
            } => {
                let path = Some(text.trim()).filter(|path| !path.is_empty());
                let is_valid = path.is_none_or(|path| AssetPath::try_parse(path).is_ok());
                let is_same = current.mixed.is_same();
                if !is_valid || (path == stored.as_deref() && is_same) {
                    restore = Some(stored.clone().filter(|_| is_same).unwrap_or_default());
                    return None;
                }
                Some(FieldValue::Asset {
                    asset_type: asset_type.clone(),
                    path: path.map(ToString::to_string),
                    value: None,
                })
            }
            _ => None,
        },
        fields,
        index,
        commands,
    );
    if let Some(text) = restore {
        commands.queue(move |world: &mut World| replace_text(world, Some(widget), &text));
    }
}

/// Observer that turns a details panel color picker change into a [`FieldEdit`].
pub(crate) fn inspector_field_color_changed(
    change: On<ValueChange<Color>>,
    fields: Query<&InspectorField>,
    mut index: ResMut<DetailsIndex>,
    mut commands: Commands,
) {
    let value = change.value;
    emit_field_edit(
        change.source,
        change.is_final,
        |current| match &current.value {
            FieldValue::Color(stored) => edited_color(*stored, value),
            _ => Some(FieldValue::Color(value)),
        },
        &fields,
        &mut index,
        &mut commands,
    );
}

/// The edit replacing `stored` with `color`, logging a warning once if `stored` is outside the
/// `0..=1` range that the color picker and hexadecimal input are limited to.
fn edited_color(stored: Color, color: Color) -> Option<FieldValue> {
    if is_out_of_range(stored) {
        warn_once!("Color values outside 0..=1 are clamped by the inspector color picker");
    }
    Some(FieldValue::Color(color))
}

/// Whether any sRGB channel of `color` is outside `0..=1`, allowing for rounding errors.
pub(super) fn is_out_of_range(color: Color) -> bool {
    const TOLERANCE: f32 = 1e-4;
    Srgba::from(color)
        .to_f32_array()
        .into_iter()
        .any(|channel| !(-TOLERANCE..=1.0 + TOLERANCE).contains(&channel))
}

/// Observer that turns a details panel variant selection into a [`FieldEdit`].
pub(crate) fn inspector_field_variant_changed(
    change: On<ValueChange<Entity>>,
    options: Query<&OptionIndex>,
    fields: Query<&InspectorField>,
    mut index: ResMut<DetailsIndex>,
    mut commands: Commands,
) {
    let Ok(option) = options.get(change.value) else {
        return;
    };
    let selected = option.0;
    emit_field_edit(
        change.source,
        change.is_final,
        |current| match &current.value {
            FieldValue::Variant { variants, .. } => Some(FieldValue::Variant {
                variants: variants.clone(),
                selected,
            }),
            _ => None,
        },
        &fields,
        &mut index,
        &mut commands,
    );
}

/// Observer that writes a [`FieldEdit`] into the component of the inspected entity.
pub(crate) fn apply_field_edit(edit: On<FieldEdit>, mut commands: Commands) {
    let edit = edit.event().clone();
    commands.queue(move |world: &mut World| write_field_edit(world, &edit));
}

/// Writes `edit` into the component of each entity, marking the component changed only if its value
/// changes.
///
/// The details panel is refreshed on the next tick whenever a field does not end up holding the
/// edited value, so that its widget is reverted.
fn write_field_edit(world: &mut World, edit: &FieldEdit) {
    let Some(inspector_sources) = world.get_resource::<InspectorSources>() else {
        return;
    };
    if !inspector_sources.sources.contains(&edit.source) {
        return;
    }
    #[cfg(feature = "remote")]
    if let crate::InspectorSource::Remote(source) = &edit.source {
        crate::remote::write_remote_field(world, source, edit);
        return;
    }
    for (entity, value) in edit.values() {
        if world.get::<InspectorDetails>(entity).is_some() {
            continue;
        }
        let written = change_component(
            world,
            entity,
            &edit.component,
            |target, registry, assets| {
                let ty = FieldType::Reflected(registry);
                let write = write_checked(target, edit, value, ty, assets);
                let is_changed = matches!(write, Some((FieldWrite::Written, _)));
                (is_changed, write)
            },
        );
        if written.flatten().is_some_and(|(_, held)| !held) {
            refresh_details_panel(world);
        }
    }
}

/// Changes a component of an entity of the local world with `change`, which returns whether the
/// component changed and a result.
///
/// Returns `None` if the component cannot be changed.
pub(super) fn change_component<R>(
    world: &mut World,
    entity: Entity,
    component: &str,
    change: impl FnOnce(&mut dyn Reflect, &TypeRegistry, Option<&AssetServer>) -> (bool, R),
) -> Option<R> {
    let registry = world.get_resource::<AppTypeRegistry>()?.clone();
    let registry = registry.read();
    let Some((registration, reflect_component)) = registry
        .get_with_type_path(component)
        .and_then(|registration| Some((registration, registration.data::<ReflectComponent>()?)))
    else {
        warn!("the inspector cannot edit `{component}`");
        return None;
    };
    world.get_entity(entity).ok()?;
    let id = world.components().get_id(registration.type_id());
    let mutable = id
        .and_then(|id| world.components().get_info(id))
        .map(ComponentInfo::mutable);
    if mutable == Some(false) {
        warn!("`{component}` is immutable and cannot be edited");
        return None;
    }

    let assets = world.get_resource::<AssetServer>().cloned();
    let value = mutable.and_then(|_| reflect_component.reflect_mut(world.entity_mut(entity)).ok());
    let Some(mut value) = value else {
        warn!("`{component}` is no longer on the entity");
        refresh_details_panel(world);
        return None;
    };
    let target = value.bypass_change_detection();
    let (is_changed, result) = change(target, &registry, assets.as_ref());
    if is_changed {
        value.set_changed();
        if let Some(id) = id {
            record_inspector_write(world, entity, ComponentKey::from(component), id);
        }
    }
    Some(result)
}

/// Writes `value` into the field of `edit` in `target`, and returns whether the field holds it now. Returns
/// `None` for a read-only field.
fn write_checked(
    target: &mut dyn Reflect,
    edit: &FieldEdit,
    value: &FieldValue,
    ty: FieldType<'_>,
    assets: Option<&AssetServer>,
) -> Option<(FieldWrite, bool)> {
    let annotations = field_annotations(target.as_partial_reflect(), &edit.path, ty);
    if annotations.read_only {
        warn!("`{}` at `{}` is read-only", edit.component, edit.path);
        return None;
    }
    let stored = annotations.stored(value);
    let clamped = clamp_to_range(&stored, annotations.range.as_ref());
    let field = if edit.path.is_empty() {
        Ok(target.as_partial_reflect_mut())
    } else {
        target.reflect_path_mut(edit.path.as_str())
    };
    let (write, held, typing_a_char) = match field {
        Ok(field) => {
            let write = write_any(field, &clamped, ty, assets);
            let held = write != FieldWrite::Rejected && holds_value(field, &stored, ty);
            let typing_a_char =
                matches!(value, FieldValue::Text(_)) && field.try_downcast_ref::<char>().is_some();
            (write, held, typing_a_char)
        }
        Err(_) => (FieldWrite::Rejected, false, false),
    };
    if write == FieldWrite::Rejected && !typing_a_char {
        warn!(
            "the inspector cannot edit `{}` at `{}`",
            edit.component, edit.path
        );
    }
    Some((write, held))
}

/// Whether `field` holds `value`, so that a widget showing `value` is up to date.
fn holds_value(field: &dyn PartialReflect, value: &FieldValue, ty: FieldType<'_>) -> bool {
    let angles = angles_of(field, ty).map(FieldValue::Rotation);
    let held = angles
        .or_else(|| asset_of(field, ty))
        .or_else(|| scalar_value(field));
    held.is_some_and(|current| same_value(value, &current))
}

/// Whether a widget showing `shown` is up to date with a field holding `held`.
///
/// Floats are compared bit for bit so that a NaN equals itself. Colors are compared channel by
/// channel after converting `shown` into the color space of `held`. Angles are up to date as long
/// as they describe the same rotation.
pub(super) fn same_value(shown: &FieldValue, held: &FieldValue) -> bool {
    use FieldValue::{Color, Number, Rotation};
    match (shown, held) {
        (Color(shown), Color(held)) => in_color_space(*shown, *held) == *held,
        (Rotation(shown), Rotation(held)) => same_angles(*shown, *held),
        (Number(NumericValue::F32(shown)), Number(NumericValue::F32(held))) => {
            shown.to_bits() == held.to_bits()
        }
        (Number(NumericValue::F64(shown)), Number(NumericValue::F64(held))) => {
            shown.to_bits() == held.to_bits()
        }
        _ => shown == held,
    }
}

/// Describes the outcome of a field write attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FieldWrite {
    /// The field now holds a new value.
    Written,
    /// The field already held the value, so nothing was written.
    Unchanged,
    /// The value cannot be written into the field.
    Rejected,
}

/// Assigns `value` to `target`, reporting the change based on previous data.
fn assign<T: PartialEq>(target: &mut T, value: T) -> FieldWrite {
    if *target == value {
        FieldWrite::Unchanged
    } else {
        *target = value;
        FieldWrite::Written
    }
}

/// Writes `value` into the field at `path` of `target`, limited to the range the field is annotated
/// with. Returns `false` if the value cannot be written there or the field is read-only. A handle is only
/// written with `assets`, where its asset starts to load.
pub fn write_field(
    target: &mut dyn PartialReflect,
    path: &str,
    value: &FieldValue,
    registry: &TypeRegistry,
    assets: Option<&AssetServer>,
) -> bool {
    write_in(target, path, value, FieldType::Reflected(registry), assets)
}

/// Writes `value` like [`write_field`]. The type of `target` is only described by `schema`, see
/// [`described_field_entries`](super::described_field_entries).
pub fn write_described_field(
    target: &mut dyn PartialReflect,
    path: &str,
    value: &FieldValue,
    schema: TypeSchema<'_>,
) -> bool {
    write_in(
        target,
        path,
        value,
        FieldType::Described(Some(schema)),
        None,
    )
}

fn write_in(
    target: &mut dyn PartialReflect,
    path: &str,
    value: &FieldValue,
    ty: FieldType<'_>,
    assets: Option<&AssetServer>,
) -> bool {
    let annotations = field_annotations(target, path, ty);
    if annotations.read_only {
        return false;
    }
    let value = clamp_to_range(&annotations.stored(value), annotations.range.as_ref());
    let Ok(accesses) = ParsedPath::parse(path) else {
        return false;
    };
    let ty = type_at(target, &accesses, ty);
    let field = accesses.reflect_element_mut(target);
    field.is_ok_and(|field| write_any(field, &value, ty, assets) != FieldWrite::Rejected)
}

fn write_any(
    field: &mut dyn PartialReflect,
    value: &FieldValue,
    ty: FieldType<'_>,
    assets: Option<&AssetServer>,
) -> FieldWrite {
    if let FieldValue::Asset { path, .. } = value
        && let Some(written) = write_optional_asset(field, path.as_deref(), ty, assets)
    {
        return written;
    }
    match (value, ty) {
        (FieldValue::Asset { path, .. }, FieldType::Reflected(registry)) => {
            write_asset(field, path.as_deref(), registry, assets)
        }
        _ => write_field_value(field, value, ty),
    }
}

/// The type of the field at `path` of `target`, which has the type `ty`.
pub(crate) fn type_at<'a>(
    target: &dyn PartialReflect,
    path: &ParsedPath,
    mut ty: FieldType<'a>,
) -> FieldType<'a> {
    let mut parent = target;
    for access in &path.0 {
        let index = match (parent.reflect_ref(), &access.access) {
            (ReflectRef::Struct(parent), Access::Field(name)) => parent.index_of_name(name),
            (ReflectRef::Enum(parent), Access::Field(name)) => parent.index_of(name),
            (_, Access::FieldIndex(index) | Access::TupleIndex(index)) => Some(*index),
            _ => None,
        };
        ty = match index {
            Some(index) => ty.field(parent, index).0,
            None => ty.item(),
        };
        match ParsedPath(alloc::vec![access.clone()]).reflect_element(parent) {
            Ok(field) => parent = field,
            Err(_) => break,
        }
    }
    ty
}

/// The annotations of the field at `path`. One without a row of its own, such as a part of a
/// quaternion, is read-only if the row it is shown in is.
pub(super) fn field_annotations(
    target: &dyn PartialReflect,
    path: &str,
    ty: FieldType<'_>,
) -> FieldAnnotations {
    let Some(entry) = walk_entries(target, ty, Shown::To(path)).pop() else {
        return FieldAnnotations::default();
    };
    if entry.path == path {
        return entry.annotations;
    }
    FieldAnnotations {
        read_only: entry.annotations.read_only && path.starts_with(&entry.path),
        ..Default::default()
    }
}

fn write_field_value(
    field: &mut dyn PartialReflect,
    value: &FieldValue,
    ty: FieldType<'_>,
) -> FieldWrite {
    match value {
        FieldValue::Bool(new) => match field.try_downcast_mut::<bool>() {
            Some(target) => assign(target, *new),
            None => FieldWrite::Rejected,
        },
        FieldValue::Number(number) => write_number_field(field, *number),
        FieldValue::Rotation(angles) => write_angles(field, *angles, ty),
        FieldValue::Text(text) => write_text_field(field, text),
        FieldValue::Color(color) => write_color_field(field, *color),
        FieldValue::Variant { variants, selected } => match variants.get(*selected) {
            Some(name) => write_variant_field(field, name, ty),
            None => FieldWrite::Rejected,
        },
        FieldValue::Asset { path, .. } => match (ty, field.try_downcast_mut::<String>()) {
            (FieldType::Described(Some(ty)), Some(target)) if ty.is_asset_handle() => {
                assign(target, path.clone().unwrap_or_default())
            }
            _ => FieldWrite::Rejected,
        },
        FieldValue::Label(_) => FieldWrite::Rejected,
    }
}

/// Writes text into a string or `char` field, allocating only when the text differs.
///
/// A `char` field takes the last character of the text, so that typing replaces it.
fn write_text_field(field: &mut dyn PartialReflect, text: &str) -> FieldWrite {
    if let Some(target) = field.try_downcast_mut::<String>() {
        if target == text {
            return FieldWrite::Unchanged;
        }
        *target = text.to_string();
        return FieldWrite::Written;
    }
    if let Some(target) = field.try_downcast_mut::<Cow<'static, str>>() {
        if target == text {
            return FieldWrite::Unchanged;
        }
        *target = Cow::Owned(text.to_string());
        return FieldWrite::Written;
    }
    if let Some(target) = field.try_downcast_mut::<char>()
        && let Some(last) = text.chars().last()
    {
        return assign(target, last);
    }
    FieldWrite::Rejected
}

/// Writes a number into a numeric field, rejecting non-finite values and integers outside the
/// field's range.
///
/// Floats are compared bit for bit, so that writing `-0.0` over `0.0` counts as a change.
fn write_number_field(field: &mut dyn PartialReflect, value: NumericValue) -> FieldWrite {
    let float = match value {
        NumericValue::F32(value) => value as f64,
        NumericValue::F64(value) => value,
        NumericValue::I32(value) => value as f64,
        NumericValue::I64(value) => value as f64,
    };
    if !float.is_finite() {
        return FieldWrite::Rejected;
    }
    if let Some(target) = field.try_downcast_mut::<f32>() {
        let narrowed = match value {
            NumericValue::F32(value) => value,
            _ => float as f32,
        };
        if !narrowed.is_finite() {
            return FieldWrite::Rejected;
        }
        return assign_bits(target, narrowed, f32::to_bits);
    }
    if let Some(target) = field.try_downcast_mut::<f64>() {
        return assign_bits(target, float, f64::to_bits);
    }

    let integer = match value {
        NumericValue::I32(value) => i128::from(value),
        NumericValue::I64(value) => i128::from(value),
        _ if float.fract() == 0.0 => float as i128,
        _ => return FieldWrite::Rejected,
    };

    if let Some(target) = field.try_downcast_mut::<i128>() {
        return assign(target, integer);
    }

    macro_rules! write_as {
        ($($type:ty),*) => {
            $(
                if let Some(target) = field.try_downcast_mut::<$type>() {
                    return match <$type>::try_from(integer) {
                        Ok(value) => assign(target, value),
                        Err(_) => FieldWrite::Rejected,
                    };
                }
            )*
        };
    }

    write_as!(i8, i16, i32, i64, isize, u8, u16, u32, u64, u128, usize);
    FieldWrite::Rejected
}

/// Assigns a float to `target`, comparing the `bits` of both values rather than using `PartialEq`.
fn assign_bits<T: Copy, B: PartialEq>(target: &mut T, value: T, bits: fn(T) -> B) -> FieldWrite {
    if bits(*target) == bits(value) {
        FieldWrite::Unchanged
    } else {
        *target = value;
        FieldWrite::Written
    }
}

/// Writes a color into a color field, keeping the field's color space.
fn write_color_field(field: &mut dyn PartialReflect, color: Color) -> FieldWrite {
    if let Some(target) = field.try_downcast_mut::<Color>() {
        let value = in_color_space(color, *target);
        return assign(target, value);
    }

    let writers: [fn(&mut dyn PartialReflect, Color) -> Option<FieldWrite>; 13] = [
        write_color_as::<Srgba>,
        write_color_as::<LinearRgba>,
        write_color_as::<Hsla>,
        write_color_as::<Hsva>,
        write_color_as::<Hwba>,
        write_color_as::<Laba>,
        write_color_as::<Lcha>,
        write_color_as::<Oklaba>,
        write_color_as::<Oklcha>,
        write_color_as::<Xyza>,
        write_color_as::<Okhsla>,
        write_color_as::<Okhsva>,
        write_color_as::<Okhwba>,
    ];
    writers
        .into_iter()
        .find_map(|write| write(field, color))
        .unwrap_or(FieldWrite::Rejected)
}

/// Writes `color` into `field` if it is a `T`.
fn write_color_as<T: From<Color> + PartialEq + Any>(
    field: &mut dyn PartialReflect,
    color: Color,
) -> Option<FieldWrite> {
    field
        .try_downcast_mut::<T>()
        .map(|target| assign(target, T::from(color)))
}

/// Converts `color` into the color space of the `space` variant.
fn in_color_space(color: Color, space: Color) -> Color {
    match space {
        Color::Srgba(_) => Color::Srgba(color.into()),
        Color::LinearRgba(_) => Color::LinearRgba(color.into()),
        Color::Hsla(_) => Color::Hsla(color.into()),
        Color::Hsva(_) => Color::Hsva(color.into()),
        Color::Hwba(_) => Color::Hwba(color.into()),
        Color::Laba(_) => Color::Laba(color.into()),
        Color::Lcha(_) => Color::Lcha(color.into()),
        Color::Oklaba(_) => Color::Oklaba(color.into()),
        Color::Oklcha(_) => Color::Oklcha(color.into()),
        Color::Xyza(_) => Color::Xyza(color.into()),
        Color::Okhsla(_) => Color::Okhsla(color.into()),
        Color::Okhsva(_) => Color::Okhsva(color.into()),
        Color::Okhwba(_) => Color::Okhwba(color.into()),
    }
}

/// Parses a `#RRGGBB` or `#RRGGBBAA` hexadecimal sRGB color.
pub(super) fn parse_hex_color(text: &str) -> Option<Color> {
    let text = text.trim();
    let digits = text.strip_prefix('#').unwrap_or(text);
    if !matches!(digits.len(), 6 | 8) {
        return None;
    }
    Srgba::hex(digits).ok().map(Color::from)
}

/// Switches an enum field to the variant `name`, building any variant fields from their defaults.
fn write_variant_field(
    field: &mut dyn PartialReflect,
    name: &str,
    ty: FieldType<'_>,
) -> FieldWrite {
    let ReflectRef::Enum(current) = field.reflect_ref() else {
        return FieldWrite::Rejected;
    };
    if current.variant_name() == name {
        return FieldWrite::Unchanged;
    }
    let Some(variant) = ty.default_variant(field, name) else {
        return FieldWrite::Rejected;
    };
    match field.try_apply(&variant) {
        Ok(()) => FieldWrite::Written,
        Err(_) => FieldWrite::Rejected,
    }
}

/// The default value of each field of `variant`, or `None` if one of them has none.
pub(super) fn default_fields(
    variant: &VariantInfo,
    registry: &TypeRegistry,
) -> Option<DynamicVariant> {
    let default = |type_id| {
        registry
            .get_type_data::<ReflectDefault>(type_id)
            .map(|default| default.default().into_partial_reflect())
    };
    Some(match variant {
        VariantInfo::Unit(_) => DynamicVariant::Unit,
        VariantInfo::Tuple(info) => {
            let mut tuple = DynamicTuple::default();
            for field in info.iter() {
                tuple.insert_boxed(default(field.type_id())?);
            }
            DynamicVariant::Tuple(tuple)
        }
        VariantInfo::Struct(info) => {
            let mut fields = DynamicStruct::default();
            for field in info.iter() {
                fields.insert_boxed(field.name(), default(field.type_id())?);
            }
            DynamicVariant::Struct(fields)
        }
    })
}

/// Whether every field of `variant` has a registered [`ReflectDefault`].
pub(super) fn has_defaults(variant: &VariantInfo, registry: &TypeRegistry) -> bool {
    let has_default = |type_id| registry.get_type_data::<ReflectDefault>(type_id).is_some();
    match variant {
        VariantInfo::Unit(_) => true,
        VariantInfo::Tuple(info) => info.iter().all(|field| has_default(field.type_id())),
        VariantInfo::Struct(info) => info.iter().all(|field| has_default(field.type_id())),
    }
}
