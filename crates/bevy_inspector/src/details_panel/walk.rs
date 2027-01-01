//! The reflection walk that flattens a component value into field entries.

use alloc::{
    borrow::Cow,
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_color::{
    Color, Hsla, Hsva, Hwba, Laba, Lcha, LinearRgba, Okhsla, Okhsva, Okhwba, Oklaba, Oklcha, Srgba,
    Xyza,
};
use bevy_ecs::{entity::Entity, name::Name};
use bevy_feathers::controls::format_number;
use bevy_reflect::{PartialReflect, ReflectFromReflect, ReflectRef, TypeRegistry};
use bevy_remote::schemas::{
    asset_value::AssetValue,
    dynamic::{parts, OpaqueJson},
    index::TypeSchema,
};
use bevy_ui_widgets::{NumericRange, NumericValue};
use bevy_utils::prelude::ShortName;

use super::{
    annotations::{narrowed_limit, FieldAnnotations},
    asset::{asset_of, asset_text},
    items::items_of,
    rotation::{angles_of, shown_angle},
    rows::color_to_hex,
    shown::Shown,
    types::FieldType,
    FieldEntry, FieldItem, FieldMark, FieldMixed, FieldValue, ItemKey, ShownItems, MAX_DEPTH,
};

/// Flattens a reflected component value into the rows the details panel renders.
///
/// `registry` decides which enum variants can be built from defaults and so offered for switching.
pub fn field_entries(value: &dyn PartialReflect, registry: &TypeRegistry) -> Vec<FieldEntry> {
    walk_entries(value, FieldType::Reflected(registry), Shown::FIRST)
}

/// Flattens a value like [`field_entries`]. Its type `schema` is only described, so the value is made
/// of dynamic values, see [`json_to_dynamic`](bevy_remote::schemas::dynamic::json_to_dynamic).
pub fn described_field_entries(
    value: &dyn PartialReflect,
    schema: TypeSchema<'_>,
) -> Vec<FieldEntry> {
    walk_entries(value, FieldType::Described(Some(schema)), Shown::FIRST)
}

/// The row for the field at `path` of `value`, like those of [`field_entries`].
pub fn field_entry(
    value: &dyn PartialReflect,
    path: &str,
    registry: &TypeRegistry,
) -> Option<FieldEntry> {
    entry_at(value, path, FieldType::Reflected(registry))
}

/// The row for the field at `path` of `value`, like those of [`described_field_entries`].
pub fn described_field_entry(
    value: &dyn PartialReflect,
    path: &str,
    schema: TypeSchema<'_>,
) -> Option<FieldEntry> {
    entry_at(value, path, FieldType::Described(Some(schema)))
}

fn entry_at(value: &dyn PartialReflect, path: &str, ty: FieldType<'_>) -> Option<FieldEntry> {
    let entries = walk_entries(value, ty, Shown::To(path));
    entries.into_iter().find(|entry| entry.path == path)
}

/// Whether there is an [`AssetValue`] in `value`, which has none in a value of its own type.
fn has_asset_value(value: &dyn PartialReflect) -> bool {
    value.try_downcast_ref::<AssetValue>().is_some()
        || parts(value).iter().any(|(_, part)| has_asset_value(*part))
}

/// Flattens the parts of `value` that are `shown` into rows like [`field_entries`].
pub(super) fn walk_entries(
    value: &dyn PartialReflect,
    ty: FieldType<'_>,
    shown: Shown<'_>,
) -> Vec<FieldEntry> {
    let concrete = (value.try_as_reflect().is_none() && !has_asset_value(value))
        .then(|| {
            let FieldType::Reflected(registry) = ty else {
                return None;
            };
            let info = value.get_represented_type_info()?;
            registry
                .get_type_data::<ReflectFromReflect>(info.type_id())?
                .from_reflect(value)
        })
        .flatten();
    let value = concrete
        .as_deref()
        .map(PartialReflect::as_partial_reflect)
        .unwrap_or(value);
    let mut walk = Walk {
        shown,
        entries: Vec::new(),
    };
    if let Some(name) = value.try_downcast_ref::<Name>() {
        walk.push(
            String::new(),
            "value".to_string(),
            0,
            FieldValue::Label(name.as_str().to_string()),
            &FieldAnnotations::default(),
        );
        return walk.entries;
    }
    let root = ty.annotations(value);
    let (value, ty, path, annotations) = flatten_newtypes(value, ty, String::new(), root);
    let label = |name: &str| {
        let display_name = annotations.display_name.as_deref();
        display_name.unwrap_or(name).to_string()
    };
    let editable = !annotations.read_only;
    if let Some(asset) = asset_of(value, ty) {
        walk.push(path.clone(), label("value"), 0, asset, &annotations);
        walk.asset_value(value, ty, &path, 0, editable);
    } else if let Some(caption) = ty.caption(value) {
        walk.push(
            path,
            label("value"),
            0,
            FieldValue::Label(caption),
            &annotations,
        );
    } else if let Some(angles) = angles_of(value, ty) {
        walk.push(
            path,
            label("value"),
            0,
            FieldValue::Rotation(angles),
            &annotations,
        );
    } else if let Some(scalar) = scalar_value(value) {
        walk.push_scalar(path, label("value"), 0, value, scalar, &annotations);
    } else if let Some(variant) = ty.variants(value) {
        walk.push_variant(
            path.clone(),
            label("variant"),
            0,
            ty.is_unit_enum(value),
            variant,
            &annotations,
        );
        walk.children(
            value,
            ty,
            &path,
            0,
            editable,
            &annotations,
            &FieldAnnotations::default(),
        );
    } else if let Some(summary) = summary(value) {
        let shown = walk.shown_items(value, &path);
        if !summary.is_empty() {
            walk.push(
                path.clone(),
                label("value"),
                0,
                FieldValue::Label(summary),
                &annotations,
            );
            walk.limit_items(shown);
            walk.offer_items(value, ty);
        }
        walk.children(
            value,
            ty,
            &path,
            0,
            editable,
            &annotations,
            &FieldAnnotations::default(),
        );
    } else {
        walk.push(
            path,
            label("value"),
            0,
            FieldValue::Label(format_fallback(value)),
            &annotations,
        );
    }
    walk.entries
}

/// The state of a walk over a reflected value.
struct Walk<'a> {
    shown: Shown<'a>,
    entries: Vec<FieldEntry>,
}

impl Walk<'_> {
    fn push(
        &mut self,
        path: String,
        label: String,
        depth: usize,
        value: FieldValue,
        annotations: &FieldAnnotations,
    ) {
        self.push_entry(FieldEntry {
            path,
            label,
            depth,
            value,
            mixed: FieldMixed::No,
            limit: None,
            annotations: annotations.clone(),
            unit_enum: false,
            mark: FieldMark::None,
            items: None,
            shown: None,
            item: None,
        });
    }

    /// Adds the row of `variant`, the variants of an enum.
    fn push_variant(
        &mut self,
        path: String,
        label: String,
        depth: usize,
        unit_enum: bool,
        variant: FieldValue,
        annotations: &FieldAnnotations,
    ) {
        self.push_entry(FieldEntry {
            path,
            label,
            depth,
            value: variant,
            mixed: FieldMixed::No,
            limit: None,
            annotations: annotations.clone(),
            unit_enum,
            mark: FieldMark::None,
            items: None,
            shown: None,
            item: None,
        });
    }

    /// Adds the row of `scalar`, the value read from `value`, keeping the range of a number.
    fn push_scalar(
        &mut self,
        path: String,
        label: String,
        depth: usize,
        value: &dyn PartialReflect,
        scalar: FieldValue,
        annotations: &FieldAnnotations,
    ) {
        let limit = match scalar {
            FieldValue::Number(number) => {
                let own = integer_limit(value).filter(|_| annotations.scale.is_none());
                let range = annotations.shown_range();
                let FieldValue::Number(shown) = annotations.shown(FieldValue::Number(number))
                else {
                    return;
                };
                narrowed_limit(own, range.as_ref(), shown)
            }
            _ => None,
        };
        let scalar = annotations.shown(scalar);
        self.push_entry(FieldEntry {
            path,
            label,
            depth,
            value: scalar,
            mixed: FieldMixed::No,
            limit,
            annotations: annotations.clone(),
            unit_enum: false,
            mark: FieldMark::None,
            items: None,
            shown: None,
            item: None,
        });
    }

    fn push_entry(&mut self, entry: FieldEntry) {
        self.entries.push(if entry.annotations.read_only {
            entry.into_read_only()
        } else {
            entry
        });
    }

    /// The items of `value` at `path` that get rows, if it is a list, array, map or set.
    fn shown_items(&self, value: &dyn PartialReflect, path: &str) -> Option<ShownItems> {
        let none = |_: &str| None;
        let is =
            |key: &dyn PartialReflect, text: &str| key_text(key).is_some_and(|key| key == text);
        let (range, len) = match value.reflect_ref() {
            ReflectRef::List(value) => (self.shown.items(path, value.len(), none), value.len()),
            ReflectRef::Array(value) => (self.shown.items(path, value.len(), none), value.len()),
            ReflectRef::Map(value) => {
                let position = |text: &str| value.iter().position(|(key, _)| is(key, text));
                (self.shown.items(path, value.len(), position), value.len())
            }
            ReflectRef::Set(value) => {
                let position = |text: &str| value.iter().position(|item| is(item, text));
                (self.shown.items(path, value.len(), position), value.len())
            }
            _ => return None,
        };
        Some(ShownItems { range, len })
    }

    /// Notes in the last row which items are shown, if some are not.
    fn limit_items(&mut self, shown: Option<ShownItems>) {
        let shown = shown.filter(|shown| shown.range.len() < shown.len);
        if let (Some(entry), Some(shown)) = (self.entries.last_mut(), shown) {
            if let FieldValue::Label(text) = &mut entry.value {
                let ShownItems { range, len } = &shown;
                *text = match range.start {
                    0 => format!("{len} items, the first {} are shown", range.end),
                    start => format!("{len} items, {start} to {} are shown", range.end - 1),
                };
            }
            entry.shown = Some(shown);
        }
    }

    /// Lets items be added to `value`, which has the last row.
    fn offer_items(&mut self, value: &dyn PartialReflect, ty: FieldType<'_>) {
        if let Some(entry) = self.entries.last_mut()
            && !entry.annotations.read_only
        {
            entry.items = items_of(value, ty);
        }
    }

    /// Lets the item that has the row at `row` be removed from the list, map or set at `list`.
    fn offer_item(&mut self, row: usize, list: &str, key: Option<ItemKey>, len: usize) {
        if let Some(entry) = self.entries.get_mut(row) {
            entry.item = key.map(|key| FieldItem {
                list: list.to_string(),
                key,
                len,
            });
        }
    }

    /// Adds the rows of `value`, whose own annotations are `annotations`, filled with those of its
    /// type and then with `inherited`, which also holds whether the value is read-only.
    fn field(
        &mut self,
        value: &dyn PartialReflect,
        ty: FieldType<'_>,
        path: String,
        label: String,
        depth: usize,
        annotations: FieldAnnotations,
        inherited: FieldAnnotations,
    ) {
        let on_target = self.shown.target().is_none_or(|target| {
            target
                .strip_prefix(path.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '[']))
        });
        if !on_target {
            return;
        }
        let flowing = annotations
            .value_constraints()
            .or(inherited.value_constraints());
        let annotations = annotations.or(ty.annotations(value));
        let (value, ty, path, annotations) = flatten_newtypes(value, ty, path, annotations);
        let annotations = annotations.or(inherited);
        let editable = !annotations.read_only;
        let label = annotations
            .display_name
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or(label);

        if depth >= MAX_DEPTH {
            let value = FieldValue::Label("...".to_string());
            self.push(path, label, depth, value, &annotations);
            return;
        }

        if let Some(asset) = asset_of(value, ty) {
            self.push(path.clone(), label, depth, asset, &annotations);
            self.asset_value(value, ty, &path, depth + 1, editable);
            return;
        }

        if let Some(caption) = ty.caption(value) {
            self.push(path, label, depth, FieldValue::Label(caption), &annotations);
            return;
        }

        if let Some(angles) = angles_of(value, ty) {
            let angles = FieldValue::Rotation(angles);
            self.push(path, label, depth, angles, &annotations);
            return;
        }

        if let Some(scalar) = scalar_value(value) {
            self.push_scalar(path, label, depth, value, scalar, &annotations);
            return;
        }

        if let Some(variant) = ty.variants(value) {
            let unit_enum = ty.is_unit_enum(value);
            self.push_variant(path.clone(), label, depth, unit_enum, variant, &annotations);
            self.children(
                value,
                ty,
                &path,
                depth + 1,
                editable,
                &annotations,
                &flowing,
            );
            return;
        }

        let Some(summary) = summary(value) else {
            let value = FieldValue::Label(format_fallback(value));
            self.push(path, label, depth, value, &annotations);
            return;
        };

        let summary = FieldValue::Label(summary);
        let shown = self.shown_items(value, &path);
        self.push(path.clone(), label, depth, summary, &annotations);
        self.limit_items(shown);
        self.offer_items(value, ty);
        self.children(
            value,
            ty,
            &path,
            depth + 1,
            editable,
            &annotations,
            &flowing,
        );
    }

    /// Adds the rows of the value that is in place of an asset if `asset` is an [`AssetValue`].
    fn asset_value(
        &mut self,
        asset: &dyn PartialReflect,
        ty: FieldType<'_>,
        path: &str,
        depth: usize,
        editable: bool,
    ) {
        if ty.optional_handle(asset).is_some()
            && let ReflectRef::Enum(option) = asset.reflect_ref()
        {
            if let Some(held) = option.field_at(0) {
                let ty = ty.field(asset, 0).0;
                self.asset_value(held, ty, &join(path, "0"), depth, editable);
            }
            return;
        }
        let Some(held) = asset.try_downcast_ref::<AssetValue>() else {
            return;
        };
        let (ty, _) = ty.field(asset, 0);
        let (value, path) = (held.value(), join(path, "0"));
        let none = FieldAnnotations::default();
        match value.reflect_ref() {
            ReflectRef::Struct(_) if scalar_value(value).is_none() => {
                let annotations = ty.annotations(value);
                let editable = editable && !annotations.read_only;
                self.children(value, ty, &path, depth, editable, &annotations, &none);
            }
            _ => {
                let inherited = FieldAnnotations {
                    read_only: !editable,
                    ..none.clone()
                };
                self.field(value, ty, path, "value".into(), depth, none, inherited);
            }
        }
    }

    /// Adds the rows of the fields or items of `value`, whose own annotations are `annotations`.
    ///
    /// `flowing` holds the constraints of the fields `value` is nested in, which reach its fields
    /// when all of them hold the same type of number.
    fn children(
        &mut self,
        value: &dyn PartialReflect,
        ty: FieldType<'_>,
        prefix: &str,
        depth: usize,
        editable: bool,
        annotations: &FieldAnnotations,
        flowing: &FieldAnnotations,
    ) {
        let constraints = annotations.value_constraints();
        let read_only = FieldAnnotations {
            read_only: !editable,
            ..FieldAnnotations::default()
        };
        let inherits = *flowing != FieldAnnotations::default() && ty.is_uniform(value);
        let inherited = if inherits {
            FieldAnnotations {
                read_only: !editable,
                ..flowing.clone()
            }
        } else {
            read_only.clone()
        };
        let whole = value;
        let shown = self.shown_items(value, prefix);
        let shown = shown.map(|shown| shown.range).unwrap_or_default();
        match value.reflect_ref() {
            ReflectRef::Struct(value) => {
                for index in 0..value.field_len() {
                    let Some(field) = value.field_at(index) else {
                        continue;
                    };
                    let name = value
                        .name_at(index)
                        .map(ToString::to_string)
                        .unwrap_or_else(|| index.to_string());
                    let (ty, annotations) = ty.field(whole, index);
                    let path = join(prefix, &name);
                    self.field(field, ty, path, name, depth, annotations, inherited.clone());
                }
            }
            ReflectRef::TupleStruct(value) => {
                for (index, field) in value.iter_fields().enumerate() {
                    let name = index.to_string();
                    let (ty, annotations) = ty.field(whole, index);
                    let path = join(prefix, &name);
                    self.field(field, ty, path, name, depth, annotations, inherited.clone());
                }
            }
            ReflectRef::Tuple(value) => {
                for (index, field) in value.iter_fields().enumerate() {
                    let name = index.to_string();
                    let (ty, annotations) = ty.field(whole, index);
                    let path = join(prefix, &name);
                    self.field(field, ty, path, name, depth, annotations, inherited.clone());
                }
            }
            ReflectRef::List(value) => {
                for (index, item) in value.iter().enumerate().take(shown.end).skip(shown.start) {
                    let row = self.entries.len();
                    let path = format!("{prefix}[{index}]");
                    let annotations = constraints.clone();
                    let inherited = read_only.clone();
                    self.field(
                        item,
                        ty.item(),
                        path,
                        index.to_string(),
                        depth,
                        annotations,
                        inherited,
                    );
                    let key = editable.then_some(ItemKey::Index(index));
                    self.offer_item(row, prefix, key, value.len());
                }
            }
            ReflectRef::Array(value) => {
                for (index, item) in value.iter().enumerate().take(shown.end).skip(shown.start) {
                    let path = format!("{prefix}[{index}]");
                    let annotations = constraints.clone();
                    let inherited = read_only.clone();
                    self.field(
                        item,
                        ty.item(),
                        path,
                        index.to_string(),
                        depth,
                        annotations,
                        inherited,
                    );
                }
            }
            ReflectRef::Map(value) => {
                for (index, (key, item)) in
                    value.iter().enumerate().take(shown.end).skip(shown.start)
                {
                    let row = self.entries.len();
                    let path = entry_path(prefix, key, index);
                    let inherited = FieldAnnotations {
                        read_only: !editable || key_access(key).is_none(),
                        ..FieldAnnotations::default()
                    };
                    let annotations = constraints.clone();
                    self.field(
                        item,
                        ty.item(),
                        path,
                        display_value(key),
                        depth,
                        annotations,
                        inherited,
                    );
                    let key = key_text(key).filter(|_| editable).map(ItemKey::Key);
                    self.offer_item(row, prefix, key, value.len());
                }
            }
            ReflectRef::Set(value) => {
                for (index, item) in value.iter().enumerate().take(shown.end).skip(shown.start) {
                    let row = self.entries.len();
                    let path = entry_path(prefix, item, index);
                    let annotations = constraints.clone();
                    let inherited = FieldAnnotations {
                        read_only: true,
                        ..FieldAnnotations::default()
                    };
                    self.field(
                        item,
                        ty.item(),
                        path,
                        index.to_string(),
                        depth,
                        annotations,
                        inherited,
                    );
                    let key = key_text(item).filter(|_| editable).map(ItemKey::Key);
                    self.offer_item(row, prefix, key, value.len());
                }
            }
            ReflectRef::Enum(value) => {
                let is_option = ty.is_option(whole);
                for index in 0..value.field_len() {
                    let Some(field) = value.field_at(index) else {
                        continue;
                    };
                    let name = value
                        .name_at(index)
                        .map(ToString::to_string)
                        .unwrap_or_else(|| index.to_string());
                    let (ty, mut annotations) = ty.field(whole, index);
                    if is_option {
                        annotations = annotations.or(constraints.clone());
                    }
                    let path = join(prefix, &name);
                    self.field(field, ty, path, name, depth, annotations, read_only.clone());
                }
            }
            _ => {}
        }
    }
}

/// The read-only caption form of a field value.
pub(crate) fn read_only(value: FieldValue) -> FieldValue {
    FieldValue::Label(match value {
        FieldValue::Bool(value) => value.to_string(),
        FieldValue::Number(number) => format_number(number),
        FieldValue::Rotation(angles) => {
            let [x, y, z] = angles
                .to_array()
                .map(|angle| format_number(NumericValue::F64(shown_angle(angle))));
            format!("{x}, {y}, {z} degrees")
        }
        FieldValue::Text(text) | FieldValue::Label(text) => text,
        FieldValue::Color(color) => color_to_hex(color),
        FieldValue::Variant { variants, selected } => {
            variants.get(selected).cloned().unwrap_or_default()
        }
        FieldValue::Asset {
            asset_type,
            path,
            value,
        } => asset_text(&asset_type, path, value),
    })
}

/// Follows single-field tuple structs down to their inner value, returning it, its type and path,
/// and `annotations` filled with those of the inner fields and their types.
///
/// This keeps newtypes from adding a nesting level of their own.
fn flatten_newtypes<'v, 't>(
    value: &'v dyn PartialReflect,
    ty: FieldType<'t>,
    mut path: String,
    mut annotations: FieldAnnotations,
) -> (
    &'v dyn PartialReflect,
    FieldType<'t>,
    String,
    FieldAnnotations,
) {
    let (mut value, mut ty) = (value, ty);
    while let ReflectRef::TupleStruct(tuple) = value.reflect_ref() {
        if tuple.field_len() != 1 || value.try_downcast_ref::<AssetValue>().is_some() {
            break;
        }
        let Some(field) = tuple.field(0) else {
            break;
        };
        let (field_type, inner) = ty.field(value, 0);
        annotations = annotations.or(inner).or(field_type.annotations(field));
        path = join(&path, "0");
        value = field;
        ty = field_type;
    }
    (value, ty, path, annotations)
}

/// The caption shown on the row of a container value, or `None` if the value has no fields.
fn summary(value: &dyn PartialReflect) -> Option<String> {
    let items = |len: usize| format!("{len} items");
    Some(match value.reflect_ref() {
        ReflectRef::Struct(_) | ReflectRef::TupleStruct(_) | ReflectRef::Tuple(_) => String::new(),
        ReflectRef::List(value) => items(value.len()),
        ReflectRef::Array(value) => items(value.len()),
        ReflectRef::Map(value) => items(value.len()),
        ReflectRef::Set(value) => items(value.len()),
        ReflectRef::Enum(value) => value.variant_name().to_string(),
        _ => return None,
    })
}

/// Formats a value that has no dedicated widget, preferring the reflected [`Display`] output.
///
/// Opaque types without a [`Display`] implementation fall back to their shortened type path.
///
/// [`Display`]: core::fmt::Display
fn format_fallback(value: &dyn PartialReflect) -> String {
    let displayed = format!("{value}");
    let displayed = if displayed.trim().is_empty() {
        format!("{value:?}")
    } else {
        displayed
    };
    let type_path = value.reflect_type_path();
    if displayed.trim() == format!("Reflect({type_path})") {
        return ShortName(type_path).to_string();
    }
    displayed
}

pub(super) fn join(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}.{name}")
    }
}

/// The path of the map or set entry at `index` with the given key.
///
/// Keys that [`key_access`] cannot express get a `[#index]` placeholder, which keeps the row
/// tracked but never resolves.
fn entry_path(prefix: &str, key: &dyn PartialReflect, index: usize) -> String {
    match key_access(key) {
        Some(access) => format!("{prefix}{access}"),
        None => format!("{prefix}[#{index}]"),
    }
}

/// The [`bevy_reflect::GetPath`] access selecting `key` in a map or set.
///
/// Returns `None` for keys other than strings and primitive integers.
fn key_access(key: &dyn PartialReflect) -> Option<String> {
    key_text(key).map(|key| quoted_key(&key))
}

/// The text of a key that is a string or a primitive integer.
fn key_text(key: &dyn PartialReflect) -> Option<String> {
    if let Some(key) = key.try_downcast_ref::<String>() {
        return Some(key.clone());
    }
    if let Some(key) = key.try_downcast_ref::<Cow<'static, str>>() {
        return Some(key.to_string());
    }
    integer_key(key)
}

fn quoted_key(key: &str) -> String {
    let mut quoted = String::with_capacity(key.len() + 4);
    quoted.push_str("[\"");
    for c in key.chars() {
        if matches!(c, '"' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push_str("\"]");
    quoted
}

fn integer_key(key: &dyn PartialReflect) -> Option<String> {
    macro_rules! integers {
        ($($type:ty),*) => {
            $(
                if let Some(key) = key.try_downcast_ref::<$type>() {
                    return Some(key.to_string());
                }
            )*
        };
    }

    integers!(u8, u16, u32, u64, u128, usize, i8, i16, i32, i64, i128, isize);
    None
}

fn display_value(value: &dyn PartialReflect) -> String {
    format!("{value:?}")
}

pub(super) fn scalar_value(value: &dyn PartialReflect) -> Option<FieldValue> {
    if let Some(value) = value.try_downcast_ref::<bool>() {
        return Some(FieldValue::Bool(*value));
    }
    if let Some(value) = value.try_downcast_ref::<f32>() {
        return Some(FieldValue::Number(NumericValue::F32(*value)));
    }
    if let Some(value) = value.try_downcast_ref::<f64>() {
        return Some(FieldValue::Number(NumericValue::F64(*value)));
    }
    if let Some(value) = integer_value(value) {
        return Some(value);
    }
    if let Some(value) = value.try_downcast_ref::<char>() {
        return Some(FieldValue::Text(value.to_string()));
    }
    if let Some(value) = value.try_downcast_ref::<String>() {
        return Some(FieldValue::Text(value.clone()));
    }
    if let Some(value) = value.try_downcast_ref::<Cow<'static, str>>() {
        return Some(FieldValue::Text(value.to_string()));
    }
    if let Some(value) = value.try_downcast_ref::<&'static str>() {
        return Some(FieldValue::Label(value.to_string()));
    }
    if let Some(value) = value.try_downcast_ref::<Entity>() {
        return Some(FieldValue::Label(value.to_string()));
    }
    if let Some(value) = value.try_downcast_ref::<Color>() {
        return Some(FieldValue::Color(*value));
    }
    if let Some(value) = value.try_downcast_ref::<OpaqueJson>() {
        let text = value.0.as_ref().map(|json| match json.as_str() {
            Some(text) => text.to_string(),
            None => json.to_string(),
        });
        return Some(FieldValue::Label(text.unwrap_or_else(|| "not set".into())));
    }
    color_value(value)
}

fn color_value(value: &dyn PartialReflect) -> Option<FieldValue> {
    macro_rules! color {
        ($($type:ty),*) => {
            $(
                if let Some(value) = value.try_downcast_ref::<$type>() {
                    return Some(FieldValue::Color(Color::from(*value)));
                }
            )*
        };
    }

    color!(
        Srgba, LinearRgba, Hsla, Hsva, Hwba, Laba, Lcha, Oklaba, Oklcha, Xyza, Okhsla, Okhsva,
        Okhwba
    );
    None
}

/// Classifies an integer, falling back to a caption when it does not fit the number input.
fn integer_value(value: &dyn PartialReflect) -> Option<FieldValue> {
    macro_rules! narrow {
        ($($type:ty),*) => {
            $(
                if let Some(value) = value.try_downcast_ref::<$type>() {
                    return Some(FieldValue::Number(NumericValue::I32(i32::from(*value))));
                }
            )*
        };
    }
    macro_rules! wide {
        ($($type:ty),*) => {
            $(
                if let Some(value) = value.try_downcast_ref::<$type>() {
                    return Some(match i64::try_from(*value) {
                        Ok(value) => FieldValue::Number(NumericValue::I64(value)),
                        Err(_) => FieldValue::Label(value.to_string()),
                    });
                }
            )*
        };
    }

    narrow!(i8, i16, i32, u8, u16);
    wide!(i64, i128, isize, u32, u64, u128, usize);
    None
}

/// The range of an integer type that is narrower than the number input showing it.
fn integer_limit(value: &dyn PartialReflect) -> Option<NumericRange> {
    macro_rules! limit {
        ($variant:ident, $repr:ty, $($type:ty),*) => {
            $(
                if value.try_downcast_ref::<$type>().is_some() {
                    return Some(NumericRange::$variant(
                        <$repr>::try_from(<$type>::MIN).unwrap_or(<$repr>::MIN)
                            ..=<$repr>::try_from(<$type>::MAX).unwrap_or(<$repr>::MAX),
                    ));
                }
            )*
        };
    }

    limit!(I32, i32, i8, i16, u8, u16);
    limit!(I64, i64, isize, u32, u64, usize);
    None
}
