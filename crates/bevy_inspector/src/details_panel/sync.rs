//! Keeping the details panel in sync with the selected entity.

use core::mem;

use alloc::{
    borrow::Cow,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::{Propagate, PropagateOver};
use bevy_dev_tools::inspection::{
    component_inspection::{ComponentDetailLevel, ComponentInspectionSettings},
    entity_inspection::EntityInspectionSettings,
    extension_methods::WorldInspectionExtensionTrait,
};
use bevy_ecs::{
    component::{Component, ComponentInfo},
    entity::Entity,
    hierarchy::{ChildOf, Children},
    query::With,
    reflect::AppTypeRegistry,
    resource::IsResource,
    world::World,
};
use bevy_feathers::{
    constants::{fonts, size},
    controls::FeathersDisclosureToggle,
    display::{caption, SvgIcon, ThemedIcon},
    font_styles::InheritableFont,
    theme::{
        InheritableThemeTextColor, SurfaceLevel, ThemeBackgroundColor, ThemeBorderColor,
        ThemeContext, ThemeTextColor, ThemedText,
    },
    tokens,
};
use bevy_input_focus::{FocusCause, InputFocus};
use bevy_picking::{cursor::EntityCursor, Pickable};
use bevy_platform::collections::{HashMap, HashSet};
use bevy_reflect::PartialReflect;
use bevy_scene::{bsn, bsn_list, on, Scene};
use bevy_text::{FontSourceTemplate, FontStyle, FontWeight, LineBreak, TextFont, TextLayout};
use bevy_ui::{
    px, widget::Text, AlignItems, Checked, Display, FlexDirection, JustifyContent, Node, Overflow,
    UiRect,
};
use bevy_window::SystemCursorIcon;

use super::{
    annotations::FieldAnnotations,
    edit::same_value,
    entity_section::{is_entity_section, prepend_entity_section},
    filter::{filter_components, new_query, DetailsFilterState},
    inspector_details_toggled,
    marks::update_mark,
    menu::menu_button,
    notes::{note_node, show_notes},
    rows::{descendant_with, show_value, spawn_child_scene, spawn_fields, toggle_on_header_click},
    several::{compare_with, others},
    ticks::{changed_paths, rows_of, show_ticks, spawn_ticks_row, written_by_app, WRITE_BAR_WIDTH},
    CollapseState, ComponentDetails, ComponentKey, DetailsCollapsed, DetailsColumnSplits,
    DetailsIndex, DetailsPanelSync, DetailsShownItems, EmptyState, FieldEntry, FieldValue,
    GroupWidget, InspectorDetailsBody, InspectorDetailsComponent, InspectorDetailsFields,
    InspectorHiddenComponents, RowLayout, CARD_PADDING, CARD_RADIUS, COMPONENT_CONTEXT_MENU,
};
use crate::{
    column_split::ColumnSplit, entity_tree::InspectorUi, ComponentIcons, InspectableEntity,
    InspectorDetails, InspectorSelection, InspectorSource,
};
use bevy_operations::{args::OperationArgs, menu::OperationContextMenu};
use bevy_ui_widgets::HasContextMenu;

fn empty_message(text: &'static str) -> impl Scene {
    bsn! {
        Text(text)
        TextFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: size::MEDIUM_FONT,
            weight: FontWeight::NORMAL,
            style: FontStyle::Italic,
        }
        PropagateOver<TextFont>
        ThemeTextColor(tokens::TEXT_DIM)
    }
}

/// Rebuilds or refreshes the details panel so that it matches the selected entity.
///
/// Only the groups of components that were added, removed, collapsed or expanded are respawned.
/// Groups of components the new selection shares with the old one are kept.
pub fn sync_details_panel(world: &mut World) {
    let run = DetailsPanelSync::tick(world);

    let selection = world.resource::<InspectorSelection>().0.clone();
    let others = others(world, selection.as_ref());
    let index = world.resource::<DetailsIndex>();
    let selection_changed = index.selection != selection || index.others != others;
    let query = new_query(world);
    if !run && !selection_changed && query.is_none() {
        return;
    }

    let Some(body) = find_body(world) else {
        return;
    };
    if let Some(query) = query {
        let components = world.resource_mut::<DetailsFilterState>().apply(query);
        for component in components {
            despawn_group(world, &component);
        }
    }

    let maybe_selected = selection.clone().map(|s| s.entity);

    let inspector_source = selection.clone().map(|s| s.source);
    let Some(inspector_source) = inspector_source else {
        let index = world.resource::<DetailsIndex>();
        if index.body != Some(body) || index.empty != Some(EmptyState::NoSelection) {
            reset_body(world, body, None, Vec::new(), Some(EmptyState::NoSelection));
        }
        return;
    };
    let local = inspector_source == InspectorSource::Local;

    let mut shown = world.resource_mut::<DetailsShownItems>();
    if selection_changed && !shown.is_empty() {
        shown.clear();
    }
    let shown = shown.clone();
    let inspected = crate::world_to_inspect(world, &inspector_source);
    let mut components = selected_components(world, selection.as_ref(), &shown);
    let had_components = !components.is_empty();
    let angles = compare_with(inspected, &others, local, &shown, &mut components);
    let mut empty = match had_components && components.is_empty() {
        true => Some(EmptyState::NothingShared),
        false => empty_state(inspected, maybe_selected, &components),
    };
    let resource = maybe_selected.is_some_and(|entity| {
        inspected
            .get_entity(entity)
            .is_ok_and(|entity| entity.contains::<IsResource>())
    });
    if local
        && matches!(empty, None | Some(EmptyState::NoComponents))
        && others.is_empty()
        && let Some(entity) = maybe_selected
        && inspected.get::<InspectorDetails>(entity).is_none()
    {
        prepend_entity_section(inspected, entity, &mut components);
    }
    let rows = components
        .iter()
        .map(|component| (component.key.clone(), component.fields.len()))
        .collect::<HashMap<_, _>>();
    let all = world.resource::<DetailsFilterState>().is_active();
    let all = all.then(|| components.clone());
    filter_components(world, &mut components);
    if components.is_empty() && !rows.is_empty() {
        empty = Some(EmptyState::NothingMatches);
    }
    let judged = mem::take(&mut world.resource_mut::<DetailsIndex>().judged);

    let index = world.resource::<DetailsIndex>();
    if index.body != Some(body) || index.empty != empty {
        reset_body(world, body, selection.clone(), others, empty);
    } else if selection_changed {
        discard_focused_group(world);
        let mut index = world.resource_mut::<DetailsIndex>();
        index.selection = selection.clone();
        index.others = others;
        index.changed.clear();
        index.forget_angles();
    }
    let mut index = world.resource_mut::<DetailsIndex>();
    index.set_other_angles(angles);
    if !selection_changed {
        index.judged = judged;
    }
    index
        .judged
        .retain(|component, _| rows.contains_key(component));
    for (component, rows) in rows {
        index.judged.entry(component).or_insert(rows);
    }
    let written = maybe_selected
        .map(|entity| written_by_app(world, entity, all.as_ref().unwrap_or(&components)))
        .unwrap_or_default();
    if !components.is_empty() {
        sync_groups(world, body, &components, &written, resource);
    }
}

/// Forces a details panel synchronization pass on the next tick, if the panel is set up.
pub(super) fn refresh_details_panel(world: &mut World) {
    if let Some(mut sync) = world.get_resource_mut::<DetailsPanelSync>() {
        sync.set_dirty();
    }
}

/// Despawns the group holding the focused widget and clears the focus, discarding any value typed
/// into it before the selection changed.
fn discard_focused_group(world: &mut World) {
    let Some(mut entity) = world.get_resource::<InputFocus>().and_then(InputFocus::get) else {
        return;
    };
    loop {
        let group = world
            .resource::<DetailsIndex>()
            .groups
            .iter()
            .find(|(_, group)| group.entity == entity)
            .map(|(key, _)| key.clone());
        if let Some(key) = group {
            despawn_group(world, &key);
            world.resource_mut::<InputFocus>().clear();
            return;
        }
        let Some(&ChildOf(parent)) = world.get::<ChildOf>(entity) else {
            return;
        };
        entity = parent;
    }
}

/// The body of the details panel, found through its [`InspectorDetailsBody`] marker.
pub(super) fn find_body(world: &mut World) -> Option<Entity> {
    world
        .query_filtered::<Entity, With<InspectorDetailsBody>>()
        .iter(world)
        .next()
}

/// The component groups of `selection` with the values that are known of it, sorted in display order.
fn selected_components(
    world: &World,
    selection: Option<&InspectableEntity>,
    shown: &DetailsShownItems,
) -> Vec<ComponentDetails> {
    let Some(selected) = selection else {
        return Vec::new();
    };
    let inspected = crate::world_to_inspect(world, &selected.source);
    #[cfg(feature = "remote")]
    if let InspectorSource::Remote(source) = &selected.source
        && inspected.get_entity(selected.entity).is_ok()
        && let Some(components) =
            crate::remote::remote_details(world, source, selected.entity, shown)
    {
        return components;
    }
    let local = selected.source == InspectorSource::Local;
    let mut components = inspect_components(inspected, selection.cloned(), local, shown);
    if !local {
        for component in &mut components {
            component.memory.clear();
        }
    }
    components
}

/// The component groups of `selection` in the inspected `world`, sorted in display order.
pub(crate) fn inspect_components(
    world: &World,
    selection: Option<InspectableEntity>,
    local: bool,
    shown: &DetailsShownItems,
) -> Vec<ComponentDetails> {
    let Some(selection) = selection else {
        return Vec::new();
    };

    let settings = EntityInspectionSettings {
        include_components: true,
        component_settings: ComponentInspectionSettings {
            store_reflected_value: true,
            detail_level: ComponentDetailLevel::Names,
            ..Default::default()
        },
    };

    if local && let Some(details) = world.get::<InspectorDetails>(selection.entity) {
        return details.0.iter().map(ComponentDetails::from).collect();
    }

    let Ok(inspection) = world.inspect(selection.entity, settings) else {
        return Vec::new();
    };
    let Some(registry) = world.get_resource::<AppTypeRegistry>() else {
        return Vec::new();
    };
    let registry = registry.read();

    let mut components: Vec<ComponentDetails> = inspection
        .components
        .unwrap_or_default()
        .iter()
        .map(|component| {
            let key = ComponentKey::of(world, component.component_id);
            let mut fields = component
                .reflected_value
                .as_deref()
                .map(|value| shown.field_entries(&key.0, value, &registry))
                .unwrap_or_default();
            let mutable = world
                .components()
                .get_info(component.component_id)
                .is_some_and(ComponentInfo::mutable);
            if !(local && mutable) {
                fields = fields.into_iter().map(FieldEntry::into_read_only).collect();
            }
            let ticks = world
                .get_entity(selection.entity)
                .ok()
                .filter(|_| local)
                .and_then(|entity| entity.get_change_ticks_by_id(component.component_id));
            let display_name = FieldAnnotations::of_type(
                component
                    .reflected_value
                    .as_deref()
                    .and_then(PartialReflect::get_represented_type_info),
            )
            .display_name;
            ComponentDetails {
                id: Some(component.component_id),
                key,
                name: display_name
                    .map(Cow::into_owned)
                    .unwrap_or_else(|| crate::component_short_name(world, component.component_id)),
                memory: component.memory_size.to_string(),
                fields,
                ticks,
            }
        })
        .collect();
    #[cfg(feature = "remote")]
    for record in [
        world.component_id::<crate::remote::RemoteComponents>(),
        world.component_id::<bevy_scene::SceneOrigin>(),
    ]
    .into_iter()
    .filter(|_| !local)
    .flatten()
    {
        let record = ComponentKey::of(world, record);
        components.retain(|component| component.key != record);
    }
    if let Some(hidden) = world.get_resource::<InspectorHiddenComponents>() {
        for id in hidden
            .iter()
            .filter_map(|component| world.components().get_id(component))
        {
            let hidden = ComponentKey::of(world, id);
            components.retain(|component| component.key != hidden);
        }
    }
    if let Some(marker) = world.component_id::<IsResource>() {
        let marker = ComponentKey::of(world, marker);
        components.retain(|component| component.key != marker);
    }
    components.sort_by(|left, right| (&left.name, &left.key).cmp(&(&right.name, &right.key)));
    components
}

/// The message to show instead of component groups, or `None` if there are groups to show.
fn empty_state(
    world: &World,
    selection: Option<Entity>,
    components: &[ComponentDetails],
) -> Option<EmptyState> {
    match selection {
        None => Some(EmptyState::NoSelection),
        Some(entity) if world.get_entity(entity).is_err() => Some(EmptyState::Despawned),
        Some(_) if components.is_empty() => Some(EmptyState::NoComponents),
        Some(_) => None,
    }
}

/// Clears the panel body, showing the message for `empty` if there is one.
fn reset_body(
    world: &mut World,
    body: Entity,
    selection: Option<InspectableEntity>,
    others: Vec<Entity>,
    empty: Option<EmptyState>,
) {
    let children: Vec<Entity> = world
        .get::<Children>(body)
        .map(|children| children.iter().copied().collect())
        .unwrap_or_default();
    for child in children {
        if let Ok(child) = world.get_entity_mut(child) {
            child.despawn();
        }
    }

    if let Some(empty) = empty {
        spawn_child_scene(world, body, empty_message(empty.message()));
    }

    *world.resource_mut::<DetailsIndex>() = DetailsIndex {
        body: Some(body),
        selection,
        others,
        empty,
        ..Default::default()
    };
}

/// Brings the component groups in line with `components`, which is sorted in display order.
///
/// Groups of removed components, and groups whose collapsed state or field layout changed, are
/// respawned or despawned. The remaining groups have their widget values updated in place.
/// Input focus on a control in a respawned group moves to the same control in the new group.
/// [`DetailsCollapsed::row_limit`] is checked against the row count a component had when it was first
/// shown for the current selection. The groups of a `resource` entity start expanded.
fn sync_groups(
    world: &mut World,
    body: Entity,
    components: &[ComponentDetails],
    written: &HashSet<ComponentKey>,
    resource: bool,
) {
    let collapsed = world.resource::<DetailsCollapsed>().clone();
    let judged = &world.resource::<DetailsIndex>().judged;
    let filter = world.resource::<DetailsFilterState>();
    let states: HashMap<&ComponentKey, CollapseState> = components
        .iter()
        .map(|component| {
            let key = &component.key;
            let rows = judged.get(key).copied();
            let state = match (filter.is_active(), resource) {
                (true, _) => filter.state(key),
                (false, true) => collapsed.resource_state(key),
                (false, false) => collapsed.state(key, rows.unwrap_or(component.fields.len())),
            };
            (key, state)
        })
        .collect();
    let stale: Vec<ComponentKey> = world
        .resource::<DetailsIndex>()
        .groups
        .iter()
        .filter(|(key, group)| states.get(key) != Some(&group.state))
        .map(|(key, _)| key.clone())
        .collect();

    let focused = focused_control(world);
    let mut reordered = !stale.is_empty();
    for key in stale {
        despawn_group(world, &key);
    }

    for component in components {
        let written = written.contains(&component.key);
        let shown = world
            .resource::<DetailsIndex>()
            .groups
            .contains_key(&component.key);
        let kept = shown.then(|| update_in_place(world, component)).flatten();
        let changed = match kept {
            Some(changed) => changed,
            None => {
                let paths = match written {
                    true => changed_paths(world, component),
                    false => Vec::new(),
                };
                let component = with_shown_angles(world, component);
                despawn_group(world, &component.key);
                spawn_group(world, body, &component, states[&component.key]);
                reordered = true;
                rows_of(world, &component.key, &paths)
            }
        };
        show_ticks(world, component, written, &changed);
    }

    if reordered {
        order_groups(world, body, components);
    }
    offer_context_menus(world);
    show_notes(world);
    if let Some(control) = focused {
        refocus(world, &control);
    }
}

/// Gives the headers of the groups a context menu.
fn offer_context_menus(world: &mut World) {
    let index = world.resource::<DetailsIndex>();
    let selection = index.selection.as_ref();
    let headers: Vec<_> = index
        .groups
        .iter()
        .filter_map(|(key, group)| {
            let selection = selection.filter(|_| !is_entity_section(key));
            let menu = selection.map(|selection| {
                let args = OperationArgs::new().with("component", String::from(&*key.0));
                match selection.source {
                    InspectorSource::Local => OperationContextMenu::new(COMPONENT_CONTEXT_MENU)
                        .with_args(args.with("entity", selection.entity)),
                    #[cfg(feature = "remote")]
                    InspectorSource::Remote(_) => {
                        OperationContextMenu::new(super::REMOTE_COMPONENT_CONTEXT_MENU)
                            .with_args(args)
                    }
                }
            });
            Some((group.header?, menu))
        })
        .collect();
    for (header, menu) in headers {
        let Ok(mut header) = world.get_entity_mut(header) else {
            continue;
        };
        match menu {
            Some(menu) if header.get() != Some(&menu) => {
                header.insert(menu);
            }
            None if header.contains::<OperationContextMenu>() => {
                header.remove::<(OperationContextMenu, HasContextMenu)>();
            }
            _ => {}
        }
    }
}

struct FocusedControl {
    component: ComponentKey,
    field: Option<(String, FieldPart)>,
    route: Vec<usize>,
}

enum FieldPart {
    Widget,
    Text,
}

fn focused_control(world: &World) -> Option<FocusedControl> {
    let mut entity = world.get_resource::<InputFocus>()?.get()?;
    let index = world.resource::<DetailsIndex>();
    let mut route = Vec::new();
    loop {
        let field = index.fields.iter().find_map(|((component, path), widget)| {
            let part = if entity == widget.entity {
                FieldPart::Widget
            } else if Some(entity) == widget.text {
                FieldPart::Text
            } else {
                return None;
            };
            Some((component, (path.clone(), part)))
        });
        if let Some((component, field)) = field {
            return Some(FocusedControl {
                component: component.clone(),
                field: Some(field),
                route,
            });
        }
        if let Some((component, _)) = index
            .groups
            .iter()
            .find(|(_, group)| group.entity == entity)
        {
            return Some(FocusedControl {
                component: component.clone(),
                field: None,
                route,
            });
        }
        let parent = world.get::<ChildOf>(entity)?.parent();
        let position = world
            .get::<Children>(parent)?
            .iter()
            .position(|child| *child == entity)?;
        route.insert(0, position);
        entity = parent;
    }
}

fn refocus(world: &mut World, control: &FocusedControl) {
    let focus = world.resource::<InputFocus>().get();
    if focus.is_some_and(|entity| world.get_entity(entity).is_ok()) {
        return;
    }
    let index = world.resource::<DetailsIndex>();
    let root = match &control.field {
        None => index
            .groups
            .get(&control.component)
            .map(|group| group.entity),
        Some((path, part)) => index
            .fields
            .get(&(control.component.clone(), path.clone()))
            .and_then(|widget| match part {
                FieldPart::Widget => Some(widget.entity),
                FieldPart::Text => widget.text,
            }),
    };
    let Some(mut target) = root else {
        return;
    };
    for &position in &control.route {
        let Some(&child) = world
            .get::<Children>(target)
            .and_then(|children| children.get(position))
        else {
            return;
        };
        target = child;
    }
    world
        .resource_mut::<InputFocus>()
        .set(target, FocusCause::Navigated);
}

/// Writes the current field values of `component` into its existing widgets, returning the rows
/// whose shown value changed.
///
/// Returns `None`, leaving every widget untouched, if rows were added, removed, relabeled or
/// changed kind, and the group must be respawned instead.
fn update_in_place(world: &mut World, component: &ComponentDetails) -> Option<Vec<Entity>> {
    let mut updates = Vec::new();
    let mut marks = Vec::new();
    {
        let index = world.resource::<DetailsIndex>();
        let group = index.groups.get(&component.key)?;
        let expanded = group.state.is_expanded();
        if group.ticks.is_some() != (expanded && component.ticks.is_some()) {
            return None;
        }
        if !expanded {
            let mut index = world.resource_mut::<DetailsIndex>();
            let group = index.groups.get_mut(&component.key)?;
            group.layout = component.fields.iter().map(RowLayout::new).collect();
            return Some(Vec::new());
        }
        if group.layout.len() != component.fields.len()
            || !group
                .layout
                .iter()
                .zip(&component.fields)
                .all(|(row, entry)| row.matches(entry))
        {
            return None;
        }
        for entry in &component.fields {
            let key = (component.key.clone(), entry.path.clone());
            let widget = index.fields.get(&key)?;
            if let Some(mark) = widget.mark {
                marks.push((key.clone(), mark, entry.mark));
            }
            if widget.mixed == entry.mixed && same_value(&widget.value, &entry.value) {
                continue;
            }
            if matches!(entry.value, FieldValue::Variant { .. }) {
                return None;
            }
            let mut widget = widget.clone();
            widget.value = match same_value(&widget.value, &entry.value) {
                true => widget.value,
                false => entry.value.clone(),
            };
            widget.mixed = entry.mixed;
            updates.push((key, widget));
        }
    }

    for (key, mut widget, mark) in marks {
        update_mark(world, &mut widget, mark);
        if let Some(stored) = world.resource_mut::<DetailsIndex>().fields.get_mut(&key) {
            stored.mark = Some(widget);
        }
    }
    if let Some(group) = world
        .resource_mut::<DetailsIndex>()
        .groups
        .get_mut(&component.key)
    {
        for (row, entry) in group.layout.iter_mut().zip(&component.fields) {
            if row.items != entry.items || row.item != entry.item || row.shown != entry.shown {
                row.shown.clone_from(&entry.shown);
                row.items.clone_from(&entry.items);
                row.item.clone_from(&entry.item);
            }
        }
    }
    let mut changed = Vec::new();
    for (key, widget) in updates {
        show_value(world, &widget);
        changed.extend(widget.row);
        if let Some(stored) = world.resource_mut::<DetailsIndex>().fields.get_mut(&key) {
            stored.value = widget.value;
            stored.mixed = widget.mixed;
        }
    }
    Some(changed)
}

/// `component` with the angles that are shown for the rotations that they still describe.
fn with_shown_angles(world: &World, component: &ComponentDetails) -> ComponentDetails {
    let index = world.resource::<DetailsIndex>();
    let mut component = component.clone();
    for entry in &mut component.fields {
        if let FieldValue::Rotation(_) = entry.value
            && let Some(widget) = index
                .fields
                .get(&(component.key.clone(), entry.path.clone()))
            && same_value(&widget.value, &entry.value)
        {
            entry.value = widget.value.clone();
        }
    }
    component
}

/// Despawns the group of `component` and forgets its field widgets.
fn despawn_group(world: &mut World, component: &ComponentKey) {
    let mut index = world.resource_mut::<DetailsIndex>();
    let group = index.groups.remove(component);
    index.fields.retain(|(key, _), _| key != component);
    if let Some(group) = group
        && let Ok(entity) = world.get_entity_mut(group.entity)
    {
        entity.despawn();
    }
}

/// Sorts the children of the panel body so that the groups follow the order of `components`.
fn order_groups(world: &mut World, body: Entity, components: &[ComponentDetails]) {
    let index = world.resource::<DetailsIndex>();
    let order: HashMap<Entity, usize> = components
        .iter()
        .enumerate()
        .filter_map(|(position, component)| Some((index.group(&component.key.0)?, position)))
        .collect();
    if let Some(mut children) = world.get_mut::<Children>(body) {
        children.sort_by_key(|child| order.get(child).copied().unwrap_or(usize::MAX));
    }
}

/// Spawns the group of `component` at the end of the panel body, with its field rows if `state`
/// is expanded.
fn spawn_group(
    world: &mut World,
    body: Entity,
    component: &ComponentDetails,
    state: CollapseState,
) {
    let expanded = state.is_expanded();
    let icon = world
        .get_resource::<ComponentIcons>()
        .and_then(|icons| icons.of_component(&component.key.0))
        .map(String::from);
    let scene = component_group(
        component.name.clone(),
        component.memory.clone(),
        icon,
        !is_entity_section(&component.key),
    );
    let Some(group) = spawn_child_scene(world, body, scene) else {
        return;
    };
    let header = descendant_with::<InspectorDetailsHeader>(world, group);
    let ticks = expanded
        .then(|| spawn_ticks_row(world, group, component))
        .flatten();
    world.resource_mut::<DetailsIndex>().groups.insert(
        component.key.clone(),
        GroupWidget {
            entity: group,
            state,
            layout: component.fields.iter().map(RowLayout::new).collect(),
            header,
            ticks,
            marked: HashSet::default(),
        },
    );

    if let Some(toggle) = descendant_with::<FeathersDisclosureToggle>(world, group) {
        let mut toggle = world.entity_mut(toggle);
        toggle.insert(InspectorDetailsComponent(component.key.clone()));
        if expanded {
            toggle.insert(Checked);
        }
    }

    let Some(container) = descendant_with::<InspectorDetailsFields>(world, group) else {
        return;
    };
    if !expanded {
        if let Some(mut node) = world.get_mut::<Node>(container) {
            node.display = Display::None;
        }
        return;
    }

    if !component.fields.is_empty() {
        let mut split = ColumnSplit::default();
        if let Some(&fraction) = world
            .resource::<DetailsColumnSplits>()
            .0
            .get(&component.key)
        {
            split.fraction = fraction;
        }
        world
            .entity_mut(container)
            .insert((InspectorDetailsComponent(component.key.clone()), split));
    }

    spawn_fields(world, container, component, &component.fields, 0);
}

#[derive(Component, Debug, Default, Clone, Copy)]
pub(super) struct InspectorDetailsName;

#[derive(Component, Debug, Default, Clone, Copy)]
struct InspectorDetailsHeader;

fn component_group(name: String, memory: String, icon: Option<String>, menu: bool) -> impl Scene {
    let icon = icon.map(|icon| {
        bsn_list! {
            Node {
                width: px(16),
                height: px(16),
                flex_shrink: 0.0,
            }
            SvgIcon {
                svg: {icon},
            }
            ThemedIcon
            Pickable::IGNORE
        }
    });
    let menu = menu.then(|| bsn_list! { @menu_button() });
    bsn! {
        InspectorUi
        Node {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Stretch,
            border: px(1),
            border_radius: px(CARD_RADIUS),
            overflow: Overflow::clip(),
        }
        ThemeBackgroundColor(tokens::SUBPANE_BODY_BG)
        ThemeBorderColor(tokens::CARD_BORDER)
        Children [
            InspectorDetailsHeader
            Node {
                display: Display::Flex,
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(6),
                height: px(26),
                flex_shrink: 0.0,
                padding: UiRect {
                    left: px(8),
                    right: px(CARD_PADDING - WRITE_BAR_WIDTH),
                },
                border: UiRect::right(px(WRITE_BAR_WIDTH)),
            }
            ThemeBackgroundColor(tokens::CARD_HEADER_BG)
            ThemeBorderColor(tokens::CARD_HEADER_BG)
            EntityCursor::System(SystemCursorIcon::Pointer)
            on(toggle_on_header_click)
            InheritableThemeTextColor(tokens::LISTROW_TEXT)
            InheritableFont {
                font: FontSourceTemplate::Families(fonts::SANS),
                font_size: size::SMALL_FONT,
                weight: FontWeight::MEDIUM,
            }
            Children [
                ThemedText
                Node {
                    flex_grow: 1.0,
                    flex_basis: px(0),
                    align_items: AlignItems::Center,
                }
                Children [
                    @FeathersDisclosureToggle
                    on(inspector_details_toggled)
                ]
                --
                ThemedText
                Node {
                    min_width: px(0),
                    align_items: AlignItems::Center,
                    column_gap: px(6),
                    overflow: Overflow::clip(),
                }
                Children [
                    {icon}
                    --
                    @caption(name)
                    InspectorDetailsName
                    ThemeTextColor(tokens::LISTROW_TEXT)
                    Node {
                        flex_shrink: 0.0,
                    }
                    TextLayout {
                        linebreak: LineBreak::NoWrap,
                    }
                ]
                --
                ThemedText
                Node {
                    flex_grow: 1.0,
                    flex_basis: px(0),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::FlexEnd,
                    column_gap: px(6),
                }
                Children [
                    @note_node()
                    --
                    @caption(memory)
                    Node {
                        flex_shrink: 0.0,
                    }
                    TextLayout {
                        linebreak: LineBreak::NoWrap,
                    }
                    ThemeTextColor(tokens::TEXT_DIM)
                    --
                    {menu}
                ]
            ]
            --
            InspectorDetailsFields
            Node {
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                row_gap: px(4),
                padding: {UiRect::all(px(CARD_PADDING)).with_right(px(0))},
            }
            Propagate::<ThemeContext>(ThemeContext(SurfaceLevel::Base))
            InheritableThemeTextColor(tokens::TEXT_MAIN)
            InheritableFont {
                font: FontSourceTemplate::Families(fonts::SANS),
                font_size: size::SMALL_FONT,
                weight: FontWeight::NORMAL,
            }
        ]
    }
}
