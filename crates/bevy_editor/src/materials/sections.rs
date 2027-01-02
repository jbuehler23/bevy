use alloc::{
    borrow::ToOwned,
    boxed::Box,
    string::{String, ToString},
    vec::Vec,
};

use core::f32::consts::{FRAC_PI_2, PI};

use bevy_ecs::prelude::*;
use bevy_inspector::details_panel::{FieldEntry, FieldMark, FieldValue};
use bevy_math::ops;
use bevy_platform::collections::HashMap;
use bevy_ui_widgets::NumericValue;

use super::settings::SettingPart;
use crate::scene::readable_path;

/// The sections that come first and are open at the start.
const FIRST: [&str; 7] = [
    SETTINGS,
    "Surface",
    "Metallic and Roughness",
    "Normal",
    "Occlusion",
    "Emission",
    "Tiling",
];
/// The section for the settings of a shader.
pub(super) const SETTINGS: &str = "Settings";
/// The section for fields without a category.
const OTHER: &str = "Values";

/// The matrix of an [`Affine2`](bevy_math::Affine2) below the path of its field.
const COLUMNS: [&str; 4] = [
    ".matrix2.x_axis.x",
    ".matrix2.x_axis.y",
    ".matrix2.y_axis.x",
    ".matrix2.y_axis.y",
];
const OFFSET: [&str; 2] = [".translation.x", ".translation.y"];

const PARTS: [(&str, TransformPart); 3] = [
    ("Tiling", TransformPart::Tiling),
    ("Offset", TransformPart::Offset),
    ("Rotation", TransformPart::Angle),
];

/// A group of the rows of a material.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Section {
    pub(super) name: String,
    pub(super) rows: Vec<Row>,
}

impl Section {
    pub(super) fn is_open_at_start(&self) -> bool {
        FIRST.contains(&&*self.name) || self.rows.iter().any(Row::is_set)
    }
}

/// A row of the panel.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub(super) label: String,
    /// The fields that the row resets.
    pub(super) paths: Vec<String>,
    pub(super) mark: FieldMark,
    /// The texture that is combined with the value.
    pub(super) texture: Option<Texture>,
    pub(super) value: RowValue,
    pub(super) is_indented: bool,
    /// What the row changes of a setting of a shader.
    pub(super) setting: Option<SettingPart>,
}

/// The tiling as it was entered last, and the material it is for.
#[derive(Resource, Default)]
pub(super) struct EnteredTransform(pub(super) Option<(Entity, TextureTransform)>);

impl EnteredTransform {
    pub(super) fn of(&self, entity: Entity) -> Option<&TextureTransform> {
        let (known, transform) = self.0.as_ref()?;
        (*known == entity).then_some(transform)
    }
}

/// A field for an image that is next to the value it is combined with.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Texture {
    pub(super) field: FieldEntry,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum RowValue {
    /// There is only the label, or nothing but a texture.
    Nothing,
    Field(Box<FieldEntry>),
    /// Numbers that belong together, such as the axes of a vector.
    Axes(Vec<FieldEntry>),
    Transform(TransformPart, TextureTransform),
}

/// How textures are laid on a mesh.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TextureTransform {
    /// The path of the field with the matrix.
    pub(super) path: String,
    pub(super) tiling: [f32; 2],
    pub(super) offset: [f32; 2],
    /// In radians.
    pub(super) angle: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TransformPart {
    Tiling,
    Offset,
    Angle,
}

impl Row {
    pub(super) fn is_set(&self) -> bool {
        let texture = self.texture.as_ref();
        self.mark == FieldMark::Set || texture.is_some_and(|it| it.field.mark == FieldMark::Set)
    }

    /// Whether the row has the words of `filter` in its name or that of its texture.
    pub(super) fn fits(&self, section: &str, filter: &str) -> bool {
        let texture = self.texture.as_ref().map(|texture| &*texture.field.path);
        let texture = texture.map(readable_path).unwrap_or_default();
        let text = alloc::format!("{section} {} {texture}", self.label).to_lowercase();
        let mut words = filter.split_whitespace().map(str::to_lowercase);
        words.all(|word| text.contains(&word))
    }
}

/// The value a field has at `path` in `entries`.
fn number_at(entries: &[FieldEntry], path: &str) -> Option<f32> {
    let entry = entries.iter().find(|entry| entry.path == path)?;
    match entry.value {
        FieldValue::Number(number) => Some(number.as_f64() as f32),
        _ => None,
    }
}

/// How the textures of the material with the fields `entries` are laid on a mesh.
/// It is `known` if that leads to the same matrix, since several tilings and angles do.
pub(super) fn transform_of(
    entries: &[FieldEntry],
    known: Option<&TextureTransform>,
) -> Option<TextureTransform> {
    let mut fields = entries.iter();
    let path = fields.find_map(|entry| entry.path.strip_suffix(COLUMNS[0]))?;
    TextureTransform::read(path, entries, known)
}

/// The tiling and the angle that lead to a matrix with the columns `x` and `y`. A mirrored matrix gets the
/// smaller one of its two angles.
fn split_matrix(x: [f32; 2], y: [f32; 2]) -> ([f32; 2], f32) {
    let (x, y) = (bevy_math::Vec2::from(x), bevy_math::Vec2::from(y));
    let (width, height) = (x.length(), y.length());
    let is_mirrored = x.perp_dot(y) < 0.0;
    let angle = match width > 0.0 {
        true => ops::atan2(x.y, x.x),
        false if height > 0.0 => ops::atan2(-y.x, y.y),
        false => 0.0,
    };
    if !is_mirrored {
        return ([width, height], angle);
    }
    if angle.abs() > FRAC_PI_2 {
        let angle = angle - PI.copysign(angle);
        return ([-width, height], angle);
    }
    ([width, -height], angle)
}

impl TextureTransform {
    /// Whether textures are not laid on the mesh as they are.
    pub(super) fn is_set(&self) -> bool {
        PARTS.iter().any(|(_, part)| !is_default(*part, self))
    }

    fn read(path: &str, entries: &[FieldEntry], known: Option<&Self>) -> Option<Self> {
        let number = |end: &str| number_at(entries, &alloc::format!("{path}{end}"));
        let [xx, xy, yx, yy] = COLUMNS.map(number);
        let (xx, xy, yx, yy) = (xx?, xy?, yx?, yy?);
        let [x, y] = OFFSET.map(number);
        let (x, y) = (x?, y?);
        let known = known.filter(|known| {
            let values = known.numbers().into_iter().zip([xx, xy, yx, yy, x, y]);
            let is_near = |a: f32, b: f32| (a - b).abs() <= 1e-4 * a.abs().max(1.0);
            known.path == path && values.into_iter().all(|(a, b)| is_near(a, b))
        });
        if let Some(known) = known {
            return Some(known.clone());
        }
        let (tiling, angle) = split_matrix([xx, xy], [yx, yy]);
        Some(Self {
            path: path.to_owned(),
            tiling,
            offset: [x, y],
            angle,
        })
    }

    /// The transform that the same fields have in `values`.
    pub(super) fn read_again(&self, values: &HashMap<String, FieldValue>) -> Option<Self> {
        let paths = self.fields().into_iter().map(|(path, _)| path);
        let entries = paths.map(|path| {
            let value = values.get(&path)?.clone();
            let mut entry = FieldEntry::text("", String::new());
            entry.path = path;
            entry.value = value;
            Some(entry)
        });
        Self::read(
            &self.path,
            &entries.collect::<Option<Vec<_>>>()?,
            Some(self),
        )
    }

    /// The columns of the matrix and the offset.
    fn numbers(&self) -> [f32; 6] {
        let transform = bevy_math::Affine2::from_scale_angle_translation(
            self.tiling.into(),
            self.angle,
            self.offset.into(),
        );
        let values = transform.to_cols_array();
        values.map(|value| if value.abs() < 1e-6 { 0.0 } else { value })
    }

    /// The fields of the matrix with their values.
    pub(super) fn fields(&self) -> Vec<(String, FieldValue)> {
        let paths = COLUMNS.into_iter().chain(OFFSET);
        let fields = paths.zip(self.numbers()).map(|(end, value)| {
            let value = FieldValue::Number(NumericValue::F32(value));
            (alloc::format!("{}{end}", self.path), value)
        });
        fields.collect()
    }

    pub(super) fn part(&self, part: TransformPart) -> Vec<f32> {
        match part {
            TransformPart::Tiling => self.tiling.to_vec(),
            TransformPart::Offset => self.offset.to_vec(),
            TransformPart::Angle => [self.angle.to_degrees()].to_vec(),
        }
    }

    pub(super) fn reset(&mut self, part: TransformPart) {
        match part {
            TransformPart::Tiling => self.tiling = [1.0; 2],
            TransformPart::Offset => self.offset = [0.0; 2],
            TransformPart::Angle => self.angle = 0.0,
        }
    }

    pub(super) fn set(&mut self, part: TransformPart, axis: usize, value: f32) {
        match part {
            TransformPart::Tiling => self.tiling[axis] = value,
            TransformPart::Offset => self.offset[axis] = value,
            TransformPart::Angle => self.angle = value.to_radians(),
        }
    }
}

/// The name of a field, the last part of its path.
pub(super) fn field_name(path: &str) -> &str {
    path.rsplit('.').next().unwrap_or(path)
}

/// What the name of a field for a texture starts with, such as `normal_map` for `normal_map_texture`.
pub(super) fn texture_stem(path: &str) -> &str {
    let name = field_name(path);
    name.strip_suffix("_texture").unwrap_or(name)
}

pub(super) fn is_texture(entry: &FieldEntry) -> bool {
    matches!(&entry.value, FieldValue::Asset { asset_type, .. } if asset_type.ends_with("::Image"))
}

fn has_asset(entry: &FieldEntry) -> bool {
    matches!(
        &entry.value,
        FieldValue::Asset { path, value, .. } if path.is_some() || value.is_some()
    )
}

/// Whether `entry` is an asset that is written in place, whose fields start with `next`.
fn is_written_asset(entry: &FieldEntry, next: Option<&FieldEntry>) -> bool {
    let end = next.and_then(|next| next.path.strip_prefix(&*entry.path));
    matches!(&entry.value, FieldValue::Asset { value: Some(_), .. })
        && end.is_some_and(|end| end.starts_with('.'))
}

fn label_of(entry: &FieldEntry) -> String {
    match &entry.annotations.display_name {
        Some(name) => name.to_string(),
        None => readable_path(&entry.path),
    }
}

/// Sorts the fields of a material into sections. Only those that fit `filter` are left.
pub(super) fn sections(
    entries: &[FieldEntry],
    filter: &str,
    known: Option<&TextureTransform>,
) -> Vec<Section> {
    let mut sections = Vec::new();
    add_entries(entries, None, known, &mut sections);
    for section in &mut sections {
        pair_textures(&mut section.rows);
        hide_channels(&mut section.rows);
        section.rows.sort_by_key(|row| row.texture.is_none());
        section.rows.retain(|row| row.fits(&section.name, filter));
    }
    sections.retain(|section| !section.rows.is_empty());
    let place = |section: &Section| FIRST.iter().position(|first| *first == section.name);
    sections.sort_by_key(|section| place(section).unwrap_or(FIRST.len()));
    sections
}

fn section<'a>(sections: &'a mut Vec<Section>, name: &str) -> &'a mut Vec<Row> {
    let index = sections.iter().position(|section| section.name == name);
    let index = index.unwrap_or_else(|| {
        sections.push(Section {
            name: name.to_owned(),
            rows: Vec::new(),
        });
        sections.len() - 1
    });
    &mut sections[index].rows
}

/// Adds the rows of `entries`, whose fields without a category are in the section `above`.
fn add_entries(
    entries: &[FieldEntry],
    above: Option<&str>,
    known: Option<&TextureTransform>,
    sections: &mut Vec<Section>,
) {
    let Some(depth) = entries.first().map(|entry| entry.depth) else {
        return;
    };
    let mut rest = entries;
    while let Some((entry, below)) = rest.split_first() {
        let count = below.iter().take_while(|it| it.depth > entry.depth).count();
        let (fields, after) = below.split_at(count);
        rest = after;
        if is_written_asset(entry, below.first()) {
            continue;
        }
        let category = entry.annotations.category.as_deref().or(above);
        let is_indented = entry.depth > depth || above.is_some() && entry.depth > 0;
        let row = |label: String, value: RowValue| Row {
            label,
            paths: [entry.path.clone()].into(),
            mark: entry.mark,
            texture: None,
            value,
            is_indented,
            setting: None,
        };
        let is_group = matches!(entry.value, FieldValue::Label(_)) && !fields.is_empty();
        if let Some(transform) = TextureTransform::read(&entry.path, fields, known) {
            let rows = section(sections, category.unwrap_or("Tiling"));
            for (label, part) in PARTS {
                let value = RowValue::Transform(part, transform.clone());
                let mark = match is_default(part, &transform) {
                    true => FieldMark::Default,
                    false => FieldMark::Set,
                };
                rows.push(Row {
                    mark,
                    ..row(label.to_owned(), value)
                });
            }
        } else if is_group && fields.iter().any(|it| it.annotations.category.is_some()) {
            add_entries(fields, None, known, sections);
        } else if is_group && above.is_none() && category.is_none() {
            add_entries(fields, Some(&label_of(entry)), known, sections);
        } else if is_group
            && (2..=4).contains(&count)
            && let Some(axes) = axes(fields)
        {
            let rows = section(sections, category.unwrap_or(OTHER));
            rows.push(row(label_of(entry), RowValue::Axes(axes)));
        } else {
            let name = category.unwrap_or(OTHER).to_owned();
            let value = match is_group {
                true => RowValue::Nothing,
                false => RowValue::Field(Box::new(entry.clone())),
            };
            section(sections, &name).push(row(label_of(entry), value));
            if let FieldValue::Variant { variants, selected } = &entry.value
                && let [field] = fields
                && field_name(&field.path).parse::<usize>().is_ok()
            {
                let label = match &*variants[*selected] {
                    "Some" => label_of(entry),
                    variant => variant.to_owned(),
                };
                let mut row = row(label, RowValue::Field(Box::new(field.clone())));
                row.paths = [field.path.clone()].into();
                row.mark = field.mark;
                row.is_indented = true;
                section(sections, &name).push(row);
            } else {
                add_entries(fields, Some(&name), known, sections);
            }
        }
    }
}

pub(super) fn is_default(part: TransformPart, transform: &TextureTransform) -> bool {
    let default = match part {
        TransformPart::Tiling => 1.0,
        TransformPart::Offset | TransformPart::Angle => 0.0,
    };
    let values = transform.part(part).into_iter();
    values
        .map(|value| value - default)
        .all(|it| it.abs() < 1e-5)
}

fn axes(fields: &[FieldEntry]) -> Option<Vec<FieldEntry>> {
    let is_number = |entry: &FieldEntry| matches!(entry.value, FieldValue::Number(_));
    fields.iter().all(is_number).then(|| fields.to_vec())
}

/// Moves each texture to the row of the value that it is combined with. That is a color or a number whose
/// name starts like that of the texture.
fn pair_textures(rows: &mut Vec<Row>) {
    let mut index = 0;
    while index < rows.len() {
        let RowValue::Field(field) = &rows[index].value else {
            index += 1;
            continue;
        };
        if !is_texture(field) {
            index += 1;
            continue;
        }
        let field = field.clone();
        let stem = texture_stem(&field.path).to_owned();
        let parent = |path: &str| path.len() - field_name(path).len();
        let partner = |fits: &dyn Fn(&str) -> bool| {
            rows.iter().position(|row| {
                let RowValue::Field(value) = &row.value else {
                    return false;
                };
                let is_value = matches!(value.value, FieldValue::Number(_) | FieldValue::Color(_));
                let is_near = parent(&value.path) == parent(&field.path);
                is_value && is_near && row.texture.is_none() && fits(field_name(&value.path))
            })
        };
        let first = stem.split('_').next().unwrap_or(&stem);
        let found = partner(&|name| name == stem)
            .or_else(|| partner(&|name| name.starts_with(&stem)))
            .or_else(|| partner(&|name| name == first));
        let texture = Some(Texture { field: *field });
        match found {
            Some(partner) => {
                rows[partner].texture = texture;
                rows.remove(index);
            }
            None => {
                let label = &mut rows[index].label;
                if let Some(short) = label.strip_suffix(" Texture") {
                    *label = short.to_owned();
                }
                rows[index].texture = texture;
                rows[index].value = RowValue::Nothing;
                index += 1;
            }
        }
    }
}

/// Leaves out the choices of the texture coordinates for textures that are not there.
fn hide_channels(rows: &mut Vec<Row>) {
    let textures = rows.iter().filter_map(|row| row.texture.as_ref());
    let textures = textures.map(|texture| {
        let stem = texture_stem(&texture.field.path).to_owned();
        (stem, has_asset(&texture.field))
    });
    let textures = textures.collect::<HashMap<_, _>>();
    rows.retain(|row| {
        let stem = row.paths.first().map(|path| field_name(path));
        let stem = stem.and_then(|name| name.strip_suffix("_channel"));
        let has_texture = stem.and_then(|stem| textures.get(stem)).copied();
        row.mark == FieldMark::Set || has_texture.unwrap_or(true)
    });
}
