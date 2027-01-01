//! A panel showing the components of the selected entity, and the systems that keep it in sync.

mod annotations;
mod asset;
mod edit;
mod entity_section;
mod filter;
mod items;
mod marks;
mod menu;
mod notes;
mod rotation;
mod rows;
mod several;
mod shown;
mod sync;
mod tick_log;
mod ticks;
mod types;
mod walk;

#[cfg(test)]
mod tests;

pub use annotations::FieldAnnotations;
pub use asset::{AssetFieldWidget, InspectorAsset};
pub(crate) use filter::sync_details_filter_input;
pub use filter::{
    inspector_details_filter_changed, DetailsFilter, DetailsFilterInput, DetailsFilterState,
};
pub use items::{
    change_described_items, change_items, default_item, has_same_items, AddItem, FieldItem,
    FieldItems, InspectorAddItemButton, InspectorItemMenuButton, InspectorNewKey, ItemChange,
    ItemEdit, ItemKey, MoveItem, RemoveItem, ITEM_CONTEXT_MENU,
};
pub use menu::{CopyTypePath, InspectorDetailsMenuButton};
pub use notes::{ComponentNote, ComponentNotes};
pub use sync::sync_details_panel;
pub(crate) use tick_log::{record_tick_time, TickLog};
pub use walk::{described_field_entries, described_field_entry, field_entries, field_entry};

pub use edit::{write_described_field, write_field};
pub use marks::{FieldMark, FieldMarkEdit, InspectorFieldMark};
pub use several::{compare_fields, FieldMixed};
pub(crate) use shown::scroll_to_shown_item;
pub use shown::{DetailsShownItems, InspectorShowItemsButton, ShownItems};
#[cfg(feature = "remote")]
pub(crate) use types::FieldType;

pub(crate) use edit::apply_field_edit;
#[cfg(feature = "remote")]
pub(crate) use edit::type_at;
pub(crate) use items::apply_item_edit;
#[cfg(test)]
pub(crate) use sync::inspect_components;

use core::{any::TypeId, borrow::Borrow};

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::PropagateOver;
use bevy_color::Color;
use bevy_ecs::{
    change_detection::{ComponentTicks, DetectChanges, DetectChangesMut, Tick},
    component::{Component, ComponentId, ComponentInfo},
    entity::Entity,
    event::EntityEvent,
    hierarchy::Children,
    observer::On,
    query::{Added, Changed, With},
    reflect::{AppTypeRegistry, ReflectComponent, ReflectResource},
    resource::Resource,
    system::{Query, Res, ResMut},
    template::template,
    world::World,
};
use bevy_feathers::{
    constants::{fonts, size},
    containers::{subpane, subpane_body, subpane_header},
    controls::{format_number, FeathersScrollbar, FeathersTextInput},
    display::caption,
    theme::{ThemeTextColor, ThemedText},
    tokens,
};
use bevy_math::DVec3;
use bevy_platform::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_scene::{bsn, on, Scene};
use bevy_text::{FontSourceTemplate, FontWeight, Placeholder, TextFont};
use bevy_ui::{
    percent, px, widget::Text, AlignItems, Display, FlexDirection, Node, Overflow, PositionType,
    UiRect,
};
use bevy_ui_widgets::{ControlOrientation, NumericRange, NumericValue, ScrollArea, ValueChange};
use bevy_utils::prelude::DebugName;

use self::{marks::MarkWidget, walk::read_only};
use crate::{
    column_split::ColumnSplit, entity_tree::InspectorUi, list_helpers::filter_field,
    InspectableEntity, InspectorAlsoSelected, InspectorSelection, InspectorSource,
};

/// The deepest nesting level whose fields are rendered.
///
/// This bounds how many widgets one selection spawns: without a limit, deeply nested values
/// would build thousands of rows on every rebuild.
const MAX_DEPTH: usize = 4;
/// The horizontal indent of a field row per nesting level, in logical pixels.
const INDENT: f32 = 12.0;
/// The corner radius of a component card and of the blocks inside it, in logical pixels.
const CARD_RADIUS: f32 = 5.0;
/// The padding inside a component card and the blocks inside it, in logical pixels.
///
/// Field rows reach the right edge of their card or block and hold the right padding themselves,
/// so that their write bars line up along that edge.
const CARD_PADDING: f32 = 6.0;

/// Marker for the scrollable column holding the component groups of the details panel.
#[derive(Component, Debug, Default, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
pub struct InspectorDetailsBody;

/// Marker for the empty node above the scrolling component groups of the details panel. An app can add
/// its own controls to it, such as a button.
#[derive(Component, Debug, Default, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
pub struct InspectorDetailsToolbar;

/// The name of the context menu on the headers of the component groups of the local world. The
/// operations in it get the entity as the argument `entity` and the [`ComponentKey`] as the text
/// `component`.
pub const COMPONENT_CONTEXT_MENU: &str = "inspector.component";

/// The name of the context menu on the headers of the component groups of a remote world. The
/// operations in it get the [`ComponentKey`] as the text `component`.
pub const REMOTE_COMPONENT_CONTEXT_MENU: &str = "inspector.remote.component";

/// Marker for the body of a component group, which holds the field rows of that component.
#[derive(Component, Debug, Default, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
pub struct InspectorDetailsFields;

/// The components the details panel leaves out, such as a marker that a tool puts on the selected
/// entity.
#[derive(Resource, Clone, Debug, Default)]
pub struct InspectorHiddenComponents(HashSet<TypeId>);

impl InspectorHiddenComponents {
    /// Leaves `C` out of the details panel.
    pub fn hide<C: Component>(&mut self) -> &mut Self {
        self.0.insert(TypeId::of::<C>());
        self
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = TypeId> {
        self.0.iter().copied()
    }
}

/// Identifies a component in the details panel, independently of the world it lives in.
///
/// This is the full type path of the component, so it is the same for every entity and across
/// runs. Components without a type registration use [`ComponentInfo::name`] instead, or their
/// [`ComponentId`] when the `debug` feature of `bevy_utils` is disabled and no name is recorded.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Reflect)]
#[reflect(Debug, Clone, PartialEq, Hash)]
pub struct ComponentKey(pub Arc<str>);

impl ComponentKey {
    /// The key of the component `id` in `world`.
    pub fn of(world: &World, id: ComponentId) -> Self {
        let Some(info) = world.components().get_info(id) else {
            return Self::from(format!("{id:?}").as_str());
        };
        let registered = info.type_id().and_then(|type_id| {
            let registry = world.get_resource::<AppTypeRegistry>()?.read();
            Some(Self::from(registry.get(type_id)?.type_info().type_path()))
        });
        registered.unwrap_or_else(|| {
            if DebugName::ENABLED {
                Self::from(&*ComponentInfo::name(info))
            } else {
                Self::from(format!("{id:?}").as_str())
            }
        })
    }
}

impl From<&str> for ComponentKey {
    fn from(path: &str) -> Self {
        Self(Arc::from(path))
    }
}

impl Borrow<str> for ComponentKey {
    fn borrow(&self) -> &str {
        &self.0
    }
}

/// The body of a block grouping the fields of a struct, which holds the rows of those fields.
#[derive(Component, Debug, Default, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
pub struct InspectorFieldGroupBody;

/// The toggle that collapses a block grouping the fields of a struct, and the body it hides.
#[derive(Component, Debug, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Clone)]
pub struct InspectorFieldGroupToggle(pub Entity);

/// A button of a segmented variant control, and the index of the variant it selects.
#[derive(Component, Debug, Default, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
pub struct InspectorSegment(pub usize);

/// A number input for one angle of a rotation, and the index of the axis it turns around.
#[derive(Component, Debug, Default, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
pub struct InspectorAngle(pub usize);

/// The [`ComponentKey`] of the component a group's toggle or field container belongs to.
#[derive(Component, Debug, Clone, Reflect)]
#[reflect(Component, Debug, Clone)]
pub struct InspectorDetailsComponent(pub ComponentKey);

/// The kind of widget a field value is rendered with, as returned by [`FieldValue::kind`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Reflect)]
#[reflect(Debug, Default, Clone, PartialEq)]
pub enum FieldKind {
    /// A checkbox.
    Bool,
    /// A number input.
    Number,
    /// A number input in degrees for each of the X, Y and Z axes.
    Rotation,
    /// A text input.
    Text,
    /// A color picker and a text input holding its hexadecimal value.
    Color,
    /// A select listing the variants an enum can switch to.
    Variant,
    /// The widget of an [`AssetFieldWidget`], or a text input for the path of an asset.
    Asset,
    /// A plain text label.
    #[default]
    Label,
}

/// The value of a field, in the form the panel renders it.
///
/// [`FieldValue::kind`] gives the matching [`FieldKind`].
#[derive(Debug, Clone, PartialEq)]
pub enum FieldValue {
    /// A boolean value.
    Bool(bool),
    /// A numeric value, in the format of the widget that displays it.
    Number(NumericValue),
    /// The angles of a quaternion around the X, Y and Z axes in degrees, in the order
    /// [`EulerRot::YXZ`](bevy_math::EulerRot::YXZ).
    Rotation(DVec3),
    /// A string value.
    Text(String),
    /// A color value.
    Color(Color),
    /// The variants an enum can switch to, and the index of the current one.
    Variant {
        /// The names of the variants the enum can switch to.
        variants: Vec<String>,
        /// The index of the current variant in `variants`.
        selected: usize,
    },
    /// The asset a handle points to.
    Asset {
        /// The type path of the asset, or an empty text if it is not known.
        asset_type: String,
        /// The path of the asset. `None` for a handle that points to no asset. One of an asset without a
        /// path is a [`Label`](Self::Label).
        path: Option<String>,
        /// The type path of the value that is in place of the asset, if there is one. See
        /// [`AssetValue`](bevy_remote::schemas::asset_value::AssetValue).
        value: Option<String>,
    },
    /// A read-only value with no dedicated widget, such as a container summary.
    Label(String),
}

impl FieldValue {
    /// The [`FieldKind`] of widget this value is rendered with.
    pub fn kind(&self) -> FieldKind {
        match self {
            FieldValue::Bool(_) => FieldKind::Bool,
            FieldValue::Number(_) => FieldKind::Number,
            FieldValue::Rotation(_) => FieldKind::Rotation,
            FieldValue::Text(_) => FieldKind::Text,
            FieldValue::Color(_) => FieldKind::Color,
            FieldValue::Variant { .. } => FieldKind::Variant,
            FieldValue::Asset { .. } => FieldKind::Asset,
            FieldValue::Label(_) => FieldKind::Label,
        }
    }
}

/// A request to write a new value into one field of a component on an inspected entity.
///
/// The edit is applied through commands. One of an entity of a remote app is sent to that app.
/// [`FieldValue::Label`] values are not supported. An edit that cannot be applied logs a warning and leaves the component unchanged.
///
/// While several entities are selected, one edit is for all of them. An entity without the field is
/// left as it is. Typing or choosing a value sets it on all of them. Dragging a number, or a click on one
/// of its step buttons, moves the number of each by the same amount.
#[derive(EntityEvent, Debug, Clone)]
pub struct FieldEdit {
    /// The inspected entity holding the component.
    #[event_target]
    pub entity: Entity,
    /// Whether the inspected entity is from.
    pub source: InspectorSource,
    /// The full type path of the component.
    pub component: String,
    /// The path of the field within the component, in [`bevy_reflect::GetPath`] syntax.
    pub path: String,
    /// The value to write into the field.
    pub value: FieldValue,
    /// The other entities to write the field of, and the value for each. An edit of one angle of a
    /// rotation leaves the other angles of each entity.
    pub others: Vec<(Entity, FieldValue)>,
    /// Whether a drag is back where it started, so that all values are those from before it.
    pub is_at_start: bool,
    /// Whether this ends the interaction, see [`ValueChange::is_final`](bevy_ui_widgets::ValueChange).
    /// Typing into a text field never does.
    pub is_final: bool,
}

impl FieldEdit {
    /// All entities to write the field of, and the value for each.
    pub fn values(&self) -> impl Iterator<Item = (Entity, &FieldValue)> {
        let others = self.others.iter().map(|(entity, value)| (*entity, value));
        core::iter::once((self.entity, &self.value)).chain(others)
    }
}

/// The component field that a details panel widget edits.
#[derive(Component, Debug, Clone, Reflect)]
#[reflect(Component, Debug, Clone)]
pub struct InspectorField {
    /// The component, whose key is its full type path.
    pub component: ComponentKey,
    /// The path of the field within the component, in [`bevy_reflect::GetPath`] syntax.
    pub path: String,
}

/// A single field of a component, as one row of the details panel.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldEntry {
    /// The path of the field within its component, in [`bevy_reflect::GetPath`] syntax.
    ///
    /// Map and set entries whose keys have no path syntax use an unresolvable `[#n]` placeholder.
    pub path: String,
    /// The name shown at the start of the row.
    pub label: String,
    /// The nesting level of the field, used to indent the row.
    pub depth: usize,
    /// The value of the field.
    pub value: FieldValue,
    /// Whether other selected entities have another value, see [`compare_fields`].
    pub mixed: FieldMixed,
    /// The range a number input is limited to: that of an integer type narrower than the input,
    /// narrowed to the [`ValueRange`](bevy_annotations::ValueRange) annotation that applies to the
    /// field.
    pub limit: Option<NumericRange>,
    /// The annotations of the field.
    pub annotations: FieldAnnotations,
    /// Whether the field is an enum whose variants are all unit variants.
    pub unit_enum: bool,
    /// Whether the field has a value of its own.
    pub mark: FieldMark,
    /// What can be added to the field, for a list, map or set that can be edited.
    pub items: Option<FieldItems>,
    /// The items that have rows, for a list, map or set that is too long to show all of them.
    pub shown: Option<ShownItems>,
    /// The list, map or set the field can be removed from.
    pub item: Option<FieldItem>,
}

impl FieldEntry {
    /// A read-only row that shows `text`.
    pub fn text(label: &str, text: String) -> Self {
        Self {
            path: label.replace(' ', "_"),
            label: label.to_string(),
            depth: 0,
            value: FieldValue::Label(text),
            mixed: FieldMixed::No,
            limit: None,
            annotations: FieldAnnotations {
                read_only: true,
                ..Default::default()
            },
            unit_enum: false,
            mark: FieldMark::None,
            items: None,
            shown: None,
            item: None,
        }
    }

    /// This entry in its read-only caption form, with the unit of a number appended and the
    /// display name of a variant.
    pub fn into_read_only(self) -> Self {
        let value = match (self.value, &self.annotations.unit) {
            (FieldValue::Number(number), Some(unit)) => {
                FieldValue::Label(format!("{} {unit}", format_number(number)))
            }
            (FieldValue::Variant { variants, selected }, _) => FieldValue::Label(
                variants
                    .get(selected)
                    .map(|name| self.annotations.variant_label(name).to_string())
                    .unwrap_or_default(),
            ),
            (value, _) => read_only(value),
        };
        Self {
            value,
            limit: None,
            annotations: FieldAnnotations {
                read_only: true,
                ..self.annotations
            },
            items: None,
            item: None,
            ..self
        }
    }
}

/// The widgets rendering one field, the row that marks an app write to it, and the value they
/// were last given.
#[derive(Debug, Clone)]
struct FieldWidget {
    entity: Entity,
    text: Option<Entity>,
    row: Option<Entity>,
    value: FieldValue,
    mixed: FieldMixed,
    mark: Option<MarkWidget>,
}

/// A component of the inspected entity, with its fields flattened into rows.
#[derive(Debug, Clone)]
pub(crate) struct ComponentDetails {
    /// `None` for a group that is not a component of the entity.
    pub(crate) id: Option<ComponentId>,
    pub(crate) key: ComponentKey,
    /// The name shown in the group header, a [`ShortName`](bevy_utils::prelude::ShortName) of the component type.
    pub(crate) name: String,
    pub(crate) memory: String,
    pub(crate) fields: Vec<FieldEntry>,
    pub(crate) ticks: Option<ComponentTicks>,
}

/// The group spawned for one component, whether its fields were spawned, the rows they were
/// spawned for, and the rows currently marked
/// as written by the app.
#[derive(Debug, Clone)]
struct GroupWidget {
    entity: Entity,
    state: CollapseState,
    layout: Vec<RowLayout>,
    header: Option<Entity>,
    ticks: Option<Entity>,
    marked: HashSet<Entity>,
}

/// The parts of a field row that decide which widgets it is spawned with.
#[derive(Debug, Clone, PartialEq)]
struct RowLayout {
    path: String,
    label: String,
    depth: usize,
    kind: FieldKind,
    limit: Option<NumericRange>,
    annotations: FieldAnnotations,
    unit_enum: bool,
    mark: RowMark,
    items: Option<FieldItems>,
    shown: Option<ShownItems>,
    item: Option<FieldItem>,
}

/// The kinds of [`FieldMark`] that need different widgets.
#[derive(Debug, Clone, Copy, PartialEq)]
enum RowMark {
    None,
    Reset,
    Set,
}

impl From<FieldMark> for RowMark {
    fn from(mark: FieldMark) -> Self {
        match mark {
            FieldMark::None => Self::None,
            FieldMark::Set | FieldMark::Default => Self::Reset,
            FieldMark::Missing => Self::Set,
        }
    }
}

impl RowLayout {
    fn new(entry: &FieldEntry) -> Self {
        Self {
            path: entry.path.clone(),
            label: entry.label.clone(),
            depth: entry.depth,
            kind: entry.value.kind(),
            limit: entry.limit.clone(),
            annotations: entry.annotations.clone(),
            unit_enum: entry.unit_enum,
            mark: entry.mark.into(),
            items: entry.items.clone(),
            shown: entry.shown.clone(),
            item: entry.item.clone(),
        }
    }

    fn matches(&self, entry: &FieldEntry) -> bool {
        self.path == entry.path
            && self.label == entry.label
            && self.depth == entry.depth
            && self.kind == entry.value.kind()
            && self.limit == entry.limit
            && self.annotations == entry.annotations
            && self.unit_enum == entry.unit_enum
            && self.mark == entry.mark.into()
            && self.has_buttons_of(entry)
    }
}

impl RowLayout {
    /// Whether the buttons for the items are the same, whatever the number of items is.
    fn has_buttons_of(&self, entry: &FieldEntry) -> bool {
        let has_items = match (&self.items, &entry.items) {
            (Some(shown), Some(new)) => shown.has_layout_of(new),
            (shown, new) => shown.is_none() && new.is_none(),
        };
        let show_buttons = |shown: &Option<ShownItems>| {
            let shown = shown.as_ref();
            shown.map(|shown| (shown.range.start > 0, shown.range.end < shown.len))
        };
        has_items
            && show_buttons(&self.shown) == show_buttons(&entry.shown)
            && match (&self.item, &entry.item) {
                (Some(shown), Some(new)) => shown.list == new.list && shown.key == new.key,
                (shown, new) => shown.is_none() && new.is_none(),
            }
    }
}

/// Why the details panel shows a message instead of component groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EmptyState {
    NoSelection,
    Despawned,
    NoComponents,
    NothingShared,
    NothingMatches,
}

impl EmptyState {
    fn message(self) -> &'static str {
        match self {
            EmptyState::NoSelection => "No entity selected",
            EmptyState::Despawned => "The selected entity no longer exists",
            EmptyState::NoComponents => "The selected entity has no components",
            EmptyState::NothingShared => "The selected entities have no component in common",
            EmptyState::NothingMatches => "No component or field matches the filter",
        }
    }
}

/// The angles of each rotation for each of the other selected entities.
type OtherAngles = HashMap<(ComponentKey, String), Vec<(Entity, DVec3)>>;

/// Maps the components and fields shown by the details panel to the widgets displaying them.
#[derive(Resource, Debug, Default)]
pub struct DetailsIndex {
    fields: HashMap<(ComponentKey, String), FieldWidget>,
    groups: HashMap<ComponentKey, GroupWidget>,
    /// The row count that the collapsed state of each component was decided on.
    judged: HashMap<ComponentKey, usize>,
    body: Option<Entity>,
    selection: Option<InspectableEntity>,
    /// The entities that are edited together with `selection`.
    others: Vec<Entity>,
    /// The angles of the rotations of `others`, as they were entered.
    angles: OtherAngles,
    empty: Option<EmptyState>,
    changed: HashMap<ComponentKey, Tick>,
    inspector_writes: HashMap<(Entity, ComponentKey), Tick>,
}

impl DetailsIndex {
    /// The widget displaying the field at `path` of the component with the type path
    /// `component`, if one exists.
    pub fn widget(&self, component: &str, path: &str) -> Option<Entity> {
        self.fields
            .get(&(ComponentKey::from(component), path.to_string()))
            .map(|widget| widget.entity)
    }

    /// The group entity of the component with the type path `component`, if one is shown.
    pub(crate) fn group(&self, component: &str) -> Option<Entity> {
        self.groups.get(component).map(|group| group.entity)
    }

    /// Shows the angles of rotations as the inspected value gives them, not as they were entered.
    fn forget_angles(&mut self) {
        self.angles.clear();
        for widget in self.fields.values_mut() {
            if let FieldValue::Rotation(angles) = &mut widget.value {
                *angles = DVec3::NAN;
            }
        }
    }

    /// The number of fields currently tracked.
    pub fn len(&self) -> usize {
        self.fields.len()
    }

    /// Whether no fields are currently tracked.
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }
}

/// Whether the field list of a component in the details panel is hidden or shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Reflect)]
#[reflect(Clone, Debug, Default, PartialEq, Hash)]
pub enum CollapseState {
    /// Only the header of the component is shown.
    Collapsed,
    /// The header and the field rows of the component are shown.
    #[default]
    Expanded,
}

impl CollapseState {
    /// Returns `true` for [`CollapseState::Expanded`].
    pub fn is_expanded(self) -> bool {
        self == CollapseState::Expanded
    }
}

/// Which components have their field lists collapsed.
///
/// The components of a selected resource entity start expanded whatever the defaults, except
/// the entity section, which always starts collapsed.
#[derive(Resource, Clone, Debug, Reflect)]
#[reflect(Resource, Debug, Default)]
pub struct DetailsCollapsed {
    /// The state a component of an entity starts in.
    pub by_default: CollapseState,
    /// Components of an entity with more field rows than this start collapsed.
    pub row_limit: usize,
    /// The state chosen for each component, which takes precedence over the defaults.
    pub chosen: HashMap<ComponentKey, CollapseState>,
}

impl Default for DetailsCollapsed {
    fn default() -> Self {
        Self {
            by_default: CollapseState::Expanded,
            row_limit: 20,
            chosen: HashMap::default(),
        }
    }
}

impl DetailsCollapsed {
    /// The state of the field list of the component, which has `rows` field rows.
    pub fn state(&self, key: &ComponentKey, rows: usize) -> CollapseState {
        self.chosen.get(key).copied().unwrap_or_else(|| {
            if self.by_default == CollapseState::Collapsed
                || rows > self.row_limit
                || entity_section::is_entity_section(key)
            {
                CollapseState::Collapsed
            } else {
                CollapseState::Expanded
            }
        })
    }

    /// The state of the field list of a component of a selected resource entity.
    pub fn resource_state(&self, key: &ComponentKey) -> CollapseState {
        self.chosen.get(key).copied().unwrap_or_else(|| {
            if entity_section::is_entity_section(key) {
                CollapseState::Collapsed
            } else {
                CollapseState::Expanded
            }
        })
    }
}

/// The [`ColumnSplit::fraction`] of each component's field rows, kept while groups respawn.
#[derive(Resource, Debug, Default, Reflect)]
#[reflect(Resource, Debug, Default)]
pub struct DetailsColumnSplits(pub HashMap<ComponentKey, f32>);

/// Records the column split of each component group in [`DetailsColumnSplits`].
pub fn store_column_splits(
    splits: Query<(&ColumnSplit, &InspectorDetailsComponent), Changed<ColumnSplit>>,
    mut stored: ResMut<DetailsColumnSplits>,
) {
    for (split, component) in &splits {
        stored.0.insert(component.0.clone(), split.fraction);
    }
}

/// Pacing of the details panel synchronization pass.
pub type DetailsPanelSync = crate::PanelSync<InspectorDetailsBody>;

/// A panel showing the components of the selected entity, rendered from reflection.
pub fn details_panel() -> impl Scene {
    bsn! {
        InspectorUi
        @subpane()
        Node {
            width: px(320),
            max_height: percent(100),
        }
        Children [
            @subpane_header() Children [
                @caption("Details")
            ]
            --
            @details_body()
        ]
    }
}

/// The scrolling contents of [`details_panel`], without its header.
pub fn details_body() -> impl Scene {
    bsn! {
        @subpane_body()
        Node {
            min_height: px(0),
            row_gap: px(0),
        }
        Children [
            @filter_field(bsn! {
                DetailsFilterInput
                @FeathersTextInput
                template(|_| Ok(Placeholder::new("Filter...")))
                on(inspector_details_filter_changed)
            })
            Node {
                margin: UiRect::bottom(px(6)),
            }
            --
            SelectionCountNote
            Text("")
            TextFont {
                font: FontSourceTemplate::Families(fonts::SANS),
                font_size: size::SMALL_FONT,
                weight: FontWeight::NORMAL,
            }
            PropagateOver<TextFont>
            ThemeTextColor(tokens::TEXT_DIM)
            Node {
                display: Display::None,
                flex_shrink: 0.0,
                margin: UiRect::bottom(px(6)),
            }
            --
            InspectorDetailsToolbar
            Node {
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Stretch,
                flex_shrink: 0.0,
            }
            --
            #inner
            InspectorDetailsBody
            ThemedText
            Node {
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Stretch,
                row_gap: px(6),
                overflow: Overflow::scroll_y(),
            }
            ScrollArea
            --
            @FeathersScrollbar {
                @target: #inner,
                @orientation: {ControlOrientation::Vertical}
            }
            Node {
                position_type: PositionType::Absolute,
                right: px(1),
                top: px(6),
                bottom: px(6),
                width: px(4),
            }
        ]
    }
}

/// The line that says how many entities are selected while there are several.
#[derive(Component, Debug, Default, Clone, Copy)]
pub(crate) struct SelectionCountNote;

pub(crate) fn show_selection_count(
    selection: Res<InspectorSelection>,
    also_selected: Res<InspectorAlsoSelected>,
    mut notes: Query<(&mut Text, &mut Node), With<SelectionCountNote>>,
    added: Query<(), Added<SelectionCountNote>>,
) {
    if !selection.is_changed() && !also_selected.is_changed() && added.is_empty() {
        return;
    }
    let count = also_selected.all(&selection).count();
    let display = if count > 1 {
        Display::Flex
    } else {
        Display::None
    };
    for (mut text, mut node) in &mut notes {
        if count > 1 {
            let source = selection.0.as_ref().map(|selection| &selection.source);
            let components = match source == Some(&InspectorSource::Local) {
                true => "Components that are not shared are hidden.",
                false => "These are the components of the last one.",
            };
            text.set_if_neq(Text(format!("{count} entities selected. {components}")));
        }
        if node.display != display {
            node.display = display;
        }
    }
}

/// Observer that records whether a component group is collapsed when its toggle changes. While the
/// panel is filtered, that is forgotten with the next change of the filter.
pub fn inspector_details_toggled(
    change: On<ValueChange<bool>>,
    toggles: Query<&InspectorDetailsComponent>,
    mut collapsed: ResMut<DetailsCollapsed>,
    mut filter: ResMut<DetailsFilterState>,
    mut sync: ResMut<DetailsPanelSync>,
) {
    let Ok(component) = toggles.get(change.source) else {
        return;
    };
    let state = match change.value {
        true => CollapseState::Expanded,
        false => CollapseState::Collapsed,
    };
    match filter.is_active() {
        true => filter.set_state(&component.0, state),
        false => {
            collapsed.chosen.insert(component.0.clone(), state);
        }
    }
    sync.set_dirty();
}
