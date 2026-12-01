//! The change ticks of the components shown in the details panel, and the marks on the
//! components and fields the app writes between refreshes.
//!
//! A component card header shows how long ago its component was added and changed, as in
//! `+00:03:33 / ~22s`, whether the card is expanded or collapsed. The added part is a clock of
//! hours, minutes and seconds whose hours keep counting past a day. The changed part is shown only
//! once the component changed after it was added, in six characters or fewer below a hundred days:
//! `0f` for this frame,
//! `7f` for a frame within the per-frame window of the [`TickLog`](super::TickLog), then `840ms`
//! below a second, `3.4s` below ten seconds, `42s` below a minute, `2m14s` below an hour, `3h05m`
//! below a day and `2d07h` past it. An age older than the log still covers reads as at least that
//! old and starts with `>`, as in `+>09:41:00`. Digits are tabular and the changed part has a
//! fixed minimum width, so the field keeps its width from one refresh to the next. The header
//! tooltip gives both ages in full with the raw ticks. The ages follow real time on every refresh.
//!
//! A component the app wrote since the previous refresh shows an accent bar on the right edge of
//! its card header and its changed age in the accent color, whether the card is expanded or
//! collapsed. Change ticks are kept per component, not per field, so within an expanded card the
//! same bar marks each row whose shown value differs from the one shown before the refresh. A
//! write that leaves every value as it was marks only the header. Edits made through the panel
//! mark nothing, and every mark clears on the next refresh without a write.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::fmt::{self, Write};

use bevy_app::PropagateOver;
use bevy_ecs::{
    change_detection::{ComponentTicks, Tick},
    component::{Component, ComponentId},
    entity::Entity,
    hierarchy::Children,
    world::World,
};
use bevy_feathers::{
    constants::{fonts, size},
    controls::FeathersTooltipContent,
    theme::{ThemeBorderColor, ThemeTextColor, ThemeToken, ThemedText},
    tokens,
};
use bevy_platform::collections::{HashMap, HashSet};
use bevy_scene::{bsn, bsn_list, Scene, SceneList};
use bevy_text::{
    FontFeatureTag, FontFeatures, FontSourceTemplate, FontWeight, LineBreak, TextFont, TextLayout,
};
use bevy_ui::{px, widget::Text, AlignItems, AlignSelf, FlexDirection, Node, UiRect, Val};
use bevy_ui_widgets::Tooltip;

use super::{
    edit::same_value,
    rows::descendant_with,
    tick_log::{tick_age, TickAge},
    ComponentDetails, ComponentKey, DetailsIndex,
};

pub(super) const WRITE_BAR_WIDTH: f32 = 2.0;
pub(super) const UNWRITTEN_BAR: ThemeToken = tokens::TAB_STRIPE;
const WRITTEN_BAR: ThemeToken = tokens::TAB_STRIPE_SELECTED;
const AGE_TEXT: ThemeToken = tokens::TEXT_DIM;
const WRITTEN_AGE_TEXT: ThemeToken = tokens::TEXT_ACCENT;

/// Starts the added age in a card header.
pub(super) const ADDED_MARKER: &str = "+";
/// Separates the added age from the changed age in a card header.
pub(super) const SEPARATOR: &str = "/";
/// Starts the changed age in a card header.
pub(super) const CHANGED_MARKER: &str = "~";
/// Starts an age the tick log no longer covers, which is at least the age shown.
pub(super) const HISTORY_LOST_MARKER: &str = ">";
/// The tooltip line shown while the write bar of a header is on.
pub(super) const WRITTEN_NOTE: &str = "Written by the app since the last refresh";

/// The minimum width of the separator and changed age in a card header, in logical pixels, which
/// fits `/ ~59m59s`, so the added ages line up whether or not a component changed.
const CHANGED_SLOT_WIDTH: f32 = 56.0;
/// The width of the labels in the ages tooltip, in logical pixels.
const TOOLTIP_LABEL_WIDTH: f32 = 56.0;

/// An age written as hours, minutes and seconds, as in `00:03:33`, with hours that keep counting
/// past a day.
pub(super) struct ClockAge(pub(super) TickAge);

impl fmt::Display for ClockAge {
    /// Writes the age, starting with the history lost marker when the log no longer covers it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if matches!(self.0, TickAge::Over(_)) {
            f.write_str(HISTORY_LOST_MARKER)?;
        }
        let seconds = self.0.duration().as_secs();
        write!(
            f,
            "{:02}:{:02}:{:02}",
            seconds / 3600,
            seconds % 3600 / 60,
            seconds % 60
        )
    }
}

/// An age written in six characters or fewer below a hundred days, as in `0f`, `7f`, `840ms`,
/// `3.4s`, `42s`, `2m14s`, `3h05m` or `2d07h`.
pub(super) struct CompactAge(pub(super) TickAge);

impl fmt::Display for CompactAge {
    /// Writes the age in frames within the frame window and in its largest units past it, starting
    /// with the history lost marker when the log no longer covers it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let age = match self.0 {
            TickAge::ThisFrame => return f.write_str("0f"),
            TickAge::Frames(frames, _) => return write!(f, "{frames}f"),
            TickAge::Ago(age) => age,
            TickAge::Over(age) => {
                f.write_str(HISTORY_LOST_MARKER)?;
                age
            }
        };
        let seconds = age.as_secs();
        match seconds {
            0 => write!(f, "{}ms", age.subsec_millis()),
            1..10 => write!(f, "{seconds}.{}s", age.subsec_millis() / 100),
            10..60 => write!(f, "{seconds}s"),
            60..3600 => write!(f, "{}m{:02}s", seconds / 60, seconds % 60),
            3600..86400 => write!(f, "{}h{:02}m", seconds / 3600, seconds % 3600 / 60),
            _ => write!(f, "{}d{:02}h", seconds / 86400, seconds % 86400 / 3600),
        }
    }
}

/// The ticks of a component, how long ago they happened, and whether the app wrote the component
/// since the last refresh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Ages {
    pub(super) added: Tick,
    pub(super) changed: Tick,
    pub(super) added_age: Option<TickAge>,
    pub(super) changed_age: Option<TickAge>,
    pub(super) written: bool,
}

impl Ages {
    /// The ages of `ticks` in `world`, as of the current frame.
    pub(super) fn of(world: &World, ticks: ComponentTicks, written: bool) -> Self {
        let added_age = tick_age(world, ticks.added);
        let changed_age = match ticks.changed == ticks.added {
            true => added_age,
            false => tick_age(world, ticks.changed),
        };
        Self {
            added: ticks.added,
            changed: ticks.changed,
            added_age,
            changed_age,
            written,
        }
    }

    /// The changed age to show in the header, or `None` if the component has not changed since it
    /// was added.
    fn changed_since_added(&self) -> Option<TickAge> {
        self.changed_age.filter(|_| self.changed != self.added)
    }
}

impl fmt::Display for Ages {
    /// Writes the plain text of the ages tooltip, one line each for the added and changed ticks,
    /// then the written note while the app wrote the component.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let line =
            |f: &mut fmt::Formatter<'_>, label: &str, age: Option<TickAge>, tick: Tick| match age {
                Some(age) => write!(f, "{label} {age}, tick {}", tick.get()),
                None => write!(f, "{label} at tick {}", tick.get()),
            };
        line(f, "Added", self.added_age, self.added)?;
        f.write_char('\n')?;
        line(f, "Changed", self.changed_age, self.changed)?;
        if self.written {
            write!(f, "\n{WRITTEN_NOTE}")?;
        }
        Ok(())
    }
}

/// The added part of a header ages field, empty without an age.
pub(super) struct AddedField(pub(super) Option<TickAge>);

impl fmt::Display for AddedField {
    /// Writes the added marker and the age as a clock.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(age) => write!(f, "{ADDED_MARKER}{}", ClockAge(age)),
            None => Ok(()),
        }
    }
}

/// The changed part of a header ages field, empty without an age.
pub(super) struct ChangedField(pub(super) Option<TickAge>);

impl fmt::Display for ChangedField {
    /// Writes the changed marker and the age in compact units.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(age) => write!(f, "{CHANGED_MARKER}{}", CompactAge(age)),
            None => Ok(()),
        }
    }
}

/// The added age, separator and changed age texts in a card header.
#[derive(Clone, Copy, Debug)]
pub(super) struct AgesWidget {
    pub(super) added: Entity,
    pub(super) separator: Entity,
    pub(super) changed: Entity,
}

#[derive(Component, Debug, Default, Clone, Copy)]
struct InspectorAddedAge;

#[derive(Component, Debug, Default, Clone, Copy)]
struct InspectorAgeSeparator;

#[derive(Component, Debug, Default, Clone, Copy)]
struct InspectorChangedAge;

/// The text entities of the ages field spawned in `group`, if it has one.
pub(super) fn find_ages(world: &World, group: Entity) -> Option<AgesWidget> {
    Some(AgesWidget {
        added: descendant_with::<InspectorAddedAge>(world, group)?,
        separator: descendant_with::<InspectorAgeSeparator>(world, group)?,
        changed: descendant_with::<InspectorChangedAge>(world, group)?,
    })
}

/// A dim small text with tabular digits, for the parts of the ages field.
fn age_text() -> impl Scene {
    bsn! {
        Text("")
        TextFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: size::SMALL_FONT,
            weight: FontWeight::NORMAL,
            font_features: {FontFeatures::from([FontFeatureTag::TABULAR_FIGURES])},
        }
        PropagateOver<TextFont>
        TextLayout {
            linebreak: LineBreak::NoWrap,
        }
        ThemeTextColor(AGE_TEXT)
        Node {
            flex_shrink: 0.0,
        }
    }
}

/// The ages field of a card header, which never shrinks.
pub(super) fn ages_field() -> impl SceneList {
    bsn_list! {
        Node {
            flex_shrink: 0.0,
            align_items: AlignItems::Center,
            column_gap: px(4),
        }
        Children [
            @age_text()
            InspectorAddedAge
            --
            Node {
                min_width: px(CHANGED_SLOT_WIDTH),
                flex_shrink: 0.0,
                align_items: AlignItems::Center,
                column_gap: px(4),
            }
            Children [
                @age_text()
                InspectorAgeSeparator
                --
                @age_text()
                InspectorChangedAge
            ]
        ]
    }
}

/// One row of the ages tooltip: the label, the age, and the raw tick dimmed at the trailing edge.
fn tooltip_row(label: &'static str, age: Option<TickAge>, tick: Tick) -> impl SceneList + use<> {
    let age = age.map(|age| age.to_string()).unwrap_or_default();
    let tick = format!("tick {}", tick.get());
    bsn_list! {
        Node {
            flex_direction: FlexDirection::Row,
            align_self: AlignSelf::Stretch,
            column_gap: px(6),
        }
        ThemedText
        Children [
            Text(label)
            ThemedText
            Node {
                min_width: px(TOOLTIP_LABEL_WIDTH),
            }
            --
            Text(age)
            ThemedText
            --
            Text(tick)
            ThemeTextColor(tokens::TEXT_DIM)
            Node {
                margin: UiRect::left(Val::Auto),
                padding: UiRect::left(px(16)),
                flex_shrink: 0.0,
            }
        ]
    }
}

/// The rich content of the ages tooltip: the added and changed rows, then the written note
/// dimmed while the app wrote the component.
pub(super) fn ages_tooltip_content(ages: Ages) -> impl SceneList {
    let added = tooltip_row("Added", ages.added_age, ages.added);
    let changed = tooltip_row("Changed", ages.changed_age, ages.changed);
    let written = ages.written.then(|| {
        bsn_list! {
            Text(WRITTEN_NOTE)
            ThemeTextColor(tokens::TEXT_DIM)
        }
    });
    bsn_list! {
        {added}
        --
        {changed}
        --
        {written}
    }
}

/// The tooltip of a card header showing ages, filled in on the next refresh. Keyboard focus does
/// not show it.
pub(super) fn ages_tooltip() -> Tooltip {
    Tooltip::new(String::new()).with_show_on_focus(false)
}

/// Remembers the changed tick of a component the panel just wrote, so the write is not marked.
pub(super) fn record_inspector_write(
    world: &mut World,
    entity: Entity,
    key: ComponentKey,
    id: ComponentId,
) {
    let Some(ticks) = world
        .get_entity(entity)
        .ok()
        .and_then(|entity| entity.get_change_ticks_by_id(id))
    else {
        return;
    };
    if let Some(mut index) = world.get_resource_mut::<DetailsIndex>() {
        index.inspector_writes.insert((entity, key), ticks.changed);
    }
}

/// The components of `entity` the app wrote since the last refresh, leaving out writes made
/// through the panel.
pub(super) fn written_by_app(
    world: &mut World,
    entity: Entity,
    components: &[ComponentDetails],
) -> HashSet<ComponentKey> {
    let mut index = world.resource_mut::<DetailsIndex>();
    let mut changed = HashMap::default();
    let mut written = HashSet::default();
    for component in components {
        let Some(ticks) = component.ticks else {
            continue;
        };
        let moved = index
            .changed
            .get(&component.key)
            .is_some_and(|last| *last != ticks.changed);
        let by_inspector =
            index.inspector_writes.get(&(entity, component.key.clone())) == Some(&ticks.changed);
        if moved && !by_inspector {
            written.insert(component.key.clone());
        }
        changed.insert(component.key.clone(), ticks.changed);
    }
    index.changed = changed;
    index.inspector_writes.clear();
    written
}

/// The paths of the fields of `component` whose value differs from the one last shown.
pub(super) fn changed_paths(world: &World, component: &ComponentDetails) -> Vec<String> {
    let index = world.resource::<DetailsIndex>();
    component
        .fields
        .iter()
        .filter(|entry| {
            index
                .fields
                .get(&(component.key.clone(), entry.path.clone()))
                .is_some_and(|widget| !same_value(&widget.value, &entry.value))
        })
        .map(|entry| entry.path.clone())
        .collect()
}

/// The rows showing the fields of `component` at `paths`.
pub(super) fn rows_of(world: &World, component: &ComponentKey, paths: &[String]) -> Vec<Entity> {
    let index = world.resource::<DetailsIndex>();
    paths
        .iter()
        .filter_map(|path| index.fields.get(&(component.clone(), path.clone()))?.row)
        .collect()
}

/// Refreshes the header ages and tooltip of `component` and moves the write marks to its header
/// and the `changed` rows if `written`.
pub(super) fn show_ticks(
    world: &mut World,
    component: &ComponentDetails,
    written: bool,
    changed: &[Entity],
) {
    let marked: HashSet<Entity> = match written {
        true => changed.iter().copied().collect(),
        false => HashSet::default(),
    };
    let mut index = world.resource_mut::<DetailsIndex>();
    let Some(group) = index.groups.get_mut(&component.key) else {
        return;
    };
    let (header, widget) = (group.header, group.ages);
    let previous = core::mem::replace(&mut group.marked, marked.clone());
    if let (Some(widget), Some(ticks)) = (widget, component.ticks) {
        let ages = Ages::of(world, ticks, written);
        show_ages(world, widget, ages);
        if let Some(header) = header {
            show_tooltip(world, header, ages);
        }
    }
    if let Some(header) = header {
        show_bar(world, header, written);
    }
    for &row in previous.difference(&marked) {
        show_bar(world, row, false);
    }
    for &row in marked.difference(&previous) {
        show_bar(world, row, true);
    }
}

/// Writes `ages` into the header ages field `widget`.
fn show_ages(world: &mut World, widget: AgesWidget, ages: Ages) {
    let changed = ages.changed_since_added();
    let separator = match changed {
        Some(_) => SEPARATOR,
        None => "",
    };
    let color = match ages.written {
        true => WRITTEN_AGE_TEXT,
        false => AGE_TEXT,
    };
    show_text(world, widget.added, AddedField(ages.added_age));
    show_text(world, widget.separator, separator);
    show_text(world, widget.changed, ChangedField(changed));
    show_color(world, widget.changed, color);
}

/// Writes `ages` into the tooltip of `header` and its rich content, if its text changed.
fn show_tooltip(world: &mut World, header: Entity, ages: Ages) {
    let Ok(mut entity) = world.get_entity_mut(header) else {
        return;
    };
    let Some(mut tooltip) = entity.get_mut::<Tooltip>() else {
        return;
    };
    if displays_as(&tooltip.text, &ages) {
        return;
    }
    tooltip.text = ages.to_string();
    entity.insert(FeathersTooltipContent::new(move || {
        ages_tooltip_content(ages)
    }));
}

/// Whether `value` displays as `text`, compared without allocating.
fn displays_as(text: &str, value: &impl fmt::Display) -> bool {
    struct Rest<'a>(&'a str);

    impl Write for Rest<'_> {
        fn write_str(&mut self, part: &str) -> fmt::Result {
            self.0 = self.0.strip_prefix(part).ok_or(fmt::Error)?;
            Ok(())
        }
    }

    let mut rest = Rest(text);
    write!(rest, "{value}").is_ok() && rest.0.is_empty()
}

/// Sets the text of `entity` to `value`, leaving it untouched if it already shows `value`.
fn show_text(world: &mut World, entity: Entity, value: impl fmt::Display) {
    let Some(mut text) = world.get_mut::<Text>(entity) else {
        return;
    };
    if !displays_as(&text.0, &value) {
        text.0 = value.to_string();
    }
}

/// Sets the text color of `entity` to `token`, leaving it untouched if it already has it.
fn show_color(world: &mut World, entity: Entity, token: ThemeToken) {
    if let Ok(mut entity) = world.get_entity_mut(entity)
        && entity
            .get::<ThemeTextColor>()
            .is_none_or(|color| color.0 != token)
    {
        entity.insert(ThemeTextColor(token));
    }
}

/// Colors the write bar of `entity` as written or not.
fn show_bar(world: &mut World, entity: Entity, written: bool) {
    let token = match written {
        true => WRITTEN_BAR,
        false => UNWRITTEN_BAR,
    };
    if let Ok(mut entity) = world.get_entity_mut(entity)
        && entity
            .get::<ThemeBorderColor>()
            .is_none_or(|color| color.0 != token)
    {
        entity.insert(ThemeBorderColor(token));
    }
}

/// Whether the write bar of `entity` is colored as written.
#[cfg(test)]
fn bar_shown(world: &World, entity: Option<Entity>) -> bool {
    entity
        .and_then(|entity| world.get::<ThemeBorderColor>(entity))
        .is_some_and(|color| color.0 == WRITTEN_BAR)
}

/// Whether the header of `component` is marked as written.
#[cfg(test)]
pub(super) fn header_marked(world: &World, component: &str) -> bool {
    let group = world.resource::<DetailsIndex>().groups.get(component);
    bar_shown(world, group.and_then(|group| group.header))
}

/// The sorted paths of the rows of `component` marked as written.
#[cfg(test)]
pub(super) fn marked_paths(world: &World, component: &str) -> Vec<String> {
    let mut paths: Vec<String> = world
        .resource::<DetailsIndex>()
        .fields
        .iter()
        .filter(|((key, _), widget)| &*key.0 == component && bar_shown(world, widget.row))
        .map(|((_, path), _)| path.clone())
        .collect();
    paths.sort();
    paths
}

/// The text color of the name in the header of `component`.
#[cfg(test)]
pub(super) fn name_color(world: &World, component: &str) -> Option<ThemeToken> {
    let group = world.resource::<DetailsIndex>().group(component)?;
    let name = descendant_with::<super::sync::InspectorDetailsName>(world, group)?;
    Some(world.get::<ThemeTextColor>(name)?.0.clone())
}

/// The header ages field of `component` as shown, as in `+00:03:33 / ~22s`, or `None` if its card
/// has no ages field.
#[cfg(test)]
pub(super) fn ages_shown(world: &World, component: &str) -> Option<String> {
    let widget = world
        .resource::<DetailsIndex>()
        .groups
        .get(component)?
        .ages?;
    let text = |entity: Entity| world.get::<Text>(entity).map(|text| text.0.as_str());
    let parts = [
        text(widget.added)?,
        text(widget.separator)?,
        text(widget.changed)?,
    ];
    Some(
        parts
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// The text colors of the added and changed parts of the header ages field of `component`.
#[cfg(test)]
pub(super) fn age_colors(world: &World, component: &str) -> Option<(ThemeToken, ThemeToken)> {
    let widget = world
        .resource::<DetailsIndex>()
        .groups
        .get(component)?
        .ages?;
    let color = |entity: Entity| Some(world.get::<ThemeTextColor>(entity)?.0.clone());
    Some((color(widget.added)?, color(widget.changed)?))
}

/// The dim and accent text tokens of the header ages field.
#[cfg(test)]
pub(super) const AGE_TOKENS: (ThemeToken, ThemeToken) = (AGE_TEXT, WRITTEN_AGE_TEXT);

/// The header entity of the card of `component`.
#[cfg(test)]
pub(super) fn header_of(world: &World, component: &str) -> Option<Entity> {
    world
        .resource::<DetailsIndex>()
        .groups
        .get(component)?
        .header
}

/// The ages field node of the card of `component`, the parent of its added age text.
#[cfg(test)]
pub(super) fn ages_node(world: &World, component: &str) -> Option<Entity> {
    let widget = world
        .resource::<DetailsIndex>()
        .groups
        .get(component)?
        .ages?;
    Some(
        world
            .get::<bevy_ecs::hierarchy::ChildOf>(widget.added)?
            .parent(),
    )
}
