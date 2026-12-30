//! Adding, removing and moving the items of lists, maps and sets.

use core::{any::TypeId, fmt, str::FromStr};

use alloc::{
    borrow::Cow,
    boxed::Box,
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_a11y::AccessibilityNode;
use bevy_ecs::{
    component::Component,
    entity::Entity,
    event::EntityEvent,
    hierarchy::ChildOf,
    observer::On,
    reflect::{AppTypeRegistry, ReflectComponent},
    system::{Commands, InRef},
    template::template,
    world::World,
};
use bevy_feathers::{
    constants::{fonts, size},
    controls::{ButtonVariant, FeathersToolButton},
    display::caption,
    theme::{ThemeTextColor, ThemedText},
    tokens,
};
use bevy_input::{
    keyboard::{KeyCode, KeyboardInput},
    ButtonState,
};
use bevy_input_focus::FocusedInput;
use bevy_log::warn;
use bevy_operations::{
    args::OperationArgs,
    menu::OperationContextMenu,
    operation::{
        AvailabilitySystem, Operation, OperationOutcome, OperationParam, OperationSystem,
        ReasonSystem,
    },
    ui::RunOperation,
};
use bevy_reflect::{
    ParsedPath, PartialReflect, ReflectMut, ReflectPath, ReflectRef, TypeInfo, TypeRegistry,
};
use bevy_remote::schemas::index::TypeSchema;
use bevy_scene::{bsn, on, Scene};
use bevy_text::{
    EditableText, FontSourceTemplate, FontWeight, Placeholder, TextEditChange, TextFont,
};
use bevy_ui::{
    prelude::AccessibleLabel, px, AlignItems, Display, FlexDirection, InteractionDisabled, Node,
    UiRect,
};
use bevy_ui_widgets::{popover::PopoverSide, Activate};

use super::{
    edit::{change_component, field_annotations, type_at},
    menu::dots_button,
    rows::{set_text, spawn_child_scene, spawn_text_input},
    several::lists_differ,
    shown::shown_at,
    sync::refresh_details_panel,
    types::FieldType,
    ComponentDetails, ComponentKey, DetailsIndex, DetailsShownItems, FieldEntry,
};
use crate::{
    entity_tree::InspectorUi,
    operation_tooltip::{described_tooltip, operation_tooltip, TooltipParts},
    InspectorDetails, InspectorSource,
};

/// The name of the context menu on the rows of the items of lists, maps and sets. The operations in
/// it get the [`ComponentKey`] as the text `component`, the path of the list, map or set as the text
/// `path`, and the [`ItemKey`] as the text `item`.
pub const ITEM_CONTEXT_MENU: &str = "inspector.item";

/// What can be added to the list, map or set that a row shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldItems {
    /// The number of items.
    pub len: usize,
    /// Whether an item is added with a key, as in a map or a set.
    pub is_keyed: bool,
    /// Why no item can be added.
    pub problem: Option<String>,
}

impl FieldItems {
    /// Whether a row for `new` has the same buttons.
    pub(super) fn has_layout_of(&self, new: &Self) -> bool {
        self.is_keyed == new.is_keyed && self.problem == new.problem
    }
}

/// The place of an item in the list, map or set it can be removed from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldItem {
    /// The path of the list, map or set.
    pub list: String,
    /// Which item it is.
    pub key: ItemKey,
    /// The number of items.
    pub len: usize,
}

impl FieldItem {
    /// Why the item cannot be changed on all selected entities at once.
    fn problem(&self, world: &World, args: &OperationArgs) -> Option<String> {
        let ItemKey::Index(_) = self.key else {
            return None;
        };
        let component = args.get::<String>("component")?;
        let index = world.get_resource::<DetailsIndex>()?;
        let entity = index.selection.as_ref()?.entity;
        lists_differ(world, component, &self.list, entity, &index.others)
            .then(|| LISTS_DIFFER.to_string())
    }
}

/// Identifies an item of a list, map or set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemKey {
    /// The index in a list.
    Index(usize),
    /// The text of the key in a map, or of the item in a set.
    Key(String),
}

impl fmt::Display for ItemKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Index(index) => index.fmt(f),
            Self::Key(key) => f.write_str(key),
        }
    }
}

/// A change to the items of a list, map or set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemChange {
    /// Adds an item with the default of its type to the end of a list.
    Add,
    /// Adds an item with this key to a map, or this item to a set.
    AddKey(String),
    /// Removes an item.
    Remove(ItemKey),
    /// Moves an item of a list to another index.
    Move {
        /// The index of the item.
        from: usize,
        /// The index it gets.
        to: usize,
    },
}

/// A request to change the items of a list, map or set in a component of an inspected entity.
///
/// It is applied like a [`FieldEdit`](super::FieldEdit), and not for an entity with
/// [`InspectorDetails`]. An item with an index is not removed or moved while the entities have different
/// items in the list, see [`has_same_items`].
#[derive(EntityEvent, Debug, Clone)]
pub struct ItemEdit {
    /// The inspected entity holding the component.
    #[event_target]
    pub entity: Entity,
    /// The world the inspected entity is from.
    pub source: InspectorSource,
    /// The key of the component.
    pub component: String,
    /// The path of the list, map or set within the component, in [`bevy_reflect::GetPath`] syntax.
    pub path: String,
    /// What changes.
    pub change: ItemChange,
    /// The other selected entities, which are changed too if they have the item.
    pub others: Vec<Entity>,
}

/// What can be added to `value` of the type `ty`, if it is a list, map or set.
pub(super) fn items_of(value: &dyn PartialReflect, ty: FieldType<'_>) -> Option<FieldItems> {
    let no_key = || {
        let can_type = key_type(value).is_some_and(|key| parse_key("0", key).is_some());
        (!can_type).then(|| "Only keys that are a text or a whole number can be added".to_string())
    };
    let (len, is_keyed, problem) = match value.reflect_ref() {
        ReflectRef::List(list) => (list.len(), false, ty.no_default_item(value)),
        ReflectRef::Map(map) => {
            let problem = no_key().or_else(|| ty.no_default_item(value));
            (map.len(), true, problem)
        }
        ReflectRef::Set(set) => (set.len(), true, no_key()),
        _ => return None,
    };
    Some(FieldItems {
        len,
        is_keyed,
        problem,
    })
}

/// The type of the keys of a map or the items of a set.
fn key_type(value: &dyn PartialReflect) -> Option<TypeId> {
    match value.get_represented_type_info()? {
        TypeInfo::Map(info) => Some(info.key_ty().id()),
        TypeInfo::Set(info) => Some(info.value_ty().id()),
        _ => None,
    }
}

fn parse_key(text: &str, key: TypeId) -> Option<Box<dyn PartialReflect>> {
    fn number<T: FromStr + PartialReflect>(text: &str) -> Option<Box<dyn PartialReflect>> {
        let number: T = text.trim().parse().ok()?;
        Some(Box::new(number))
    }
    macro_rules! numbers {
        ($($number:ty),*) => {
            $(if key == TypeId::of::<$number>() {
                return number::<$number>(text);
            })*
        };
    }
    if key == TypeId::of::<String>() {
        return Some(Box::new(text.to_string()));
    }
    if key == TypeId::of::<Cow<'static, str>>() {
        return Some(Box::new(Cow::<'static, str>::Owned(text.to_string())));
    }
    numbers!(u8, u16, u32, u64, u128, usize, i8, i16, i32, i64, i128, isize);
    None
}

fn holds_key(value: &dyn PartialReflect, key: &dyn PartialReflect) -> bool {
    match value.reflect_ref() {
        ReflectRef::Map(map) => map.get(key).is_some(),
        ReflectRef::Set(set) => set.contains(key),
        _ => false,
    }
}

/// The key that `text` stands for, or why it cannot be added to `value`.
fn new_key(value: &dyn PartialReflect, text: &str) -> Result<Box<dyn PartialReflect>, String> {
    let key = key_type(value).ok_or("Nothing can be added with a key")?;
    let key = parse_key(text, key).ok_or_else(|| format!("`{text}` does not fit the key"))?;
    match holds_key(value, &*key) {
        true => Err(format!("`{text}` is there already")),
        false => Ok(key),
    }
}

/// Whether the lists, maps or sets at `path` of two values have the same items.
pub fn has_same_items(left: &dyn PartialReflect, right: &dyn PartialReflect, path: &str) -> bool {
    let items = |value| match path {
        "" => Some(value),
        path => path.reflect_element(value).ok(),
    };
    match (items(left), items(right)) {
        (Some(left), Some(right)) => {
            left.reflect_partial_eq(right) == Some(true)
                || format!("{left:?}") == format!("{right:?}")
        }
        (left, right) => left.is_none() && right.is_none(),
    }
}

impl ItemChange {
    /// Whether it is about an item at an index, which can be another one in the list of another entity.
    pub fn has_index(&self) -> bool {
        matches!(self, Self::Remove(ItemKey::Index(_)) | Self::Move { .. })
    }
}

/// Applies `change` to the list, map or set at `path` of `target`, or returns why it cannot be made.
pub fn change_items(
    target: &mut dyn PartialReflect,
    path: &str,
    change: &ItemChange,
    registry: &TypeRegistry,
) -> Result<(), String> {
    change_in(target, path, change, FieldType::Reflected(registry))
}

/// Applies `change` like [`change_items`]. The type of `target` is only described by `schema`, see
/// [`described_field_entries`](super::described_field_entries).
pub fn change_described_items(
    target: &mut dyn PartialReflect,
    path: &str,
    change: &ItemChange,
    schema: TypeSchema<'_>,
) -> Result<(), String> {
    change_in(target, path, change, FieldType::Described(Some(schema)))
}

/// The item that [`ItemChange::Add`] adds to the list `value`.
pub fn default_item(
    value: &dyn PartialReflect,
    registry: &TypeRegistry,
) -> Option<Box<dyn PartialReflect>> {
    FieldType::Reflected(registry).default_item(value)
}

fn change_in(
    target: &mut dyn PartialReflect,
    path: &str,
    change: &ItemChange,
    ty: FieldType<'_>,
) -> Result<(), String> {
    if field_annotations(target, path, ty).read_only {
        return Err(format!("`{path}` is read-only"));
    }
    let missing = || format!("there is nothing at `{path}`");
    let accesses = ParsedPath::parse(path).map_err(|_| missing())?;
    let ty = type_at(target, &accesses, ty);
    let value = accesses
        .reflect_element_mut(target)
        .map_err(|_| missing())?;
    let new = |value: &dyn PartialReflect| {
        ty.default_item(value)
            .ok_or("the type of the items has no default")
    };
    match change {
        ItemChange::Add => {
            let item = new(value)?;
            if let ReflectMut::List(list) = value.reflect_mut() {
                list.push(item);
                return Ok(());
            }
        }
        ItemChange::AddKey(text) => {
            let key = new_key(value, text)?;
            if let ReflectRef::Map(_) = value.reflect_ref() {
                let item = new(value)?;
                if let ReflectMut::Map(map) = value.reflect_mut() {
                    map.insert_boxed(key, item);
                    return Ok(());
                }
            }
            if let ReflectMut::Set(set) = value.reflect_mut() {
                set.insert_boxed(key);
                return Ok(());
            }
        }
        ItemChange::Remove(ItemKey::Index(index)) => {
            if let ReflectMut::List(list) = value.reflect_mut()
                && *index < list.len()
            {
                list.remove(*index);
                return Ok(());
            }
        }
        ItemChange::Remove(ItemKey::Key(text)) => {
            let key = key_type(value).and_then(|key| parse_key(text, key));
            if let Some(key) = key.filter(|key| holds_key(value, &**key)) {
                match value.reflect_mut() {
                    ReflectMut::Map(map) => {
                        map.remove(&*key);
                    }
                    ReflectMut::Set(set) => {
                        set.remove(&*key);
                    }
                    _ => {}
                }
                return Ok(());
            }
        }
        ItemChange::Move { from, to } => {
            if let ReflectMut::List(list) = value.reflect_mut()
                && *from.max(to) < list.len()
            {
                let item = list.remove(*from);
                list.insert(*to, item);
                return Ok(());
            }
        }
    }
    Err(format!("`{path}` has no such item"))
}

/// Observer that applies an [`ItemEdit`] to the component of the inspected entities.
pub(crate) fn apply_item_edit(edit: On<ItemEdit>, mut commands: Commands) {
    let edit = edit.event().clone();
    if edit.source != InspectorSource::Local {
        return;
    }
    commands.queue(move |world: &mut World| {
        if edit.change.has_index()
            && lists_differ(
                world,
                &edit.component,
                &edit.path,
                edit.entity,
                &edit.others,
            )
        {
            warn!("`{}` was not changed: {LISTS_DIFFER}", edit.component);
            return;
        }
        for &entity in core::iter::once(&edit.entity).chain(&edit.others) {
            if world.get::<InspectorDetails>(entity).is_some() {
                continue;
            }
            change_component(world, entity, &edit.component, |value, registry, _| {
                let value = value.as_partial_reflect_mut();
                let changed = change_items(value, &edit.path, &edit.change, registry);
                if let Err(problem) = &changed {
                    warn!("`{}` was not changed: {problem}", edit.component);
                }
                (changed.is_ok(), ())
            });
        }
        refresh_details_panel(world);
    });
}

/// Sends an [`ItemEdit`] for the entity the details panel shows.
fn send_item_edit(world: &mut World, component: &str, path: &str, change: ItemChange) -> bool {
    let key = match &change {
        ItemChange::Add => Some(None),
        ItemChange::AddKey(key) => Some(Some(key.clone())),
        _ => None,
    };
    if let (Some(key), Some(items)) = (key, items_at(world, component, path)) {
        let now = shown_at(world, component, path);
        let mut shown = world.resource_mut::<DetailsShownItems>();
        shown.show_added(component, path, now, items.len, key);
    }
    let index = world.resource::<DetailsIndex>();
    let others = index.others.clone();
    let Some(selection) = index.selection.clone() else {
        return false;
    };
    world.trigger(ItemEdit {
        entity: selection.entity,
        source: selection.source,
        component: component.into(),
        path: path.into(),
        change,
        others,
    });
    world.flush();
    refresh_details_panel(world);
    true
}

/// The row of the details panel for the list, map or set at `path` of a component.
fn items_at(world: &World, component: &str, path: &str) -> Option<FieldItems> {
    let group = world
        .get_resource::<DetailsIndex>()?
        .groups
        .get(component)?;
    let mut rows = group.layout.iter();
    rows.find(|row| row.path == path && row.items.is_some())?
        .items
        .clone()
}

/// The item that the arguments of an operation name, if the details panel has a row for it.
fn item_in(world: &World, args: &OperationArgs) -> Option<FieldItem> {
    let component = args.get::<String>("component")?;
    let path = args.get::<String>("path")?;
    let key = args.get::<String>("item")?;
    let index = world.get_resource::<DetailsIndex>()?;
    let mut rows = index.groups.get(component.as_str())?.layout.iter();
    rows.find_map(|row| {
        let item = row.item.as_ref()?;
        (item.list == *path && item.key.to_string() == *key).then(|| item.clone())
    })
}

const COMPONENT: OperationParam =
    OperationParam::new::<String>("component", "The type path of the component");
const PATH: OperationParam =
    OperationParam::new::<String>("path", "The path of the list, map or set in the component");
const ITEM: OperationParam = OperationParam::new::<String>(
    "item",
    "The index in a list, the key in a map or the item of a set",
);

const NO_ITEM: &str = "The details panel does not show this item";
const LISTS_DIFFER: &str = "The selected entities have different items in this list";

/// Adds an item to a list, map or set of the entity the details panel shows.
pub struct AddItem;

impl AddItem {
    fn problem(world: &World, args: &OperationArgs) -> Option<String> {
        let component = args.get::<String>("component")?;
        let path = args.get::<String>("path")?;
        let Some(items) = items_at(world, component, path) else {
            return Some("The details panel does not show this list".into());
        };
        items
            .problem
            .or_else(|| match (items.is_keyed, args.get::<String>("key")) {
                (true, None) => Some("A key is needed".into()),
                (false, Some(_)) => Some("A list has no keys".into()),
                (true, Some(key)) => key_problem(world, component, path, key),
                (false, None) => None,
            })
    }
}

impl Operation for AddItem {
    const ID: &'static str = "inspector.item.add";
    const LABEL: &'static str = "Add Item";
    const DESCRIPTION: &'static str = "Adds an item with the default of its type";
    const PARAMETERS: &'static [OperationParam] = &[
        COMPONENT,
        PATH,
        OperationParam::new::<String>("key", "The key in a map, or the item of a set").optional(),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let change = match args.get::<String>("key") {
                Some(key) => ItemChange::AddKey(key.clone()),
                None => ItemChange::Add,
            };
            outcome(send_item_edit(
                world,
                args.required::<String>("component"),
                args.required::<String>("path"),
                change,
            ))
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| Self::problem(world, args).is_none(),
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| Self::problem(world, args),
        ))
    }
}

/// Removes an item from a list, map or set of the entity the details panel shows.
pub struct RemoveItem;

impl RemoveItem {
    fn problem(world: &World, args: &OperationArgs) -> Option<String> {
        match item_in(world, args) {
            Some(item) => item.problem(world, args),
            None => Some(NO_ITEM.into()),
        }
    }
}

impl Operation for RemoveItem {
    const ID: &'static str = "inspector.item.remove";
    const LABEL: &'static str = "Remove";
    const DESCRIPTION: &'static str = "Removes the item";
    const PARAMETERS: &'static [OperationParam] = &[COMPONENT, PATH, ITEM];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(item) = item_in(world, args) else {
                return OperationOutcome::Canceled;
            };
            let component = args.required::<String>("component");
            outcome(send_item_edit(
                world,
                component,
                &item.list,
                ItemChange::Remove(item.key),
            ))
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| Self::problem(world, args).is_none(),
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| Self::problem(world, args),
        ))
    }
}

/// Moves an item of a list of the entity the details panel shows up or down.
pub struct MoveItem;

impl MoveItem {
    fn change(world: &World, args: &OperationArgs) -> Result<(String, ItemChange), String> {
        let item = item_in(world, args).ok_or(NO_ITEM)?;
        let ItemKey::Index(from) = item.key else {
            return Err("Only the items of a list have an order".into());
        };
        if let Some(problem) = item.problem(world, args) {
            return Err(problem);
        }
        let to = args
            .get::<i64>("by")
            .and_then(|by| i64::try_from(from).ok()?.checked_add(*by))
            .and_then(|to| usize::try_from(to).ok())
            .filter(|to| *to < item.len)
            .ok_or("The item is at the end of its list")?;
        Ok((item.list, ItemChange::Move { from, to }))
    }
}

impl Operation for MoveItem {
    const ID: &'static str = "inspector.item.move";
    const LABEL: &'static str = "Move Item";
    const DESCRIPTION: &'static str = "Moves the item to another place in its list";
    const PARAMETERS: &'static [OperationParam] = &[
        COMPONENT,
        PATH,
        ITEM,
        OperationParam::new::<i64>("by", "The number of places to move down, or up if negative"),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Ok((list, change)) = Self::change(world, args) else {
                return OperationOutcome::Canceled;
            };
            let component = args.required::<String>("component");
            outcome(send_item_edit(world, component, &list, change))
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| Self::change(world, args).is_ok(),
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| Self::change(world, args).err(),
        ))
    }
}

fn outcome(is_sent: bool) -> OperationOutcome {
    match is_sent {
        true => OperationOutcome::Finished,
        false => OperationOutcome::Canceled,
    }
}

/// The button in the row of an item that opens its context menu.
#[derive(Component, Debug, Default, Clone, Copy)]
pub struct InspectorItemMenuButton;

/// The button in the row of a list that adds an item.
#[derive(Component, Debug, Default, Clone, Copy)]
pub struct InspectorAddItemButton;

/// Adds the buttons for the items of `entry` to the end of `row`, returning the first one.
pub(super) fn spawn_item_buttons(
    world: &mut World,
    row: Entity,
    component: &ComponentDetails,
    entry: &FieldEntry,
) -> Option<Entity> {
    let args = |path: &str| {
        OperationArgs::new()
            .with("component", component.key.0.to_string())
            .with("path", path.to_string())
    };
    let mut first = None;
    if entry.items.as_ref().is_some_and(|items| !items.is_keyed) {
        let run = RunOperation::new::<AddItem>().with_args(args(&entry.path));
        first = spawn_child_scene(world, row, add_button());
        if let Some(button) = first {
            world
                .entity_mut(button)
                .insert((run, InspectorAddItemButton));
        }
    }
    if let Some(item) = &entry.item {
        let menu = OperationContextMenu::new(ITEM_CONTEXT_MENU)
            .with_args(args(&item.list).with("item", item.key.to_string()));
        world.entity_mut(row).insert(menu);
        let button = spawn_child_scene(world, row, dots_button("Item menu"));
        if let Some(button) = button {
            world.entity_mut(button).insert(InspectorItemMenuButton);
        }
        first = first.or(button);
    }
    first
}

fn plus_button() -> impl Scene {
    bsn! {
        InspectorUi
        @FeathersToolButton {
            @caption: bsn! {
                @caption("+")
                TextFont {
                    font: FontSourceTemplate::Families(fonts::SANS),
                    font_size: size::HEADER_FONT,
                    weight: FontWeight::NORMAL,
                }
            },
            @variant: ButtonVariant::Plain,
        }
        Node {
            width: size::ICON_BUTTON,
            min_width: size::ICON_BUTTON,
            height: size::ICON_BUTTON,
            padding: UiRect::all(px(0)),
            flex_shrink: 0.0,
        }
        AccessibilityNode(accesskit::Node::new(accesskit::Role::Button))
        template(|_| Ok(AccessibleLabel::new("Add item")))
    }
}

fn add_button() -> impl Scene {
    bsn! {
        @plus_button()
        @operation_tooltip(PopoverSide::Top)
    }
}

/// The line below the row of a map or a set that adds an item with a typed key.
#[derive(Component, Debug, Clone)]
pub struct InspectorNewKey {
    /// The key of the component.
    pub component: ComponentKey,
    /// The path of the map or set.
    pub path: String,
    /// The text input for the key.
    pub input: Entity,
    /// The button that adds the item.
    pub button: Entity,
    /// The line that says why the key cannot be added.
    pub problem: Entity,
}

/// Why `text` cannot be added as a key of the map or set at `path`.
fn key_problem(world: &World, component: &str, path: &str, text: &str) -> Option<String> {
    let selection = world.get_resource::<DetailsIndex>()?.selection.as_ref()?;
    if selection.source != InspectorSource::Local {
        return None;
    }
    let registry = world.get_resource::<AppTypeRegistry>()?.read();
    let value = registry
        .get_with_type_path(component)?
        .data::<ReflectComponent>()?
        .reflect(world.get_entity(selection.entity).ok()?)?
        .as_partial_reflect();
    let value = match path {
        "" => value,
        path => path.reflect_element(value).ok()?,
    };
    new_key(value, text).err()
}

/// Spawns the line that adds an item with a key below the row of `entry`, if it is a map or a set.
pub(super) fn spawn_new_key(
    world: &mut World,
    container: Entity,
    component: &ComponentDetails,
    entry: &FieldEntry,
    padding: UiRect,
) -> Option<()> {
    let items = entry.items.as_ref().filter(|items| items.is_keyed)?;
    let column = Node {
        flex_direction: FlexDirection::Column,
        row_gap: px(2),
        padding,
        min_width: px(0),
        ..Default::default()
    };
    let line = Node {
        align_items: AlignItems::Center,
        column_gap: px(6),
        min_width: px(0),
        ..Default::default()
    };
    let root = (InspectorUi, ThemedText, column, ChildOf(container));
    let root = world.spawn(root).id();
    let line = world.spawn((InspectorUi, ThemedText, line, ChildOf(root)));
    let line = line.id();
    let input = spawn_text_input(world, line, px(0), 1.0)?;
    let button = spawn_child_scene(
        world,
        line,
        bsn! {
            @plus_button()
            @described_tooltip(PopoverSide::Top, |button, world| TooltipParts {
                label: Some("Add Item".into()),
                reason: world
                    .get::<InteractionDisabled>(button)
                    .map(|_| "Type a new key first".into()),
                ..Default::default()
            })
            on(add_key_on_activate)
        },
    )?;
    let problem = spawn_child_scene(world, root, caption(String::new()))?;
    world
        .entity_mut(problem)
        .insert(ThemeTextColor(tokens::TEXT_ACCENT));
    if let Some(mut node) = world.get_mut::<Node>(problem) {
        node.display = Display::None;
    }
    world.entity_mut(button).insert(InteractionDisabled);
    world
        .entity_mut(input)
        .insert(Placeholder::new("New key"))
        .observe(check_key)
        .observe(add_key_on_enter);
    let reason = items.problem.clone();
    world.entity_mut(root).insert(InspectorNewKey {
        component: component.key.clone(),
        path: entry.path.clone(),
        input,
        button,
        problem,
    });
    if reason.is_some() {
        world.entity_mut(line).despawn();
        show_problem(world, problem, reason);
    }
    Some(())
}

fn show_problem(world: &mut World, line: Entity, problem: Option<String>) {
    if let Some(mut node) = world.get_mut::<Node>(line) {
        node.display = match problem {
            Some(_) => Display::Flex,
            None => Display::None,
        };
    }
    set_text(world, line, problem.unwrap_or_default());
}

/// The line that `entity` is in, and the key typed there.
fn typed_key(world: &World, mut entity: Entity) -> Option<(InspectorNewKey, String)> {
    let line = loop {
        if let Some(line) = world.get::<InspectorNewKey>(entity) {
            break line.clone();
        }
        entity = world.get::<ChildOf>(entity)?.parent();
    };
    let text = world.get::<EditableText>(line.input)?.value().to_string();
    Some((line, text))
}

fn check_key(change: On<TextEditChange>, mut commands: Commands) {
    let input = change.event_target();
    commands.queue(move |world: &mut World| {
        let Some((line, text)) = typed_key(world, input) else {
            return;
        };
        let problem = match text.is_empty() {
            true => None,
            false => key_problem(world, &line.component.0, &line.path, &text),
        };
        let mut button = world.entity_mut(line.button);
        match text.is_empty() || problem.is_some() {
            true => button.insert(InteractionDisabled),
            false => button.remove::<InteractionDisabled>(),
        };
        show_problem(world, line.problem, problem);
    });
}

fn add_key(world: &mut World, entity: Entity) {
    let Some((line, text)) = typed_key(world, entity) else {
        return;
    };
    let component = &line.component.0;
    if text.is_empty() || key_problem(world, component, &line.path, &text).is_some() {
        return;
    }
    send_item_edit(world, component, &line.path, ItemChange::AddKey(text));
}

fn add_key_on_activate(activate: On<Activate>, mut commands: Commands) {
    let button = activate.entity;
    commands.queue(move |world: &mut World| add_key(world, button));
}

fn add_key_on_enter(key: On<FocusedInput<KeyboardInput>>, mut commands: Commands) {
    if key.input.state == ButtonState::Pressed
        && matches!(key.input.key_code, KeyCode::Enter | KeyCode::NumpadEnter)
    {
        let input = key.event_target();
        commands.queue(move |world: &mut World| add_key(world, input));
    }
}
