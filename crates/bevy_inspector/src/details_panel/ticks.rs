//! The change ticks of the components shown in the details panel, and the marks on the
//! components and fields the app writes between refreshes.
//!
//! The header of a component card has a tooltip saying how long ago its component was added and
//! changed, as in "added 2m 14s ago, changed this frame", with the raw ticks. The ages are
//! estimated from the [`TickLog`](super::TickLog) and follow real time on every refresh, and the
//! tooltip is rebuilt only when its text changes.
//!
//! A component the app wrote since the previous refresh shows an accent bar on the right edge of
//! its card header, whether the card is expanded or collapsed. Change ticks are kept per
//! component, not per field, so within an expanded card the same bar marks each row whose shown
//! value differs from the one shown before the refresh. A write that leaves every value as it was
//! marks only the header. Edits made through the panel mark nothing, and every mark clears on the
//! next refresh without a write.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::fmt::{self, Write};

use bevy_ecs::{
    change_detection::{ComponentTicks, Tick},
    component::ComponentId,
    entity::Entity,
    hierarchy::Children,
    world::World,
};
use bevy_feathers::{
    controls::FeathersTooltipContent,
    theme::{ThemeBorderColor, ThemeTextColor, ThemeToken, ThemedText},
    tokens,
};
use bevy_platform::collections::{HashMap, HashSet};
use bevy_scene::{bsn_list, SceneList};
use bevy_ui::{px, widget::Text, AlignSelf, FlexDirection, Node, UiRect, Val};
use bevy_ui_widgets::Tooltip;

use super::{
    edit::same_value,
    tick_log::{tick_age, TickAge},
    ComponentDetails, ComponentKey, DetailsIndex,
};

pub(super) const WRITE_BAR_WIDTH: f32 = 2.0;
pub(super) const UNWRITTEN_BAR: ThemeToken = tokens::TAB_STRIPE;
const WRITTEN_BAR: ThemeToken = tokens::TAB_STRIPE_SELECTED;
/// The tooltip line shown while the write bar of a header is on.
pub(super) const WRITTEN_NOTE: &str = "Written by the app since the last refresh";

/// The width of the labels in the ages tooltip, in logical pixels.
const TOOLTIP_LABEL_WIDTH: f32 = 56.0;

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

/// Refreshes the ages tooltip of `component` and moves the write marks to its header and the
/// `changed` rows if `written`.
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
    let header = group.header;
    let previous = core::mem::replace(&mut group.marked, marked.clone());
    if let Some(ticks) = component.ticks {
        let ages = Ages::of(world, ticks, written);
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
    let name = super::rows::descendant_with::<super::sync::InspectorDetailsName>(world, group)?;
    Some(world.get::<ThemeTextColor>(name)?.0.clone())
}

/// The header entity of the card of `component`.
#[cfg(test)]
pub(super) fn header_of(world: &World, component: &str) -> Option<Entity> {
    world
        .resource::<DetailsIndex>()
        .groups
        .get(component)?
        .header
}
