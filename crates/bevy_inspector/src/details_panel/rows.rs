//! Spawning and updating the field rows and widgets of a component group.

use alloc::{
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::PropagateOver;
use bevy_camera::visibility::Visibility;
use bevy_color::{Color, Srgba};
use bevy_ecs::{
    change_detection::DetectChangesMut,
    component::Component,
    entity::Entity,
    event::EntityEvent,
    hierarchy::{ChildOf, Children},
    observer::On,
    query::With,
    system::{Commands, Query, ResMut},
    world::{EntityWorldMut, World},
};
use bevy_feathers::{
    constants::{fonts, size},
    containers::group,
    controls::{
        list_rows_from_strings, ButtonVariant, ColorInputValue, FeathersButton, FeathersCheckbox,
        FeathersColorInput, FeathersDisclosureToggle, FeathersNumberInput, FeathersSelect,
        FeathersTextInput, FeathersTextInputContainer, HardLimit, NumberInputMixed,
        NumberInputPrecision, NumberInputSnapToStep, NumberInputStep,
    },
    display::caption,
    font_styles::InheritableFont,
    rounded_corners::RoundedCorners,
    theme::{ThemeBorderColor, ThemeTextColor, ThemeToken, ThemedText},
    tokens,
};
use bevy_log::warn;
use bevy_picking::{cursor::EntityCursor, events::PointerClick, pointer::PointerButton};
use bevy_scene::{bsn, on, Scene, WorldSceneExt};
use bevy_text::{
    EditableText, FontSource, FontWeight, LineBreak, Placeholder, TextEdit, TextFont, TextLayout,
};
use bevy_ui::{
    percent, px, widget::Text, AlignItems, Checked, Display, FlexDirection, FlexWrap, Node,
    Overflow, UiRect, Val,
};
use bevy_ui_widgets::{Activate, NumericValue, ToggleChecked, ValueChange};
use bevy_utils::prelude::ShortName;
use bevy_window::SystemCursorIcon;

use super::{
    asset::{show_asset, AssetFieldWidget, InspectorAsset},
    edit::{
        emit_field_edit, inspector_field_bool_changed, inspector_field_color_changed,
        inspector_field_f32_changed, inspector_field_f64_changed, inspector_field_i32_changed,
        inspector_field_i64_changed, inspector_field_text_changed, inspector_field_text_entered,
        inspector_field_text_focus_lost, inspector_field_variant_changed,
    },
    filter::DetailsFilterState,
    items::{spawn_item_buttons, spawn_new_key},
    marks::{spawn_mark, MarkWidget},
    rotation::shown_angle,
    several::forget_values_before,
    shown::{item_rows, spawn_show_items},
    ticks::{UNWRITTEN_BAR, WRITE_BAR_WIDTH},
    walk::join,
    ComponentDetails, ComponentKey, DetailsIndex, FieldAnnotations, FieldEntry, FieldMark,
    FieldValue, FieldWidget, InspectorAngle, InspectorField, InspectorFieldGroupBody,
    InspectorFieldGroupToggle, InspectorSegment, CARD_PADDING, CARD_RADIUS, INDENT,
};
use crate::{column_split::ColumnSplitLeading, entity_tree::InspectorUi};

/// Spawns the rows of `entries` into `container` and tracks their widgets in [`DetailsIndex`].
///
/// The fields of a vector are shown side by side under one label, and the fields of any other
/// struct are grouped in a block of their own. `depth` is the nesting level of the entries spawned
/// directly into `container`, which are not indented.
pub(super) fn spawn_fields(
    world: &mut World,
    container: Entity,
    component: &ComponentDetails,
    entries: &[FieldEntry],
    depth: usize,
) {
    let mut index = 0;
    let mut continued: Vec<(usize, &FieldEntry)> = Vec::new();
    loop {
        while let Some((_, list)) = continued.pop_if(|(end, _)| *end <= index) {
            let padding = row_padding(list.depth.saturating_sub(depth) + 1);
            spawn_show_items(world, container, component, list, false, padding);
        }
        if index >= entries.len() {
            break;
        }
        let entry = &entries[index];
        let end = index + 1 + descendants_of(entry, &entries[index + 1..]);
        let indent = entry.depth.saturating_sub(depth);
        if let FieldValue::Rotation(_) = entry.value {
            spawn_rotation_row(world, container, component, entry, indent);
        } else if let Some(axes) = vector_axes(entry, &entries[index + 1..end]) {
            spawn_vector_row(world, container, component, entry, axes, indent);
        } else if end > index + 1 && entry.value == FieldValue::Label(String::new()) {
            if let Some(body) = spawn_field_group(world, container, component, entry, indent) {
                spawn_fields(
                    world,
                    body,
                    component,
                    &entries[index + 1..end],
                    entry.depth + 1,
                );
            }
        } else {
            spawn_field_row(world, container, component, entry, indent);
            let padding = row_padding(indent + 1);
            spawn_new_key(world, container, component, entry, padding);
            if let Some(shown) = &entry.shown {
                if shown.range.start > 0 {
                    spawn_show_items(world, container, component, entry, true, padding);
                }
                if shown.range.end < shown.len {
                    let following = entries[index + 1..].iter().map(|row| row.path.as_str());
                    let rows = item_rows(&entry.path, following);
                    continued.push((index + 1 + rows, entry));
                }
            }
            index += 1;
            continue;
        }
        index = end;
    }
}

/// Records `entity` as the widget showing `entry` in [`DetailsIndex`].
fn track_widget(
    world: &mut World,
    component: &ComponentDetails,
    entry: &FieldEntry,
    entity: Entity,
    text: Option<Entity>,
    row: Option<Entity>,
    mark: Option<MarkWidget>,
) {
    world.resource_mut::<DetailsIndex>().fields.insert(
        (component.key.clone(), entry.path.clone()),
        FieldWidget {
            entity,
            text,
            row,
            value: entry.value.clone(),
            mixed: entry.mixed,
            mark,
        },
    );
}

/// The width below which the number inputs of a vector wrap to another line, in logical pixels.
const MIN_AXIS_WIDTH: f32 = 60.0;

/// The names of the vector axes, and the color of the strip marking each one.
const AXES: [(&str, ThemeToken); 4] = [
    ("X", tokens::TEXT_INPUT_X_AXIS),
    ("Y", tokens::TEXT_INPUT_Y_AXIS),
    ("Z", tokens::TEXT_INPUT_Z_AXIS),
    ("W", tokens::TEXT_INPUT_W_AXIS),
];

/// How many of `following`, the rows after `entry`, are inside of it.
pub(super) fn descendants_of(entry: &FieldEntry, following: &[FieldEntry]) -> usize {
    let children = following.iter();
    children
        .take_while(|child| child.depth > entry.depth)
        .count()
}

/// The rows of the axes of `entry` if it is a mathematical vector: a struct of two to four editable numbers
/// named `x`, `y`, `z` and `w` in that order.
pub(super) fn vector_axes<'a>(
    entry: &FieldEntry,
    children: &'a [FieldEntry],
) -> Option<&'a [FieldEntry]> {
    let is_axis = |(child, (name, _)): (&FieldEntry, &(&str, ThemeToken))| {
        child.depth == entry.depth + 1
            && child.label.eq_ignore_ascii_case(name)
            && child.path == join(&entry.path, &name.to_ascii_lowercase())
            && matches!(child.value, FieldValue::Number(_))
    };
    (entry.value == FieldValue::Label(String::new())
        && (2..=AXES.len()).contains(&children.len())
        && children.iter().zip(AXES.iter()).all(is_axis))
    .then_some(children)
}

/// The padding of a field row at `indent`, whose right side leaves room between the widgets and
/// the write bar.
fn row_padding(indent: usize) -> UiRect {
    UiRect::left(px(indent as f32 * INDENT)).with_right(px(CARD_PADDING - WRITE_BAR_WIDTH))
}

/// Spawns the label of `entry` above a line for the number inputs of its axes, returning the row, the
/// line and the mark.
fn spawn_axes_row(
    world: &mut World,
    container: Entity,
    component: &ComponentDetails,
    entry: &FieldEntry,
    indent: usize,
) -> (Entity, Entity, Option<MarkWidget>) {
    let row = world
        .spawn((
            InspectorUi,
            ThemedText,
            Node {
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                row_gap: px(2),
                padding: row_padding(indent),
                border: UiRect::right(px(WRITE_BAR_WIDTH)),
                min_width: px(0),
                ..Default::default()
            },
            ThemeBorderColor(UNWRITTEN_BAR),
            ChildOf(container),
        ))
        .id();
    let (_, mark) = spawn_label_line(world, row, component, entry);
    let inputs = world
        .spawn((
            InspectorUi,
            Node {
                display: Display::Flex,
                flex_direction: FlexDirection::Row,
                flex_wrap: FlexWrap::Wrap,
                column_gap: px(6),
                row_gap: px(4),
                min_width: px(0),
                ..Default::default()
            },
            ChildOf(row),
        ))
        .id();
    (row, inputs, mark)
}

/// Spawns the number input for the axis `axis` of a vector or rotation, which edits the field at the
/// path of `entry`.
fn spawn_axis_input(
    world: &mut World,
    inputs: Entity,
    component: &ComponentDetails,
    entry: &FieldEntry,
    axis: usize,
) -> Option<Entity> {
    let (name, sigil) = AXES[axis].clone();
    let input = spawn_number_input(world, inputs, entry, Some(name), sigil)?;
    world.entity_mut(input).insert(InspectorField {
        component: component.key.clone(),
        path: entry.path.clone(),
    });
    if let Some(mut node) = world.get_mut::<Node>(input) {
        node.min_width = px(MIN_AXIS_WIDTH);
    }
    Some(input)
}

/// Spawns the label of the vector `entry` above a number input for each of its `axes`.
fn spawn_vector_row(
    world: &mut World,
    container: Entity,
    component: &ComponentDetails,
    entry: &FieldEntry,
    axes: &[FieldEntry],
    indent: usize,
) {
    let (row, inputs, mark) = spawn_axes_row(world, container, component, entry, indent);
    track_widget(world, component, entry, row, None, None, mark);
    for (axis, axis_entry) in axes.iter().enumerate() {
        let Some(input) = spawn_axis_input(world, inputs, component, axis_entry, axis) else {
            continue;
        };
        let widget = FieldWidget {
            entity: input,
            text: None,
            row: Some(row),
            value: axis_entry.value.clone(),
            mixed: axis_entry.mixed,
            mark: None,
        };
        show_value(world, &widget);
        track_widget(world, component, axis_entry, input, None, Some(row), None);
    }
}

/// Spawns the label of the rotation `entry` above a number input for each of its angles.
fn spawn_rotation_row(
    world: &mut World,
    container: Entity,
    component: &ComponentDetails,
    entry: &FieldEntry,
    indent: usize,
) {
    let (row, inputs, mark) = spawn_axes_row(world, container, component, entry, indent);
    let input = FieldEntry {
        annotations: FieldAnnotations::default(),
        ..entry.clone()
    };
    for axis in 0..3 {
        if let Some(input) = spawn_axis_input(world, inputs, component, &input, axis) {
            world.entity_mut(input).insert((
                InspectorAngle(axis),
                NumberInputStep(1.0),
                NumberInputPrecision(1),
            ));
        }
    }
    let widget = FieldWidget {
        entity: row,
        text: None,
        row: Some(row),
        value: entry.value.clone(),
        mixed: entry.mixed,
        mark,
    };
    show_value(world, &widget);
    track_widget(world, component, entry, row, None, Some(row), mark);
}

/// The component and the path of the field whose name this is.
#[derive(Component, Debug, Clone)]
pub(super) struct FieldName(pub(super) ComponentKey, pub(super) String);

/// The component and the path of the struct field that the toggle of a block is for.
#[derive(Component, Debug, Clone)]
pub(super) struct FieldBlock(ComponentKey, String);

/// Spawns a block grouping the fields of the struct `entry` under a collapsible header, returning the
/// body that holds the fields.
fn spawn_field_group(
    world: &mut World,
    container: Entity,
    component: &ComponentDetails,
    entry: &FieldEntry,
    indent: usize,
) -> Option<Entity> {
    let block = spawn_child_scene(
        world,
        container,
        bsn! {
            InspectorUi
            @group()
            Node {
                padding: {UiRect::all(px(CARD_PADDING)).with_right(px(0))},
                row_gap: px(6),
                border_radius: px(CARD_RADIUS),
                margin: {UiRect::left(px(indent as f32 * INDENT)).with_right(px(CARD_PADDING))},
            }
            ThemedText
        },
    )?;
    let header = world
        .spawn((
            InspectorUi,
            ThemedText,
            Node {
                display: Display::Flex,
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(4),
                padding: UiRect::right(px(CARD_PADDING)),
                min_width: px(0),
                ..Default::default()
            },
            EntityCursor::System(SystemCursorIcon::Pointer),
            ChildOf(block),
        ))
        .observe(toggle_on_header_click)
        .id();
    let toggle = spawn_child_scene(
        world,
        header,
        bsn! {
            InspectorUi
            @FeathersDisclosureToggle
            on(inspector_field_group_toggled)
        },
    )?;
    let label = spawn_row_label(world, header, component, entry, false);
    let mark = spawn_mark(world, header, label, component, entry);
    let items = spawn_item_buttons(world, header, component, entry);
    push_right(world, mark, items);
    track_widget(world, component, entry, block, None, None, mark);
    let body = world
        .spawn((
            InspectorUi,
            InspectorFieldGroupBody,
            ThemedText,
            Node {
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                row_gap: px(6),
                min_width: px(0),
                ..Default::default()
            },
            ChildOf(block),
        ))
        .id();
    let block = FieldBlock(component.key.clone(), entry.path.clone());
    let filter = world.get_resource::<DetailsFilterState>();
    let is_open = filter.is_none_or(|filter| !filter.is_block_closed(&block.0, &block.1));
    let mut toggle = world.entity_mut(toggle);
    toggle.insert((InspectorFieldGroupToggle(body), block));
    if is_open {
        toggle.insert(Checked);
    } else if let Ok(mut body) = world.get_entity_mut(body) {
        body.insert(Visibility::Hidden);
        if let Some(mut node) = body.get_mut::<Node>() {
            node.display = Display::None;
        }
    }
    Some(body)
}

/// Moves the buttons at the end of a line to its right edge.
fn push_right(world: &mut World, mark: Option<MarkWidget>, items: Option<Entity>) {
    let button = mark.and_then(|mark| mark.button).or(items);
    if let Some(mut node) = button.and_then(|button| world.get_mut::<Node>(button)) {
        node.margin = UiRect::left(Val::Auto);
    }
}

/// Observer that flips the disclosure toggle inside a header when the rest of the header is
/// clicked.
pub(super) fn toggle_on_header_click(
    mut click: On<PointerClick>,
    children: Query<&Children>,
    toggles: Query<(), With<FeathersDisclosureToggle>>,
    mut commands: Commands,
) {
    if click.button != PointerButton::Primary {
        return;
    }
    let Some(toggle) = children
        .iter_descendants(click.entity)
        .find(|entity| toggles.contains(*entity))
    else {
        return;
    };
    click.propagate(false);
    commands.trigger(ToggleChecked { entity: toggle });
}

/// Observer that shows or hides the fields of a struct block when its toggle changes, leaving
/// hidden fields out of layout and tab navigation.
pub(crate) fn inspector_field_group_toggled(
    change: On<ValueChange<bool>>,
    toggles: Query<(&InspectorFieldGroupToggle, &FieldBlock)>,
    mut filter: ResMut<DetailsFilterState>,
    mut nodes: Query<(&mut Node, &mut Visibility)>,
    mut commands: Commands,
) {
    let Ok((toggle, block)) = toggles.get(change.source) else {
        return;
    };
    filter.close_block(&block.0, &block.1, !change.value);
    if change.value {
        commands.entity(change.source).insert(Checked);
    } else {
        commands.entity(change.source).remove::<Checked>();
    }
    if let Ok((mut node, mut visibility)) = nodes.get_mut(toggle.0) {
        node.display = if change.value {
            Display::Flex
        } else {
            Display::None
        };
        *visibility = if change.value {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
    }
}

/// Spawns the single-line label of a row into `parent`, inside a leading column that lines up
/// with the [`ColumnSplit`](crate::column_split::ColumnSplit) of the row's group if `leading` is set.
fn spawn_row_label(
    world: &mut World,
    parent: Entity,
    component: &ComponentDetails,
    entry: &FieldEntry,
    leading: bool,
) -> Option<Entity> {
    let node = Node {
        flex_shrink: 0.0,
        overflow: Overflow::clip_x(),
        ..Default::default()
    };
    let cell = match leading {
        true => world.spawn((ColumnSplitLeading, ThemedText, node, ChildOf(parent))),
        false => world.spawn((ThemedText, node, ChildOf(parent))),
    }
    .id();
    let label = spawn_child_scene(world, cell, caption(entry.label.clone()))?;
    world.entity_mut(label).insert((
        FieldName(component.key.clone(), entry.path.clone()),
        TextLayout {
            linebreak: LineBreak::NoWrap,
            ..Default::default()
        },
        TextFont {
            font: FontSource::Families(fonts::SANS.into()),
            font_size: size::FIELD_NAME_FONT,
            weight: FontWeight::NORMAL,
            ..Default::default()
        },
        PropagateOver::<TextFont>::default(),
    ));
    Some(label)
}

/// Spawns the label of `entry` above its widgets in `row`, with the button for its mark at the end
/// of the line.
fn spawn_label_line(
    world: &mut World,
    row: Entity,
    component: &ComponentDetails,
    entry: &FieldEntry,
) -> (Option<Entity>, Option<MarkWidget>) {
    if entry.mark == FieldMark::None && entry.item.is_none() {
        return (spawn_row_label(world, row, component, entry, false), None);
    }
    let line = world
        .spawn((
            InspectorUi,
            ThemedText,
            Node {
                display: Display::Flex,
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                min_width: px(0),
                ..Default::default()
            },
            ChildOf(row),
        ))
        .id();
    let label = spawn_row_label(world, line, component, entry, false);
    let mark = spawn_mark(world, line, label, component, entry);
    let items = spawn_item_buttons(world, line, component, entry);
    push_right(world, mark, items);
    (label, mark)
}

fn spawn_field_row(
    world: &mut World,
    container: Entity,
    component: &ComponentDetails,
    entry: &FieldEntry,
    indent: usize,
) -> Option<()> {
    let stacked = matches!(entry.value, FieldValue::Color(_) | FieldValue::Asset { .. });
    let row = world
        .spawn((
            InspectorUi,
            ThemedText,
            Node {
                display: Display::Flex,
                flex_direction: if stacked {
                    FlexDirection::Column
                } else {
                    FlexDirection::Row
                },
                align_items: if stacked {
                    AlignItems::Stretch
                } else {
                    AlignItems::Center
                },
                column_gap: px(6),
                row_gap: px(2),
                padding: row_padding(indent),
                border: UiRect::right(px(WRITE_BAR_WIDTH)),
                min_width: px(0),
                flex_shrink: 1.0,
                overflow: Overflow::clip_x(),
                ..Default::default()
            },
            ThemeBorderColor(UNWRITTEN_BAR),
            ChildOf(container),
        ))
        .id();

    let line = stacked.then(|| spawn_label_line(world, row, component, entry));
    let label = match line {
        Some((label, _)) => label,
        None => spawn_row_label(world, row, component, entry, true),
    }?;

    let widget = spawn_widget(world, row, entry)?;
    let inputs = match entry.value {
        FieldValue::Bool(_)
        | FieldValue::Number(_)
        | FieldValue::Text(_)
        | FieldValue::Asset { .. }
        | FieldValue::Variant { .. } => [Some(widget.entity), None],
        FieldValue::Color(_) => [Some(widget.entity), widget.text],
        FieldValue::Rotation(_) | FieldValue::Label(_) => [None, None],
    };
    for input in inputs.into_iter().flatten() {
        let Ok(mut entity) = world.get_entity_mut(input) else {
            continue;
        };
        entity.insert(InspectorField {
            component: component.key.clone(),
            path: entry.path.clone(),
        });
    }
    show_value(world, &widget);

    let mark = match line {
        Some((_, mark)) => mark,
        None => {
            let mark = spawn_mark(world, row, Some(label), component, entry);
            spawn_item_buttons(world, row, component, entry);
            mark
        }
    };
    track_widget(
        world,
        component,
        entry,
        widget.entity,
        widget.text,
        Some(row),
        mark,
    );
    Some(())
}

/// Spawns a number input for `entry`, with an axis `label` and `sigil` strip if given.
fn spawn_number_input(
    world: &mut World,
    parent: Entity,
    entry: &FieldEntry,
    label: Option<&'static str>,
    sigil: ThemeToken,
) -> Option<Entity> {
    let unit = entry.annotations.unit.clone();
    let entity = spawn_child_scene(
        world,
        parent,
        bsn! {
            InspectorUi
            @FeathersNumberInput {
                @interior_label_text: {unit},
                @label_text: {label},
                @sigil_color: {sigil},
            }
            on(inspector_field_f32_changed)
            on(inspector_field_f64_changed)
            on(inspector_field_i32_changed)
            on(inspector_field_i64_changed)
            on(forget_values_before)
            Node {
                flex_grow: 1.0,
                flex_basis: px(0),
                min_width: px(0),
            }
        },
    )?;
    if let Some(limit) = &entry.limit {
        world.entity_mut(entity).insert(HardLimit(limit.clone()));
    }
    if let Some(step) = entry.annotations.step {
        world
            .entity_mut(entity)
            .insert((NumberInputStep(step), NumberInputSnapToStep));
    }
    if let Some(precision) = entry.annotations.precision {
        world
            .entity_mut(entity)
            .insert(NumberInputPrecision(precision));
    }
    Some(entity)
}

/// The number of variants an enum with only unit variants needs to show as a segmented control.
const SEGMENTS: core::ops::RangeInclusive<usize> = 2..=3;

/// Spawns a row of buttons, one for each of `labels`, with the `selected` one highlighted.
fn spawn_segmented(
    world: &mut World,
    parent: Entity,
    labels: Vec<String>,
    selected: Option<usize>,
) -> Option<Entity> {
    let entity = world
        .spawn((
            InspectorUi,
            Node {
                display: Display::Flex,
                flex_direction: FlexDirection::Row,
                column_gap: px(1),
                flex_grow: 1.0,
                flex_basis: px(0),
                min_width: px(0),
                ..Default::default()
            },
            ChildOf(parent),
        ))
        .id();
    let last = labels.len().saturating_sub(1);
    for (index, label) in labels.into_iter().enumerate() {
        let corners = match (index == 0, index == last) {
            (true, true) => RoundedCorners::All,
            (true, false) => RoundedCorners::Left,
            (false, true) => RoundedCorners::Right,
            (false, false) => RoundedCorners::None,
        };
        let variant = ButtonVariant::selected(Some(index) == selected);
        let button = spawn_child_scene(
            world,
            entity,
            bsn! {
                InspectorUi
                @FeathersButton {
                    @caption: bsn! {
                        Node {
                            min_width: px(0),
                            overflow: Overflow::clip_x(),
                        }
                        ThemedText
                        Children [
                            @caption(label)
                            TextLayout {
                                linebreak: LineBreak::NoWrap,
                            }
                        ]
                    },
                    @variant: {variant},
                    @corners: {corners},
                }
                InspectorSegment(index)
                Node {
                    flex_grow: 1.0,
                    flex_basis: px(0),
                    min_width: px(0),
                    padding: UiRect::horizontal(px(4)),
                }
                on(inspector_field_segment_activated)
            },
        )?;
        world.entity_mut(button).insert(InheritableFont {
            font: FontSource::Families(fonts::SANS.into()),
            font_size: size::SMALL_FONT,
            weight: FontWeight::NORMAL,
        });
    }
    Some(entity)
}

/// Observer that turns a click on a segment of a segmented variant control into a [`FieldEdit`](super::FieldEdit).
pub(crate) fn inspector_field_segment_activated(
    activate: On<Activate>,
    segments: Query<(&InspectorSegment, &ChildOf)>,
    fields: Query<&InspectorField>,
    mut index: ResMut<DetailsIndex>,
    mut commands: Commands,
) {
    let Ok((segment, child_of)) = segments.get(activate.event_target()) else {
        return;
    };
    let selected = segment.0;
    emit_field_edit(
        child_of.parent(),
        true,
        |current| match &current.value {
            FieldValue::Variant {
                variants,
                selected: shown,
            } if *shown != selected || !current.mixed.is_same() => Some(FieldValue::Variant {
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

fn spawn_widget(world: &mut World, row: Entity, entry: &FieldEntry) -> Option<FieldWidget> {
    let value = &entry.value;
    let entity = match value {
        FieldValue::Bool(_) => spawn_child_scene(
            world,
            row,
            bsn! {
                InspectorUi
                @FeathersCheckbox
                on(inspector_field_bool_changed)
            },
        )?,
        FieldValue::Number(_) => {
            spawn_number_input(world, row, entry, None, tokens::TEXT_INPUT_LABEL_BG)?
        }
        FieldValue::Rotation(_) => return None,
        FieldValue::Text(_) => spawn_text_input(world, row, px(0), 1.0)?,
        FieldValue::Color(_) => {
            let cell = world
                .spawn((
                    InspectorUi,
                    ThemedText,
                    Node {
                        display: Display::Flex,
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: px(6),
                        min_width: px(0),
                        ..Default::default()
                    },
                    ChildOf(row),
                ))
                .id();
            let entity = spawn_child_scene(
                world,
                cell,
                bsn! {
                    InspectorUi
                    @FeathersColorInput
                    on(inspector_field_color_changed)
                },
            )?;
            let text = spawn_text_input(world, cell, px(0), 1.0)?;
            world
                .entity_mut(text)
                .observe(inspector_field_text_entered)
                .observe(inspector_field_text_focus_lost);
            return Some(FieldWidget {
                entity,
                text: Some(text),
                row: Some(row),
                value: value.clone(),
                mixed: entry.mixed,
                mark: None,
            });
        }
        FieldValue::Variant { variants, selected } => {
            let labels: Vec<String> = variants
                .iter()
                .map(|name| entry.annotations.variant_label(name).to_string())
                .collect();
            let selected = entry.mixed.is_same().then_some(*selected);
            if entry.unit_enum && SEGMENTS.contains(&labels.len()) {
                spawn_segmented(world, row, labels, selected)?
            } else {
                let options = list_rows_from_strings(labels, selected);
                spawn_child_scene(
                    world,
                    row,
                    bsn! {
                        InspectorUi
                        @FeathersSelect {
                            @options: {options},
                        }
                        on(inspector_field_variant_changed)
                        Node {
                            flex_grow: 1.0,
                            flex_basis: px(0),
                            min_width: px(0),
                        }
                    },
                )?
            }
        }
        FieldValue::Asset { asset_type, .. } => {
            let node = Node {
                min_width: px(0),
                ..Default::default()
            };
            let node = (InspectorUi, ThemedText, node, ChildOf(row));
            let node = world.spawn(node).id();
            if world.contains_resource::<AssetFieldWidget>() {
                node
            } else {
                let placeholder = Placeholder::new(ShortName(asset_type).to_string());
                let text = spawn_text_input(world, node, px(0), 1.0)?;
                world
                    .entity_mut(text)
                    .insert(placeholder)
                    .observe(inspector_field_text_entered)
                    .observe(inspector_field_text_focus_lost);
                text
            }
        }
        FieldValue::Label(text) => spawn_value_caption(world, row, text.clone())?,
    };
    Some(FieldWidget {
        entity,
        text: None,
        row: Some(row),
        value: value.clone(),
        mixed: entry.mixed,
        mark: None,
    })
}

/// Spawns a text input sized by `width` and `flex_grow`, returning the entity holding its
/// [`EditableText`].
pub(super) fn spawn_text_input(
    world: &mut World,
    parent: Entity,
    width: Val,
    flex_grow: f32,
) -> Option<Entity> {
    let container = spawn_child_scene(
        world,
        parent,
        bsn! {
            InspectorUi
            @FeathersTextInputContainer
            Node {
                width: {width},
                min_width: px(0),
                flex_grow: {flex_grow},
            }
            Children [
                @FeathersTextInput
                on(inspector_field_text_changed)
            ]
        },
    )?;
    descendant_with::<EditableText>(world, container)
}

/// Spawns the caption showing a field value, wrapped so that long values stay inside the panel.
fn spawn_value_caption(world: &mut World, row: Entity, text: String) -> Option<Entity> {
    let entity = spawn_child_scene(world, row, caption(text))?;
    world.entity_mut(entity).insert((
        TextLayout {
            linebreak: LineBreak::AnyCharacter,
            ..Default::default()
        },
        Node {
            min_width: px(0),
            max_width: percent(100),
            flex_basis: px(0),
            flex_grow: 1.0,
            flex_shrink: 1.0,
            ..Default::default()
        },
    ));
    Some(entity)
}

/// Shows the value of `widget`, and whether other selected entities have another one.
///
/// Variant selects are left untouched, since a changed variant respawns its group instead, while
/// segmented variant controls highlight the selected variant.
pub(super) fn show_value(world: &mut World, widget: &FieldWidget) {
    let is_same = widget.mixed.is_same();
    match &widget.value {
        FieldValue::Bool(checked) => {
            let Ok(mut entity) = world.get_entity_mut(widget.entity) else {
                return;
            };
            if *checked {
                entity.insert(Checked);
            } else {
                entity.remove::<Checked>();
            }
            show_mixed_note(world, widget);
        }
        FieldValue::Number(number) => {
            if let Ok(mut entity) = world.get_entity_mut(widget.entity) {
                show_mixed_number(&mut entity, !is_same);
                entity.insert(*number);
            }
        }
        FieldValue::Rotation(angles) => {
            for (input, axis) in angle_inputs(world, widget.entity) {
                let number = NumericValue::F64(shown_angle(angles[axis]));
                let mut input = world.entity_mut(input);
                show_mixed_number(&mut input, widget.mixed.angle(axis));
                if input.get::<NumericValue>() != Some(&number) {
                    input.insert(number);
                }
            }
        }
        FieldValue::Text(text) => show_text(world, Some(widget.entity), text, !is_same, None),
        FieldValue::Color(color) => {
            if let Ok(mut entity) = world.get_entity_mut(widget.entity) {
                entity.insert(ColorInputValue(*color));
            }
            show_text(world, widget.text, &color_to_hex(*color), !is_same, None);
        }
        FieldValue::Variant { selected, .. } => {
            let segments: Vec<Entity> = world
                .get::<Children>(widget.entity)
                .map(|children| children.iter().copied().collect())
                .unwrap_or_default();
            for segment in segments {
                let Some(index) = world
                    .get::<InspectorSegment>(segment)
                    .map(|segment| segment.0)
                else {
                    continue;
                };
                if let Some(mut variant) = world.get_mut::<ButtonVariant>(segment) {
                    variant.set_if_neq(ButtonVariant::selected(is_same && index == *selected));
                }
            }
            show_mixed_note(world, widget);
        }
        FieldValue::Asset {
            asset_type,
            path,
            value,
        } => {
            let asset = InspectorAsset {
                value: value.clone(),
                asset_type: asset_type.clone(),
                path: path.clone(),
                mixed: !is_same,
            };
            show_asset(world, widget.entity, asset);
        }
        FieldValue::Label(text) => {
            let text = match is_same || text.is_empty() {
                true => text.clone(),
                false => "Mixed".to_string(),
            };
            set_text(world, widget.entity, text);
        }
    }
}

fn show_mixed_number(input: &mut EntityWorldMut, mixed: bool) {
    match (mixed, input.contains::<NumberInputMixed>()) {
        (true, false) => {
            input.insert(NumberInputMixed);
        }
        (false, true) => {
            input.remove::<NumberInputMixed>();
        }
        _ => {}
    }
}

/// Shows `text` in a text input. If it is `mixed`, the input is empty and has a hint that says so. Its
/// hint is `hint` otherwise.
pub(super) fn show_text(
    world: &mut World,
    input: Option<Entity>,
    text: &str,
    mixed: bool,
    hint: Option<String>,
) {
    replace_text(world, input, if mixed { "" } else { text });
    let Some(mut input) = input.and_then(|input| world.get_entity_mut(input).ok()) else {
        return;
    };
    match hint.filter(|_| !mixed) {
        Some(hint) => {
            input.insert(Placeholder::new(hint));
        }
        None if mixed => {
            input.insert(Placeholder::new("Mixed"));
        }
        None => {
            input.remove::<Placeholder>();
        }
    }
}

/// The dimmed text behind a widget whose value is not the same for all selected entities.
#[derive(Component, Debug, Default, Clone, Copy)]
pub(super) struct MixedNote;

fn show_mixed_note(world: &mut World, widget: &FieldWidget) {
    let Some(row) = widget.row else {
        return;
    };
    let children = world.get::<Children>(row).into_iter().flatten().copied();
    let children = children.collect::<Vec<_>>();
    let note = children
        .iter()
        .copied()
        .find(|child| world.get::<MixedNote>(*child).is_some());
    match (widget.mixed.is_same(), note) {
        (true, Some(note)) => {
            world.entity_mut(note).despawn();
        }
        (false, None) => {
            let Some(note) = spawn_child_scene(world, row, caption("mixed")) else {
                return;
            };
            world
                .entity_mut(note)
                .insert((MixedNote, ThemeTextColor(tokens::TEXT_DIM)));
            let widget = children.iter().position(|child| *child == widget.entity);
            if let Some(index) = widget {
                world.entity_mut(row).insert_children(index + 1, &[note]);
            }
        }
        _ => {}
    }
}

/// The number inputs of the rotation shown in `row`, with the index of their axis.
fn angle_inputs(world: &World, row: Entity) -> Vec<(Entity, usize)> {
    let children = |entity| world.get::<Children>(entity).into_iter().flatten();
    children(row)
        .flat_map(|line| children(*line))
        .filter_map(|input| Some((*input, world.get::<InspectorAngle>(*input)?.0)))
        .collect()
}

/// Replaces the contents of the [`EditableText`] on `entity` with `text`, unless it already holds `text`.
pub(super) fn replace_text(world: &mut World, entity: Option<Entity>, text: &str) {
    if let Some(mut editable) = entity.and_then(|entity| world.get_mut::<EditableText>(entity))
        && editable.value() != text
    {
        editable.clear();
        editable.queue_edit(TextEdit::Insert(text.into()));
    }
}

/// Replaces the [`Text`] of `entity` with `value`, unless it already shows `value`.
pub(super) fn set_text(world: &mut World, entity: Entity, value: String) {
    let Some(mut text) = world.get_mut::<Text>(entity) else {
        return;
    };
    if text.0 == value {
        return;
    }
    text.0 = value;
}

/// The sRGB hexadecimal code of `color`, such as `#FF8000`.
pub(super) fn color_to_hex(color: Color) -> String {
    Srgba::from(color).to_hex()
}

/// Spawns `scene` as the last child of `parent`, logging a warning if it fails to spawn.
pub(super) fn spawn_child_scene(
    world: &mut World,
    parent: Entity,
    scene: impl Scene,
) -> Option<Entity> {
    match world.spawn_scene(scene) {
        Ok(mut entity) => {
            entity.insert(ChildOf(parent));
            Some(entity.id())
        }
        Err(error) => {
            warn!("failed to spawn an inspector details widget: {error}");
            None
        }
    }
}

/// The first strict descendant of `root` that has a `C` component.
///
/// Descendants are visited depth first in child order, so a child and its own descendants are
/// searched before the next sibling. `root` itself is never returned.
pub(super) fn descendant_with<C: Component>(world: &World, root: Entity) -> Option<Entity> {
    let mut stack = alloc::vec![root];
    while let Some(entity) = stack.pop() {
        let Ok(entity_ref) = world.get_entity(entity) else {
            continue;
        };
        if entity != root && entity_ref.contains::<C>() {
            return Some(entity);
        }
        if let Some(children) = entity_ref.get::<Children>() {
            stack.extend(children.iter().rev().copied());
        }
    }
    None
}
