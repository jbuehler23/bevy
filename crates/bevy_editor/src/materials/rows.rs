use alloc::{
    borrow::ToOwned,
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::PropagateOver;
use bevy_ecs::prelude::*;
use bevy_feathers::{
    constants::{
        fonts,
        icons::{CHEVRON_DOWN, CHEVRON_RIGHT},
        size,
    },
    controls::{
        list_rows_from_strings, ButtonVariant, ColorInputValue, FeathersCheckbox,
        FeathersColorInput, FeathersDisclosureToggle, FeathersNumberInput, FeathersSelect,
        FeathersSlider, FeathersTextInput, FeathersTextInputContainer, FeathersToolButton,
        HardLimit, NumberInputPrecision, NumberInputShift, NumberInputStep, OptionIndex,
    },
    display::{icon, label},
    theme::{ThemeBackgroundColor, ThemeBorderColor, ThemeTextColor, ThemedText},
    tokens,
};
use bevy_input::{
    keyboard::{KeyCode, KeyboardInput},
    ButtonState,
};
use bevy_input_focus::{FocusLost, FocusedInput};
use bevy_inspector::{
    details_panel::{FieldEdit, FieldEntry, FieldValue, InspectorAsset, InspectorField},
    entity_tree::InspectorUi,
    icons,
    operation_tooltip::{described_tooltip, TooltipParts},
    InspectorSource,
};
use bevy_log::warn;
use bevy_operations::prelude::*;
use bevy_picking::{events::PointerClick, pointer::PointerButton};
use bevy_scene::prelude::*;
use bevy_scene_document::{edit_scene, SceneEdit};
use bevy_text::{
    EditableText, FontSourceTemplate, FontWeight, LineBreak, TextEditChange, TextFont, TextLayout,
};
use bevy_ui::{
    px, widget::Text, AlignItems, Checked, Display, FlexDirection, Node, Overflow, UiRect, Val,
};
use bevy_ui_widgets::{
    popover::PopoverSide, Activate, NumericRange, NumericValue, SliderPrecision, SliderValue,
    ToggleChecked, ValueChange,
};

use super::{
    panel::{Edited, MaterialPanel, OpenSections},
    sections::{
        transform_of, EnteredTransform, Row, RowValue, Section, TextureTransform, TransformPart,
    },
    settings::{change_setting, open_key, reset_setting, texture_path, PartKind, SettingPart},
    textures::repeat_images,
};
use crate::{
    files::{fill_symbol, texture_button, FieldOf, SetAsset},
    scene::{component_of_key, details_groups, end_gesture, label_of, write},
};

const LABEL_WIDTH: f32 = 96.0;
const TEXTURE_SIZE: f32 = 22.0;
/// The width of the number beside a slider.
const NUMBER_WIDTH: f32 = 48.0;

/// What a control of a row changes.
#[derive(Component, Clone, Debug)]
pub(super) struct Control {
    place: Edited,
    target: Target,
    /// What the control shows.
    value: FieldValue,
}

#[derive(Clone, Debug, PartialEq)]
enum Target {
    Field(String),
    Transform(TransformPart, usize),
    /// A setting of a shader, and the axis of a vector.
    Setting(SettingPart, Option<usize>),
}

fn target_of(row: &Row, entry: &FieldEntry, axis: Option<usize>) -> Target {
    match &row.setting {
        Some(part) => Target::Setting(part.clone(), axis),
        None => Target::Field(entry.path.clone()),
    }
}

/// The button that opens the rows for how a setting is shown.
#[derive(Component, Clone, Debug)]
pub(super) struct LookButton(SettingPart);

/// The button that chooses the image for a texture of the shader.
#[derive(Component, Clone, Debug)]
pub(super) struct TextureButton(Edited, SettingPart);

/// The widgets of a row.
#[derive(Debug)]
struct ShownRow {
    label: Entity,
    reset: Option<Entity>,
    texture: Option<Entity>,
    name: Option<Entity>,
    controls: Vec<Entity>,
}

/// The sections that the panel shows.
#[derive(Debug, Default)]
pub(super) struct ShownSections {
    place: Option<Edited>,
    sections: Vec<Section>,
    changed: Vec<Vec<bool>>,
    rows: Vec<Vec<ShownRow>>,
}

/// The name of the section that a toggle opens, and the node with its rows.
#[derive(Component, Clone, Debug)]
pub(super) struct SectionToggle(String, Entity);

/// The button that gives the fields of a row their defaults.
#[derive(Component, Clone, Debug)]
pub(super) struct ResetButton(Edited, Row);

/// Spawns `scene` below `parent`.
pub(super) fn add(world: &mut World, parent: Entity, scene: impl Scene) -> Option<Entity> {
    match world.spawn_scene(scene) {
        Ok(mut entity) => {
            entity.insert(ChildOf(parent));
            Some(entity.id())
        }
        Err(error) => {
            warn!("A part of the material panel cannot be shown: {error}");
            None
        }
    }
}

/// A text in the size of the rows.
pub(super) fn small_text(text: impl Into<String>) -> impl Scene {
    bsn! {
        Text(text)
        TextFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: size::SMALL_FONT,
            weight: FontWeight::NORMAL,
        }
        PropagateOver<TextFont>
        ThemeTextColor(tokens::TEXT_MAIN)
    }
}

/// The parts of a row that decide which widgets it has.
fn shape(row: &Row) -> impl PartialEq + use<> {
    let of = |entry: &FieldEntry| match &entry.value {
        FieldValue::Variant { selected, variants } => format!("{selected} {variants:?}"),
        FieldValue::Number(number) => {
            let format = match number {
                NumericValue::F32(_) => "f32",
                NumericValue::F64(_) => "f64",
                NumericValue::I32(_) => "i32",
                NumericValue::I64(_) => "i64",
            };
            format!("{format} {:?}", entry.limit)
        }
        FieldValue::Label(text) => text.clone(),
        value => format!("{:?}", value.kind()),
    };
    let value = match &row.value {
        RowValue::Nothing => String::new(),
        RowValue::Field(entry) => of(entry),
        RowValue::Axes(axes) => axes.iter().map(of).collect(),
        RowValue::Transform(part, _) => format!("{part:?}"),
    };
    let has_reset = row.is_set();
    let has_texture = row.texture.is_some();
    (
        row.label.clone(),
        value,
        has_texture,
        has_reset,
        row.is_indented,
        row.setting.clone(),
    )
}

fn have_same_shape(a: &[Section], b: &[Section]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            let rows = a.rows.iter().zip(&b.rows);
            a.name == b.name
                && a.rows.len() == b.rows.len()
                && rows.into_iter().all(|(a, b)| shape(a) == shape(b))
        })
}

impl ShownSections {
    /// Shows `sections` in `parent`. `changed` are the rows that are not saved.
    pub(super) fn show(
        &mut self,
        world: &mut World,
        parent: Entity,
        place: Option<&Edited>,
        sections: Vec<Section>,
        changed: Vec<Vec<bool>>,
    ) {
        let is_same = self.place.as_ref() == place && have_same_shape(&self.sections, &sections);
        if is_same && self.sections == sections && self.changed == changed {
            return;
        }
        if !is_same {
            world.entity_mut(parent).despawn_children();
            self.rows.clear();
            self.place = place.cloned();
            if let Some(place) = place {
                for section in &sections {
                    self.rows.push(spawn_section(world, parent, place, section));
                }
            }
        }
        for (index, section) in sections.iter().enumerate() {
            for (row, shown) in section
                .rows
                .iter()
                .zip(self.rows.get(index).into_iter().flatten())
            {
                let old = self.sections.get(index).filter(|_| is_same);
                let old = old.and_then(|old| old.rows.iter().find(|old| old.label == row.label));
                if old != Some(row) {
                    shown.fill(world, place, row);
                }
            }
            let changed = changed.get(index).into_iter().flatten();
            for (shown, is_changed) in self.rows.get(index).into_iter().flatten().zip(changed) {
                let color = match is_changed {
                    true => tokens::TEXT_CHANGED,
                    false => tokens::TEXT_MAIN,
                };
                let color = ThemeTextColor(color);
                if world.get::<ThemeTextColor>(shown.label).map(|it| &it.0) != Some(&color.0) {
                    world.entity_mut(shown.label).insert(color);
                }
            }
        }
        self.sections = sections;
        self.changed = changed;
    }
}

fn spawn_section(
    world: &mut World,
    parent: Entity,
    place: &Edited,
    section: &Section,
) -> Vec<ShownRow> {
    let is_open = world.resource::<OpenSections>().is_open(section);
    let card = bsn! {
        InspectorUi
        Node {
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Stretch,
            flex_shrink: 0.0,
            border: px(1),
            border_radius: px(6),
        }
        ThemeBorderColor(tokens::CARD_BORDER)
        ThemeBackgroundColor(tokens::GROUP_BG)
    };
    let Some(card) = add(world, parent, card) else {
        return Vec::new();
    };
    let name = section.name.clone();
    let header = bsn! {
        InspectorUi
        Node {
            align_items: AlignItems::Center,
            column_gap: px(6),
            padding: UiRect::axes(px(8), px(4)),
            min_height: px(26),
        }
        ThemeBackgroundColor(tokens::CARD_HEADER_BG)
        Children [
            @FeathersDisclosureToggle
            on(toggle_section)
            --
            @label(name)
            ThemeTextColor(tokens::GROUP_HEADER_TEXT)
        ]
        on(click_header)
    };
    let header = add(world, card, header);
    let display = if is_open {
        Display::Flex
    } else {
        Display::None
    };
    let body = bsn! {
        InspectorUi
        ThemedText
        Node {
            display: {display},
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Stretch,
            row_gap: px(4),
            padding: UiRect::axes(px(6), px(6)),
        }
    };
    let Some(body) = add(world, card, body) else {
        return Vec::new();
    };
    let toggle = header.and_then(|header| world.get::<Children>(header)?.first().copied());
    if let Some(toggle) = toggle {
        let mut toggle = world.entity_mut(toggle);
        toggle.insert(SectionToggle(section.name.clone(), body));
        if is_open {
            toggle.insert(Checked);
        }
    }
    let has_textures = section.rows.iter().any(|row| row.texture.is_some());
    let parts = section.rows.iter().filter_map(|row| row.setting.as_ref());
    let has_looks = parts.into_iter().any(|part| part.is_open.is_some());
    let rows = section.rows.iter();
    rows.filter_map(|row| spawn_row(world, body, place, row, has_textures, has_looks))
        .collect()
}

fn click_header(
    mut click: On<PointerClick>,
    children: Query<&Children>,
    toggles: Query<(), With<SectionToggle>>,
    mut commands: Commands,
) {
    let mut below = children.iter_descendants(click.entity);
    let toggle = below.find(|entity| toggles.contains(*entity));
    if let Some(toggle) = toggle.filter(|_| click.button == PointerButton::Primary) {
        click.propagate(false);
        commands.trigger(ToggleChecked { entity: toggle });
    }
}

fn toggle_section(
    change: On<ValueChange<bool>>,
    toggles: Query<&SectionToggle>,
    mut nodes: Query<&mut Node>,
    mut panel: ResMut<MaterialPanel>,
    mut commands: Commands,
) {
    let Ok(SectionToggle(name, body)) = toggles.get(change.source) else {
        return;
    };
    panel.open_section(name, change.value);
    if let Ok(mut body) = nodes.get_mut(*body) {
        body.display = match change.value {
            true => Display::Flex,
            false => Display::None,
        };
    }
    let mut toggle = commands.entity(change.source);
    match change.value {
        true => toggle.insert(Checked),
        false => toggle.remove::<Checked>(),
    };
}

fn spawn_row(
    world: &mut World,
    parent: Entity,
    place: &Edited,
    row: &Row,
    has_textures: bool,
    has_looks: bool,
) -> Option<ShownRow> {
    let line = bsn! {
        InspectorUi
        ThemedText
        Node {
            align_items: AlignItems::Center,
            column_gap: px(6),
            min_width: px(0),
            min_height: px(24),
        }
    };
    let line = add(world, parent, line)?;
    let mut texture = None;
    if has_textures {
        let slot = bsn! {
            InspectorUi
            ThemedText
            Node {
                width: px(TEXTURE_SIZE),
                height: px(TEXTURE_SIZE),
                flex_shrink: 0.0,
            }
        };
        let slot = add(world, line, slot)?;
        if let Some(field) = &row.texture {
            let field = InspectorField {
                component: place.component.as_str().into(),
                path: field.field.path.clone(),
            };
            world
                .entity_mut(slot)
                .insert((field, FieldOf(place.entity)));
            texture = Some(slot);
        }
    }
    let indent = if row.is_indented { 10.0 } else { 0.0 };
    let label = bsn! {
        InspectorUi
        ThemedText
        Node {
            width: px(LABEL_WIDTH),
            flex_shrink: 0.0,
            padding: UiRect::left(px(indent)),
            overflow: Overflow::clip_x(),
        }
        Children [
            @small_text(row.label.clone())
        ]
    };
    let cell = add(world, line, label)?;
    let label = *world.get::<Children>(cell)?.first()?;
    let overflow = match &row.value {
        RowValue::Nothing => Overflow::clip_x(),
        _ => Overflow::visible(),
    };
    let value = bsn! {
        InspectorUi
        ThemedText
        Node {
            flex_grow: 1.0,
            flex_basis: px(0),
            min_width: px(0),
            align_items: AlignItems::Center,
            column_gap: px(4),
            overflow: {overflow},
        }
    };
    let value = add(world, line, value)?;
    let mut name = None;
    let mut controls = Vec::new();
    match &row.value {
        RowValue::Nothing if texture.is_some() => {
            let text = bsn! {
                @small_text("")
                TextLayout { linebreak: LineBreak::NoWrap }
                ThemeTextColor(tokens::TEXT_DIM)
            };
            name = add(world, value, text);
        }
        RowValue::Nothing => {
            let part = row.setting.as_ref();
            if let Some(part) = part.filter(|part| part.kind == PartKind::NoTexture) {
                let button = TextureButton(place.clone(), part.clone());
                add(world, value, texture_choice(button));
            }
        }
        RowValue::Field(entry) => {
            let target = target_of(row, entry, None);
            controls = spawn_controls(world, value, place, entry, &target, None);
        }
        RowValue::Axes(axes) => {
            for (axis, entry) in axes.iter().enumerate() {
                let target = target_of(row, entry, Some(axis));
                let found = spawn_controls(world, value, place, entry, &target, Some(axis));
                controls.extend(found);
            }
        }
        RowValue::Transform(part, transform) => {
            for (axis, number) in transform.part(*part).into_iter().enumerate() {
                let entry = FieldEntry {
                    value: FieldValue::Number(NumericValue::F32(number)),
                    ..FieldEntry::text("", String::new())
                };
                let target = Target::Transform(*part, axis);
                let axis = (*part != TransformPart::Angle).then_some(axis);
                controls.extend(spawn_controls(world, value, place, &entry, &target, axis));
            }
        }
    }
    if has_looks {
        let end = add(world, line, row_end())?;
        let part = row.setting.as_ref();
        if let Some(part) = part.filter(|part| part.is_open.is_some()) {
            add(world, end, look_button(part));
        }
    }
    let end = add(world, line, row_end())?;
    let reset = row
        .is_set()
        .then(|| add(world, end, reset_button()))
        .flatten();
    Some(ShownRow {
        label,
        reset,
        texture,
        name,
        controls,
    })
}

/// The place for a button at the end of a row.
fn row_end() -> impl Scene {
    bsn! {
        InspectorUi
        ThemedText
        Node {
            width: px(16),
            flex_shrink: 0.0,
        }
    }
}

fn look_button(part: &SettingPart) -> impl Scene + use<> {
    let tooltip = described_tooltip(PopoverSide::Top, |_, _| TooltipParts {
        label: Some("How It Is Shown".into()),
        description: Some("Chooses between a vector and a color, or a number and a slider".into()),
        ..Default::default()
    });
    let caption = match part.is_open {
        Some(true) => CHEVRON_DOWN,
        _ => CHEVRON_RIGHT,
    };
    let button = LookButton(part.clone());
    bsn! {
        InspectorUi
        @FeathersToolButton {
            @caption: bsn! { @icon(caption) },
            @variant: ButtonVariant::Plain,
        }
        Node {
            width: px(16),
            min_width: px(16),
            height: px(16),
            padding: UiRect::all(px(0)),
        }
        template(move |_| Ok(button.clone()))
        @{tooltip}
        on(toggle_look)
    }
}

fn texture_choice(button: TextureButton) -> impl Scene {
    bsn! {
        InspectorUi
        @FeathersToolButton {
            @caption: bsn! { @small_text("Choose an Image...") },
        }
        template(move |_| Ok(button.clone()))
        on(choose_texture)
    }
}

fn toggle_look(
    activate: On<Activate>,
    buttons: Query<&LookButton>,
    mut panel: ResMut<MaterialPanel>,
) {
    if let Ok(LookButton(part)) = buttons.get(activate.event_target()) {
        panel.open_section(&open_key(&part.name), part.is_open != Some(true));
    }
}

fn choose_texture(activate: On<Activate>, buttons: Query<&TextureButton>, mut commands: Commands) {
    let Ok(TextureButton(place, part)) = buttons.get(activate.event_target()).cloned() else {
        return;
    };
    commands.queue(move |world: &mut World| {
        end_gesture(world);
        let field = texture_path(&part.name);
        let args = SetAsset::args(place.component, field).with("entity", place.entity);
        if let Err(error) = world.run_operation_by_id_with(SetAsset::ID, args) {
            warn!("The images cannot be listed: {error}");
        }
    });
}

fn reset_button() -> impl Scene {
    let tooltip = described_tooltip(PopoverSide::Top, |_, _| TooltipParts {
        label: Some("Reset to default".into()),
        description: Some("Gives the field the value that it starts with".into()),
        ..Default::default()
    });
    bsn! {
        InspectorUi
        @FeathersToolButton {
            @caption: bsn! { @icon(icons::ROTATE) },
            @variant: ButtonVariant::Plain,
        }
        Node {
            width: px(16),
            min_width: px(16),
            height: px(16),
            padding: UiRect::all(px(0)),
        }
        @{tooltip}
        on(reset_row)
    }
}

/// Spawns the widgets that show and change the value of `entry`.
fn spawn_controls(
    world: &mut World,
    parent: Entity,
    place: &Edited,
    entry: &FieldEntry,
    target: &Target,
    axis: Option<usize>,
) -> Vec<Entity> {
    let mut controls = Vec::new();
    match &entry.value {
        _ if entry.annotations.read_only && !matches!(target, Target::Transform(..)) => {
            if let FieldValue::Label(text) | FieldValue::Text(text) = &entry.value {
                add(world, parent, small_text(text.clone()));
            }
        }
        FieldValue::Bool(_) => {
            controls.extend(add(
                world,
                parent,
                bsn! { @FeathersCheckbox on(bool_changed) },
            ));
        }
        FieldValue::Number(_) => {
            let range = entry
                .limit
                .as_ref()
                .and_then(|limit| slider_range(limit, target))
                .filter(|_| axis.is_none());
            if let Some((min, max)) = range {
                let slider = bsn! {
                    @FeathersSlider {
                        @min: {min},
                        @max: {max},
                    }
                    Node {
                        flex_grow: 1.0,
                        flex_basis: px(0),
                        min_width: px(0),
                    }
                    SliderPrecision(3)
                    on(slider_changed)
                };
                let slider = add(world, parent, slider);
                let text =
                    slider.and_then(|slider| world.get::<Children>(slider)?.first().copied());
                if let Some(mut text) = text.and_then(|text| world.get_mut::<Node>(text)) {
                    text.display = Display::None;
                }
                controls.extend(slider);
            }
            let grow = if range.is_some() { 0.0_f32 } else { 1.0 };
            let width = if range.is_some() {
                px(NUMBER_WIDTH)
            } else {
                Val::Auto
            };
            let basis = if range.is_some() { Val::Auto } else { px(0) };
            let name = axis.and_then(|axis| ["X", "Y", "Z", "W"].get(axis).copied());
            let sigil = match axis {
                Some(0) => tokens::TEXT_INPUT_X_AXIS,
                Some(1) => tokens::TEXT_INPUT_Y_AXIS,
                Some(2) => tokens::TEXT_INPUT_Z_AXIS,
                _ => tokens::TEXT_INPUT_LABEL_BG,
            };
            let input = bsn! {
                @FeathersNumberInput {
                    @label_text: {name},
                    @sigil_color: {sigil},
                }
                Node {
                    width: {width},
                    flex_grow: {grow},
                    flex_basis: {basis},
                    min_width: px(0),
                }
                on(f32_changed)
                on(f64_changed)
                on(i32_changed)
                on(i64_changed)
            };
            if let Some(input) = add(world, parent, input) {
                let mut input = world.entity_mut(input);
                if let Some(limit) = &entry.limit {
                    input.insert(HardLimit(limit.clone()));
                }
                let step = match target {
                    Target::Transform(TransformPart::Angle, _) => Some(1.0),
                    Target::Transform(..) => Some(0.1),
                    _ => entry.annotations.step,
                };
                if let Some(step) = step {
                    input.insert(NumberInputStep(step));
                }
                let precision = match target {
                    Target::Transform(..) => Some(3),
                    _ => entry.annotations.precision,
                };
                if let Some(precision) = precision {
                    input.insert(NumberInputPrecision(precision));
                }
                controls.push(input.id());
            }
        }
        FieldValue::Color(_) => {
            let input = bsn! {
                @FeathersColorInput
                Node {
                    flex_grow: 1.0,
                }
                on(color_changed)
            };
            controls.extend(add(world, parent, input));
        }
        FieldValue::Variant { variants, selected } => {
            let labels = variants.iter();
            let labels = labels.map(|name| entry.annotations.variant_label(name).to_string());
            let options = list_rows_from_strings(labels.collect::<Vec<_>>(), Some(*selected));
            let select = bsn! {
                @FeathersSelect {
                    @options: {options},
                }
                Node {
                    flex_grow: 1.0,
                    flex_basis: px(0),
                    min_width: px(0),
                }
                on(variant_changed)
            };
            controls.extend(add(world, parent, select));
        }
        FieldValue::Text(_) => {
            let input = bsn! {
                @FeathersTextInputContainer
                Node {
                    flex_grow: 1.0,
                    min_width: px(0),
                }
                Children [
                    @FeathersTextInput
                    on(text_changed)
                ]
            };
            let input = add(world, parent, input);
            controls.extend(input.and_then(|input| world.get::<Children>(input)?.first().copied()));
        }
        FieldValue::Asset { .. } => {
            let node = bsn! {
                InspectorUi
                ThemedText
                Node {
                    flex_grow: 1.0,
                    min_width: px(0),
                }
            };
            if let Some(node) = add(world, parent, node) {
                let field = InspectorField {
                    component: place.component.as_str().into(),
                    path: entry.path.clone(),
                };
                world
                    .entity_mut(node)
                    .insert((field, FieldOf(place.entity)));
                controls.push(node);
            }
        }
        FieldValue::Rotation(_) => {}
        FieldValue::Label(text) => {
            let text = bsn! {
                @small_text(text.clone())
                ThemeTextColor(tokens::TEXT_DIM)
            };
            add(world, parent, text);
        }
    }
    for control in &controls {
        world.entity_mut(*control).insert(Control {
            place: place.clone(),
            target: target.clone(),
            value: entry.value.clone(),
        });
    }
    controls
}

fn slider_range(limit: &NumericRange, target: &Target) -> Option<(f32, f32)> {
    let NumericRange::F32(range) = limit else {
        return None;
    };
    let (min, max) = (*range.start(), *range.end());
    let is_wanted = matches!(target, Target::Setting(..)) || max - min <= 100.0;
    (min.is_finite() && max.is_finite() && is_wanted).then_some((min, max))
}

fn asset_of(entry: &FieldEntry) -> Option<InspectorAsset> {
    let FieldValue::Asset {
        asset_type,
        path,
        value,
    } = &entry.value
    else {
        return None;
    };
    Some(InspectorAsset {
        value: value.clone(),
        asset_type: asset_type.clone(),
        path: path.clone(),
        mixed: false,
    })
}

impl ShownRow {
    /// Shows the values of `row`.
    fn fill(&self, world: &mut World, place: Option<&Edited>, row: &Row) {
        if let (Some(reset), Some(place)) = (self.reset, place) {
            let button = ResetButton(place.clone(), row.clone());
            world.entity_mut(reset).insert(button);
        }
        let texture = row.texture.as_ref();
        let asset = texture.and_then(|texture| asset_of(&texture.field));
        if let (Some(slot), Some(asset), Some(place)) = (self.texture, asset, place) {
            let path = asset.path.clone().or_else(|| asset.value.clone());
            if let Some(name) = self.name {
                let text = path.as_deref().map_or("None", crate::files::name_of);
                if let Some(mut shown) = world.get_mut::<Text>(name) {
                    shown.0 = text.to_owned();
                }
            }
            let is_shown = world
                .get::<InspectorAsset>(slot)
                .is_some_and(|shown| shown.path == asset.path && shown.value == asset.value);
            if !is_shown {
                let asset_path = asset.path.clone();
                let mut node = world.entity_mut(slot);
                node.insert(asset).despawn_children();
                let field = node.get::<InspectorField>().map(|field| field.path.clone());
                let button = texture_button(slot, place.entity, &place.component, field);
                if let Some(button) = add(world, slot, button)
                    && let Some(path) = asset_path
                {
                    fill_symbol(world, button, &path);
                }
            }
        }
        let mut values = Vec::new();
        match &row.value {
            RowValue::Nothing => {}
            RowValue::Field(entry) => {
                let count = self.controls.len();
                values.extend(core::iter::repeat_n(entry.value.clone(), count));
                if let (Some(asset), Some(node)) = (asset_of(entry), self.controls.first()) {
                    world.entity_mut(*node).insert(asset);
                    crate::files::fill_field(world, *node);
                }
            }
            RowValue::Axes(axes) => values.extend(axes.iter().map(|axis| axis.value.clone())),
            RowValue::Transform(part, transform) => {
                let numbers = transform.part(*part).into_iter();
                values.extend(numbers.map(|number| {
                    let number = (number * 1e4).round() / 1e4;
                    FieldValue::Number(NumericValue::F32(number))
                }));
            }
        }
        for (control, value) in self.controls.iter().zip(values) {
            show_value(world, *control, value);
        }
    }
}

fn show_value(world: &mut World, control: Entity, value: FieldValue) {
    let Ok(mut entity) = world.get_entity_mut(control) else {
        return;
    };
    match &value {
        FieldValue::Bool(true) => {
            entity.insert(Checked);
        }
        FieldValue::Bool(false) => {
            entity.remove::<Checked>();
        }
        FieldValue::Number(number) if entity.contains::<SliderValue>() => {
            entity.insert(SliderValue(number.as_f64() as f32));
        }
        FieldValue::Number(number) => {
            entity.insert(*number);
        }
        FieldValue::Color(color) => {
            entity.insert(ColorInputValue(*color));
        }
        FieldValue::Text(text) => {
            if let Some(mut input) = entity.get_mut::<EditableText>()
                && input.value() != text.as_str()
            {
                *input = EditableText::new(text);
            }
        }
        _ => {}
    }
    if let Some(mut control) = entity.get_mut::<Control>() {
        control.value = value;
    }
}

/// Queues an edit of what the control at `source` is for.
fn change(source: Entity, is_final: bool, value: FieldValue, commands: &mut Commands) {
    commands.queue(move |world: &mut World| {
        let Some(control) = world.get::<Control>(source).cloned() else {
            return;
        };
        if control.value != value {
            if let Some(mut control) = world.get_mut::<Control>(source) {
                control.value = value.clone();
            }
            match control.target {
                Target::Field(path) => {
                    world.trigger(FieldEdit {
                        entity: control.place.entity,
                        source: InspectorSource::Local,
                        component: control.place.component,
                        path,
                        value,
                        others: Vec::new(),
                        is_at_start: false,
                        is_final,
                    });
                    world.flush();
                }
                Target::Setting(part, axis) => {
                    let place = &control.place;
                    if let Err(error) = change_setting(world, place, &part, axis, &value) {
                        warn!("The material was not changed: {error}");
                    }
                }
                Target::Transform(part, axis) => {
                    if let FieldValue::Number(number) = value {
                        let number = number.as_f64() as f32;
                        change_transform(world, &control.place, part, |transform| {
                            transform.set(part, axis, number);
                        });
                        if is_final {
                            let entries = fields_at(world, &control.place);
                            repeat_images(world, &entries);
                        }
                    }
                }
            }
        }
        if is_final {
            end_gesture(world);
        }
    });
}

/// The fields of the material at `place`.
pub(super) fn fields_at(world: &World, place: &Edited) -> Vec<FieldEntry> {
    let groups = details_groups(world, place.entity).into_iter();
    let mut group = groups.filter(|group| *group.key.0 == *place.component);
    group.next().map_or_else(Vec::new, |group| group.fields)
}

/// Changes how the textures of a material are laid on a mesh, as a part of one step for each drag.
pub(super) fn change_transform(
    world: &mut World,
    place: &Edited,
    part: TransformPart,
    change: impl FnOnce(&mut TextureTransform),
) {
    let entries = fields_at(world, place);
    let known = world.resource::<EnteredTransform>().of(place.entity);
    let Some(old) = transform_of(&entries, known) else {
        return;
    };
    let mut new = old.clone();
    change(&mut new);
    let fields = new.fields().into_iter().zip(old.fields());
    let fields = fields.filter(|(new, old)| new != old).map(|(new, _)| new);
    let label = format!("Edit {part:?} of {}", label_of(world, place.entity));
    let gesture = format!("{}.{part:?}", place.component);
    let step = SceneEdit::new(label).in_gesture(place.entity, gesture);
    if let Err(error) = write_fields(world, place, step, fields.collect()) {
        warn!("The material was not changed: {error}");
        return;
    }
    let is_new = new.is_set() && !old.is_set();
    world.resource_mut::<EnteredTransform>().0 = Some((place.entity, new));
    if is_new {
        repeat_images(world, &entries);
    }
}

/// Writes `fields` of a material in one step.
pub(super) fn write_fields(
    world: &mut World,
    place: &Edited,
    step: SceneEdit,
    fields: Vec<(String, FieldValue)>,
) -> Result<(), String> {
    if fields.is_empty() {
        return Ok(());
    }
    edit_scene(world, place.entity, step, |world| {
        let component = component_of_key(world, &place.component)?;
        for (path, value) in &fields {
            if !write(world, place.entity, &component, path, value)? {
                return Err(format!("the value does not fit `{path}`"));
            }
        }
        Ok(())
    })?;
    Ok(())
}

fn bool_changed(event: On<ValueChange<bool>>, mut commands: Commands) {
    change(
        event.source,
        true,
        FieldValue::Bool(event.value),
        &mut commands,
    );
}

fn slider_changed(event: On<ValueChange<f32>>, mut commands: Commands) {
    let value = FieldValue::Number(NumericValue::F32(event.value));
    change(event.source, event.is_final, value, &mut commands);
}

fn f32_changed(event: On<ValueChange<f32>>, mut commands: Commands) {
    let value = FieldValue::Number(NumericValue::F32(event.value));
    change(event.source, event.is_final, value, &mut commands);
}

fn f64_changed(event: On<ValueChange<f64>>, mut commands: Commands) {
    let value = FieldValue::Number(NumericValue::F64(event.value));
    change(event.source, event.is_final, value, &mut commands);
}

fn i32_changed(event: On<ValueChange<i32>>, mut commands: Commands) {
    let value = FieldValue::Number(NumericValue::I32(event.value));
    change(event.source, event.is_final, value, &mut commands);
}

fn i64_changed(event: On<ValueChange<i64>>, mut commands: Commands) {
    let value = FieldValue::Number(NumericValue::I64(event.value));
    change(event.source, event.is_final, value, &mut commands);
}

fn color_changed(event: On<ValueChange<bevy_color::Color>>, mut commands: Commands) {
    change(
        event.source,
        event.is_final,
        FieldValue::Color(event.value),
        &mut commands,
    );
}

fn variant_changed(
    event: On<ValueChange<Entity>>,
    options: Query<&OptionIndex>,
    controls: Query<&Control>,
    mut commands: Commands,
) {
    let option = options.get(event.value);
    let control = controls.get(event.source);
    if let (Ok(option), Ok(control)) = (option, control)
        && let FieldValue::Variant { variants, .. } = &control.value
    {
        let value = FieldValue::Variant {
            variants: variants.clone(),
            selected: option.0,
        };
        change(event.source, true, value, &mut commands);
    }
}

fn text_changed(event: On<TextEditChange>, inputs: Query<&EditableText>, mut commands: Commands) {
    if let Ok(input) = inputs.get(event.event_target()) {
        let value = FieldValue::Text(input.value().to_string());
        change(event.event_target(), false, value, &mut commands);
    }
}

fn reset_row(activate: On<Activate>, buttons: Query<&ResetButton>, mut commands: Commands) {
    let Ok(ResetButton(place, row)) = buttons.get(activate.event_target()).cloned() else {
        return;
    };
    commands.queue(move |world: &mut World| reset(world, &place, &row));
}

/// Gives the fields of `row` their defaults in one step.
pub(super) fn reset(world: &mut World, place: &Edited, row: &Row) {
    end_gesture(world);
    if let Some(part) = &row.setting {
        if let Err(error) = reset_setting(world, place, part) {
            warn!("The material was not changed: {error}");
        }
        return;
    }
    let mut paths = row.paths.clone();
    if let RowValue::Transform(part, transform) = &row.value {
        let mut left = transform.clone();
        left.reset(*part);
        if left.is_set() {
            change_transform(world, place, *part, |transform| transform.reset(*part));
            end_gesture(world);
            return;
        }
    }
    let is_texture_only = matches!(row.value, RowValue::Nothing);
    if let Some(texture) = row.texture.as_ref().filter(|_| is_texture_only) {
        paths = [texture.field.path.clone()].into();
    }
    let label = format!("Reset {} of {}", row.label, label_of(world, place.entity));
    let result = edit_scene(world, place.entity, SceneEdit::new(label), |world| {
        let component = component_of_key(world, &place.component)?;
        for path in &paths {
            bevy_scene_document::reset_scene_field(world, place.entity, &component, path)
                .map_err(|error| error.to_string())?;
        }
        Ok::<_, String>(())
    });
    if let Err(error) = result {
        warn!("The material was not changed: {error}");
    }
}

/// Ends the step of a number that is dragged or typed.
pub(super) fn end_drag(
    shift: On<Remove<NumberInputShift>>,
    controls: Query<(), With<Control>>,
    mut commands: Commands,
) {
    if controls.contains(shift.entity) {
        commands.queue(end_gesture);
    }
}

pub(super) fn end_typing(
    lost: On<FocusLost>,
    controls: Query<(), With<Control>>,
    mut commands: Commands,
) {
    if controls.contains(lost.event_target()) {
        commands.queue(end_gesture);
    }
}

pub(super) fn end_typing_on_enter(
    key: On<FocusedInput<KeyboardInput>>,
    controls: Query<(), With<Control>>,
    mut commands: Commands,
) {
    if controls.contains(key.event_target())
        && key.input.state == ButtonState::Pressed
        && matches!(key.input.key_code, KeyCode::Enter | KeyCode::NumpadEnter)
    {
        commands.queue(end_gesture);
    }
}
