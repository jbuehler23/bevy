//! The command palette: a search box over the operations.
//!
//! [`ToggleCommandPalette`] opens a popup near the top of the window with a text input and a list
//! of the entries of [`OperationPalette::list`], leaving out itself. Typing filters the entries by
//! label with [`FuzzyPattern`], best match first, and entries whose operation is unavailable follow
//! the others, dimmed. Up and Down move the highlight, Enter or a click runs the highlighted entry
//! and closes the palette, and Escape or a click outside closes it. Enter acts on the text as it is
//! once the frame's edits are applied.
//!
//! While the palette is open its input keeps the keyboard focus. When something outside the
//! palette takes the focus, such as a menu that closes after opening it, the palette takes it back
//! and gives it to that entity when it closes. The palette also closes when the inspector is
//! hidden.

use alloc::{format, string::String, sync::Arc, vec::Vec};
use core::fmt;

use bevy_app::{App, PostUpdate, Propagate, Update};
use bevy_camera::visibility::Visibility;
use bevy_color::Srgba;
use bevy_ecs::{
    change_detection::{DetectChanges, Ref},
    component::Component,
    entity::Entity,
    event::EntityEvent,
    hierarchy::{ChildOf, Children},
    name::Name,
    observer::On,
    query::{Added, Changed, Has, With},
    schedule::IntoScheduleConfigs,
    system::{Commands, InRef, Query, ResMut},
    template::template,
    world::World,
};
use bevy_feathers::{
    constants::{fonts, size},
    controls::{FeathersListRow, FeathersListView, FeathersTextInput, FeathersTextInputContainer},
    display::caption,
    theme::{
        SurfaceLevel, ThemeBackgroundColor, ThemeBorderColor, ThemeContext, ThemeTextColor,
        ThemedText,
    },
    tokens,
};
use bevy_fuzzy::FuzzyPattern;
use bevy_input::keyboard::{KeyCode, KeyboardInput};
use bevy_input_focus::{AutoFocus, FocusCause, FocusedInput, InputFocus};
use bevy_log::warn;
use bevy_operations::{
    args::OperationArgs,
    operation::{Operation, OperationOutcome},
    palette::{OperationPalette, OperationPaletteAppExt, PaletteEntry},
    registry::Operations,
    run::{OperationsCommandsExt, OperationsWorldExt},
};
use bevy_picking::{events::PointerPress, Pickable};
use bevy_scene::prelude::*;
use bevy_text::{
    EditableText, EditableTextSystems, FontSourceTemplate, LineBreak, Placeholder, TextFont,
    TextLayout,
};
use bevy_ui::{
    percent, px, vh, widget::Text, AlignItems, BorderRadius, BoxShadow, Display, FlexDirection,
    GlobalZIndex, InteractionDisabled, JustifyContent, Node, Overflow, PositionType,
    ScrollIntoView, ScrollIntoViewContainer, Selected, UiLayer, UiRect, UiSystems,
};
use bevy_ui_widgets::{popover::PopoverSide, ReselectListRow, ScrollArea, ValueChange};
use bevy_window::Window;

use crate::{
    entity_tree::InspectorUi,
    operation_menu::{shortcut_label, OperationShortcut},
    operation_tooltip::{described_tooltip, TooltipParts},
    operations::{ClosePanel, OpenPanel, SetInspectorMode, SetPresentation, ToggleCommandPalette},
    overlay::{InspectorOverlay, InspectorPanels, InspectorPresentation, InspectorPresentations},
    InspectorMode,
};

/// Above the overlay's dock and toolbar, which floating panels raise as they come to the front.
const PALETTE_Z: i32 = 10_000;

/// The most rows of the list. The rest is only counted.
const MOST_ROWS: usize = 100;

type FillPicture = Arc<dyn Fn(&mut World, Entity, &PaletteEntry) + Send + Sync>;
type TypedEntry = Arc<dyn Fn(&str) -> Option<PaletteEntry> + Send + Sync>;

/// What [`open_palette_with`] lets the user choose from.
#[derive(Clone)]
pub struct PaletteChoices {
    placeholder: String,
    entries: Vec<PaletteEntry>,
    picture: Option<FillPicture>,
    typed: Option<TypedEntry>,
}

impl PaletteChoices {
    /// A list of `entries`. `placeholder` is the text in the empty search box.
    pub fn new(placeholder: impl Into<String>, entries: Vec<PaletteEntry>) -> Self {
        Self {
            placeholder: placeholder.into(),
            entries,
            picture: None,
            typed: None,
        }
    }

    /// Shows a picture at the start of each row. `fill` gets the node for it and the entry.
    pub fn with_pictures(
        mut self,
        fill: impl Fn(&mut World, Entity, &PaletteEntry) + Send + Sync + 'static,
    ) -> Self {
        self.picture = Some(Arc::new(fill));
        self
    }

    /// Adds the entry that `entry` makes of the text in the search box at the end of the list.
    pub fn with_typed(
        mut self,
        entry: impl Fn(&str) -> Option<PaletteEntry> + Send + Sync + 'static,
    ) -> Self {
        self.typed = Some(Arc::new(entry));
        self
    }
}

impl fmt::Debug for PaletteChoices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaletteChoices")
            .field("placeholder", &self.placeholder)
            .field("entries", &self.entries)
            .finish_non_exhaustive()
    }
}

/// The root of an open command palette, which covers the window and closes the palette when
/// pressed.
#[derive(Component)]
pub(crate) struct CommandPalette {
    restore_focus: Option<Entity>,
    items: Vec<PaletteItem>,
    picture: Option<FillPicture>,
    typed: Option<TypedEntry>,
    typed_item: Option<PaletteItem>,
    query: String,
    shown: Vec<usize>,
    /// How many entries match besides those that are shown.
    more: usize,
    highlight: Option<usize>,
    submit: bool,
}

struct PaletteItem {
    entry: PaletteEntry,
    description: String,
    available: bool,
    reason: Option<String>,
}

/// The text input of the command palette.
#[derive(Component, Clone, Default)]
pub(crate) struct PaletteInput;

/// The list of the command palette, with the indices of the items its rows show and the entry made of
/// the text in the search box.
#[derive(Component, Clone, Default)]
pub(crate) struct PaletteList(Vec<usize>, Option<PaletteEntry>);

/// The line below the list that counts the entries without a row.
#[derive(Component, Clone, Default)]
pub(crate) struct PaletteNote;

/// The node for the picture of a row, by its position in the list.
#[derive(Component, Clone, Copy, Default)]
struct PalettePicture(usize);

/// A row of the command palette, by its position in the list.
#[derive(Component, Clone, Copy, Default)]
pub(crate) struct PaletteRow(pub(crate) usize);

impl CommandPalette {
    fn set_query(&mut self, query: &str) {
        if self.query != query {
            self.query = query.into();
            self.filter();
        }
    }

    fn filter(&mut self) {
        let pattern = FuzzyPattern::new(&self.query);
        let (available, unavailable): (Vec<usize>, Vec<usize>) = pattern
            .rank(&self.items, |item| item.entry.label.as_str())
            .into_iter()
            .map(|ranked| ranked.index)
            .partition(|&index| self.items[index].available);
        self.shown = available;
        self.shown.extend(unavailable);
        self.more = self.shown.len().saturating_sub(MOST_ROWS);
        self.shown.truncate(MOST_ROWS);
        let typed = self.typed.as_ref();
        self.typed_item = typed
            .and_then(|typed| typed(self.query.trim()))
            .filter(|entry| self.items.iter().all(|item| item.entry.args != entry.args))
            .map(|entry| PaletteItem {
                description: entry.description.clone().unwrap_or_default(),
                entry,
                available: true,
                reason: None,
            });
        if self.typed_item.is_some() {
            self.shown.push(self.items.len());
        }
        self.highlight = (!self.shown.is_empty()).then_some(0);
    }

    fn step(&mut self, delta: isize) {
        let Some(highlight) = self.highlight else {
            return;
        };
        let len = self.shown.len() as isize;
        self.highlight = Some((highlight as isize + delta).rem_euclid(len) as usize);
    }

    fn item(&self, row: usize) -> Option<&PaletteItem> {
        let index = *self.shown.get(row)?;
        self.items.get(index).or(self.typed_item.as_ref())
    }

    fn available_row(&self, row: usize) -> Option<&PaletteItem> {
        self.item(row).filter(|item| item.available)
    }
}

pub(crate) fn build(app: &mut App) {
    app.add_palette_entry(
        PaletteEntry::of::<SetInspectorMode>("Set Mode: Edit")
            .with_args(SetInspectorMode::args(InspectorMode::Edit)),
    )
    .add_palette_entry(
        PaletteEntry::of::<SetInspectorMode>("Set Mode: Preview")
            .with_args(SetInspectorMode::args(InspectorMode::Preview)),
    )
    .add_palette_provider(panel_entries)
    .add_palette_provider(presentation_entries)
    .add_systems(
        Update,
        (
            filter_palette,
            close_hidden_palette,
            keep_palette_focus.ambiguous_with_all(),
            sync_palette_rows,
            fill_pictures,
        )
            .chain(),
    )
    .add_systems(
        PostUpdate,
        submit_palette
            .after(EditableTextSystems)
            .after(UiSystems::PostLayout),
    );
}

fn panel_entries(world: &World) -> Vec<PaletteEntry> {
    let Some(panels) = world.get_resource::<InspectorPanels>() else {
        return Vec::new();
    };
    panels
        .iter()
        .map(|(key, panel)| {
            if panels.is_open(key) {
                PaletteEntry::of::<ClosePanel>(format!("Close Panel: {}", panel.title()))
                    .with_args(ClosePanel::args(key))
            } else {
                PaletteEntry::of::<OpenPanel>(format!("Open Panel: {}", panel.title()))
                    .with_args(OpenPanel::args(key))
            }
        })
        .collect()
}

fn presentation_entries(world: &World) -> Vec<PaletteEntry> {
    let (Some(presentations), Some(current)) = (
        world.get_resource::<InspectorPresentations>(),
        world.get_resource::<InspectorPresentation>(),
    ) else {
        return Vec::new();
    };
    presentations
        .iter()
        .filter(|(presentation, _)| presentation != current)
        .map(|(presentation, label)| {
            PaletteEntry::of::<SetPresentation>(format!("Switch to {label}"))
                .with_args(SetPresentation::args(presentation))
        })
        .collect()
}

pub(crate) fn palette_available(
    _: InRef<OperationArgs>,
    overlays: Query<&Visibility, With<InspectorOverlay>>,
) -> bool {
    overlays
        .iter()
        .any(|visibility| *visibility != Visibility::Hidden)
}

pub(crate) fn toggle_palette(_: InRef<OperationArgs>, world: &mut World) -> OperationOutcome {
    let open = world
        .query::<(Entity, &CommandPalette)>()
        .iter(world)
        .next()
        .map(|(root, palette)| (root, palette.restore_focus));
    match open {
        Some((root, restore_focus)) => close_palette(world, root, restore_focus),
        None => {
            let mut entries = OperationPalette::list(world);
            entries.retain(|entry| entry.operation != ToggleCommandPalette::ID);
            show_palette(world, PaletteChoices::new("Search operations...", entries));
        }
    }
    OperationOutcome::Finished
}

/// Opens the command palette with `choices` in place of the operations, to choose one of them.
pub fn open_palette_with(world: &mut World, choices: PaletteChoices) {
    let mut palettes = world.query::<(Entity, &CommandPalette)>();
    let open = palettes.iter(world).next();
    if let Some((root, restore_focus)) = open.map(|(root, open)| (root, open.restore_focus)) {
        close_palette(world, root, restore_focus);
    }
    show_palette(world, choices);
}

fn show_palette(world: &mut World, choices: PaletteChoices) {
    let mut items: Vec<PaletteItem> = {
        let operations = world.resource::<Operations>();
        choices
            .entries
            .into_iter()
            .map(|entry| PaletteItem {
                description: entry.description.clone().unwrap_or_else(|| {
                    operations
                        .get(&entry.operation)
                        .map(|info| info.description().into())
                        .unwrap_or_default()
                }),
                entry,
                available: false,
                reason: None,
            })
            .collect()
    };
    for item in &mut items {
        item.available = world
            .is_operation_available_with(&item.entry.operation, item.entry.args.clone())
            .unwrap_or(false);
        if !item.available {
            item.reason = world
                .operation_unavailable_reason(&item.entry.operation, item.entry.args.clone())
                .ok()
                .flatten();
        }
    }
    let mut palette = CommandPalette {
        restore_focus: world.get_resource::<InputFocus>().and_then(InputFocus::get),
        items,
        picture: choices.picture,
        typed: choices.typed,
        typed_item: None,
        query: String::new(),
        shown: Vec::new(),
        more: 0,
        highlight: None,
        submit: false,
    };
    palette.filter();
    match world.spawn_scene(palette_scene(choices.placeholder)) {
        Ok(mut root) => {
            root.insert(palette);
        }
        Err(error) => warn!("Could not spawn the command palette: {error}"),
    }
}

fn close_palette(world: &mut World, root: Entity, restore_focus: Option<Entity>) {
    if let Ok(root) = world.get_entity_mut(root) {
        root.despawn();
    }
    let restore_focus = restore_focus.filter(|entity| world.get_entity(*entity).is_ok());
    if let Some(mut focus) = world.get_resource_mut::<InputFocus>() {
        match restore_focus {
            Some(entity) => focus.set(entity, FocusCause::Navigated),
            None => focus.clear(),
        }
    }
}

fn queue_close(commands: &mut Commands, root: Entity, restore_focus: Option<Entity>) {
    commands.queue(move |world: &mut World| close_palette(world, root, restore_focus));
}

fn run_row(commands: &mut Commands, root: Entity, palette: &CommandPalette, row: usize) {
    let Some(item) = palette.available_row(row) else {
        return;
    };
    queue_close(commands, root, palette.restore_focus);
    commands.run_operation_by_id_with(item.entry.operation.clone(), item.entry.args.clone());
}

fn palette_scene(placeholder: String) -> impl Scene {
    bsn! {
        Name::new("Command Palette")
        InspectorUi
        Node {
            position_type: PositionType::Absolute,
            left: px(0),
            right: px(0),
            top: px(0),
            bottom: px(0),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            padding: UiRect::top(vh(12)),
        }
        UiLayer::DEV_TOOLS
        GlobalZIndex(PALETTE_Z)
        on(close_on_press_outside)
        on(palette_keys)
        Children [
            Node {
                width: px(560),
                max_width: percent(90),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Stretch,
                row_gap: px(6),
                padding: UiRect::all(px(6)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(6)),
            }
            ThemeBackgroundColor(tokens::MENU_BG)
            ThemeBorderColor(tokens::MENU_BORDER)
            Propagate::<ThemeContext>(ThemeContext(SurfaceLevel::Floating))
            BoxShadow::new(
                Srgba::BLACK.with_alpha(0.9).into(),
                px(0),
                px(0),
                px(1),
                px(8),
            )
            Children [
                @FeathersTextInputContainer
                Node {
                    flex_grow: 0.0,
                    padding: UiRect::horizontal(px(8)),
                }
                Children [
                    PaletteInput
                    @FeathersTextInput
                    AutoFocus
                    template(move |_| Ok(Placeholder::new(placeholder.clone())))
                    on(palette_keys)
                ]
                --
                PaletteList
                @FeathersListView
                Node {
                    max_height: px(360),
                }
                on(run_clicked_row)
                on(run_reselected_row)
                --
                PaletteNote
                @caption("")
                ThemeTextColor(tokens::TEXT_DIM)
                TextFont {
                    font: FontSourceTemplate::Families(fonts::SANS),
                    font_size: size::SMALL_FONT,
                }
                Node {
                    display: Display::None,
                    padding: UiRect::horizontal(px(8)),
                }
            ]
        ]
    }
}

fn palette_row(
    row: usize,
    item: &PaletteItem,
    highlighted: bool,
    with_picture: bool,
) -> impl Scene {
    let label = item.entry.label.clone();
    let (description, color) = match &item.reason {
        Some(reason) if !item.available => (reason.clone(), tokens::TEXT_ACCENT),
        _ => (item.description.clone(), tokens::TEXT_DIM),
    };
    let shortcut = OperationShortcut::new(item.entry.operation.clone(), item.entry.args.clone());
    let disabled = (!item.available).then_some(bsn! { InteractionDisabled });
    let selected = highlighted.then_some(bsn! { Selected });
    let tooltip = item.entry.tooltip.clone().map(|text| {
        described_tooltip(PopoverSide::Right, move |_, _| TooltipParts {
            description: Some(text.clone()),
            ..Default::default()
        })
    });
    let picture = with_picture.then(|| {
        bsn_list! {
            PalettePicture(row)
            ThemedText
            Node {
                width: px(28),
                height: px(20),
                flex_shrink: 0.0,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                overflow: Overflow::clip(),
            }
            Pickable::IGNORE
        }
    });
    bsn! {
        @FeathersListRow
        PaletteRow(row)
        Node {
            column_gap: px(12),
        }
        @{disabled}
        @{selected}
        @{tooltip}
        Children [
            {picture}
            --
            @caption(label)
            Node {
                flex_shrink: 0.0,
            }
            --
            Text(description)
            ThemeTextColor({color})
            TextLayout {
                linebreak: LineBreak::NoWrap,
            }
            Node {
                flex_shrink: 1.0,
                min_width: px(0),
                overflow: Overflow::clip(),
            }
            --
            @shortcut_label(shortcut)
        ]
    }
}

fn filter_palette(
    inputs: Query<&EditableText, (With<PaletteInput>, Changed<EditableText>)>,
    mut palettes: Query<&mut CommandPalette>,
) {
    let (Ok(input), Ok(mut palette)) = (inputs.single(), palettes.single_mut()) else {
        return;
    };
    if palette.query != input.value() {
        palette.set_query(&input.value());
    }
}

fn close_hidden_palette(
    overlays: Query<&Visibility, (With<InspectorOverlay>, Changed<Visibility>)>,
    palettes: Query<(Entity, &CommandPalette)>,
    mut commands: Commands,
) {
    if overlays
        .iter()
        .any(|visibility| *visibility == Visibility::Hidden)
    {
        for (root, palette) in &palettes {
            queue_close(&mut commands, root, palette.restore_focus);
        }
    }
}

fn keep_palette_focus(
    focus: Option<ResMut<InputFocus>>,
    mut palettes: Query<(Entity, &mut CommandPalette)>,
    inputs: Query<Entity, With<PaletteInput>>,
    parents: Query<&ChildOf>,
    windows: Query<(), With<Window>>,
) {
    let (Some(mut focus), Ok((root, mut palette)), Ok(input)) =
        (focus, palettes.single_mut(), inputs.single())
    else {
        return;
    };
    let focused = focus.get();
    if focused == Some(input) {
        return;
    }
    if let Some(entity) = focused
        && entity != root
        && !parents
            .iter_ancestors(entity)
            .any(|ancestor| ancestor == root)
        && !windows.contains(entity)
    {
        palette.restore_focus = Some(entity);
    }
    focus.set(input, FocusCause::Navigated);
}

fn submit_palette(
    inputs: Query<&EditableText, With<PaletteInput>>,
    mut palettes: Query<(Entity, &mut CommandPalette)>,
    mut commands: Commands,
) {
    let Ok((root, mut palette)) = palettes.single_mut() else {
        return;
    };
    if !palette.submit {
        return;
    }
    palette.submit = false;
    if let Ok(input) = inputs.single() {
        palette.set_query(&input.value());
    }
    if let Some(row) = palette.highlight {
        run_row(&mut commands, root, &palette, row);
    }
}

fn sync_palette_rows(
    palettes: Query<Ref<CommandPalette>>,
    mut lists: Query<(&mut PaletteList, &Children)>,
    scroll_areas: Query<(), With<ScrollArea>>,
    rows: Query<(Entity, &PaletteRow, Has<Selected>)>,
    mut notes: Query<(&mut Node, &mut Text), With<PaletteNote>>,
    mut commands: Commands,
) {
    let (Ok(palette), Ok((mut list, children))) = (palettes.single(), lists.single_mut()) else {
        return;
    };
    if !(palette.is_changed() || list.is_added()) {
        return;
    }
    let typed = palette.typed_item.as_ref().map(|item| &item.entry);
    if list.0 != palette.shown || list.1.as_ref() != typed {
        let Some(inner) = children
            .iter()
            .copied()
            .find(|child| scroll_areas.contains(*child))
        else {
            return;
        };
        list.0.clone_from(&palette.shown);
        list.1 = typed.cloned();
        let with_pictures = palette.picture.is_some();
        let scenes: Vec<_> = (0..palette.shown.len())
            .filter_map(|row| {
                let is_highlighted = palette.highlight == Some(row);
                let item = palette.item(row)?;
                Some(palette_row(row, item, is_highlighted, with_pictures))
            })
            .collect();
        commands
            .entity(inner)
            .despawn_related::<Children>()
            .apply_scene(bsn! { Children [ {scenes} ] });
        for (mut node, mut text) in &mut notes {
            node.display = match palette.more {
                0 => Display::None,
                _ => Display::Flex,
            };
            text.0 = format!("{} more, type to find them", palette.more);
        }
        return;
    }
    for (entity, row, selected) in &rows {
        let highlighted = palette.highlight == Some(row.0);
        if highlighted && !selected {
            commands.entity(entity).insert(Selected);
            commands.trigger(ScrollIntoView {
                entity,
                container: ScrollIntoViewContainer::Nearest,
            });
        } else if !highlighted && selected {
            commands.entity(entity).remove::<Selected>();
        }
    }
}

fn fill_pictures(
    pictures: Query<(Entity, &PalettePicture), Added<PalettePicture>>,
    palettes: Query<&CommandPalette>,
    mut commands: Commands,
) {
    let Ok(palette) = palettes.single() else {
        return;
    };
    let Some(fill) = &palette.picture else {
        return;
    };
    for (node, picture) in &pictures {
        if let Some(item) = palette.item(picture.0) {
            let (fill, entry) = (fill.clone(), item.entry.clone());
            commands.queue(move |world: &mut World| {
                if world.get_entity(node).is_ok() {
                    fill(world, node, &entry);
                }
            });
        }
    }
}

fn palette_keys(
    mut input: On<FocusedInput<KeyboardInput>>,
    mut palettes: Query<(Entity, &mut CommandPalette)>,
    inputs: Query<(), With<PaletteInput>>,
    mut commands: Commands,
) {
    let key = input.event().input.clone();
    if !key.state.is_pressed() {
        return;
    }
    if input.event_target() != input.original_event_target()
        && inputs.contains(input.original_event_target())
    {
        return;
    }
    let Ok((root, mut palette)) = palettes.single_mut() else {
        return;
    };
    match key.key_code {
        KeyCode::ArrowDown => palette.step(1),
        KeyCode::ArrowUp => palette.step(-1),
        KeyCode::Enter | KeyCode::NumpadEnter if !key.repeat => palette.submit = true,
        KeyCode::Escape if !key.repeat => queue_close(&mut commands, root, palette.restore_focus),
        _ => return,
    }
    input.propagate(false);
}

fn run_clicked_row(
    change: On<ValueChange<Entity>>,
    rows: Query<&PaletteRow>,
    palettes: Query<(Entity, &CommandPalette)>,
    mut commands: Commands,
) {
    if let (Ok(row), Ok((root, palette))) = (rows.get(change.value), palettes.single()) {
        run_row(&mut commands, root, palette, row.0);
    }
}

fn run_reselected_row(
    reselect: On<ReselectListRow>,
    rows: Query<&PaletteRow>,
    palettes: Query<(Entity, &CommandPalette)>,
    mut commands: Commands,
) {
    if let (Ok(row), Ok((root, palette))) = (rows.get(reselect.row), palettes.single()) {
        run_row(&mut commands, root, palette, row.0);
    }
}

fn close_on_press_outside(
    press: On<PointerPress>,
    palettes: Query<&CommandPalette>,
    mut commands: Commands,
) {
    let root = press.event_target();
    if press.original_event_target() != root {
        return;
    }
    if let Ok(palette) = palettes.get(root) {
        queue_close(&mut commands, root, palette.restore_focus);
    }
}

#[cfg(test)]
mod tests {
    use alloc::{
        format,
        string::{String, ToString},
        vec::Vec,
    };

    use bevy_app::App;
    use bevy_ecs::{observer::On, prelude::*};
    use bevy_input::{
        keyboard::{Key, KeyCode, KeyboardInput},
        ButtonState,
    };
    use bevy_input_focus::{
        acquire_focus, on_window_acquire_focus_clear, AcquireFocus, FocusCause, FocusedInput,
        InputDispatchPlugin, InputFocus,
    };
    use bevy_math::Vec2;
    use bevy_operations::{
        args::OperationArgs,
        keys::{KeyChord, OperationKeymapAppExt},
        operation::Operation,
        palette::PaletteEntry,
        run::OperationRan,
    };
    use bevy_picking::{
        backend::HitData,
        events::PointerPress,
        pointer::{Location, PointerButton, PointerId},
    };
    use bevy_text::EditableText;
    use bevy_time::{Time, Virtual};
    use bevy_ui::{widget::Text, Display, InteractionDisabled, Node, Selected};
    use bevy_window::{PrimaryWindow, Window, WindowRef};

    use bevy_feathers::{
        controls::FeathersTooltipContent,
        theme::{ThemeTextColor, ThemeToken},
        tokens,
    };

    use bevy_scene::{bsn, WorldSceneExt};

    use super::{open_palette_with, PaletteChoices, PaletteNote, MOST_ROWS};
    use super::{CommandPalette, PaletteInput, PaletteRow};
    use crate::{
        operations::{ClosePanel, SetPresentation, StepTime, ToggleInspector},
        overlay::{
            tests::{press, run, send_key, test_app, write_key, DETAILS},
            InspectorPanels, InspectorPresentationAppExt, RegisteredPresentation,
        },
        InspectorMode,
    };

    #[derive(Resource, Default)]
    struct Ran(Vec<String>);

    fn record_runs(app: &mut App) {
        app.init_resource::<Ran>()
            .add_observer(|ran: On<OperationRan>, mut log: ResMut<Ran>| {
                log.0.push(ran.id.to_string());
            });
    }

    fn ran(app: &App, id: &str) -> usize {
        app.world()
            .resource::<Ran>()
            .0
            .iter()
            .filter(|ran| *ran == id)
            .count()
    }

    fn press_palette_keys(app: &mut App) {
        send_key(
            app,
            &[KeyCode::ControlLeft, KeyCode::ShiftLeft],
            KeyCode::KeyP,
            Key::Character("P".into()),
        );
    }

    fn shown_app() -> App {
        let mut app = test_app();
        record_runs(&mut app);
        press(&mut app);
        app.update();
        app
    }

    fn palette(app: &mut App) -> Option<Entity> {
        let world = app.world_mut();
        world
            .query_filtered::<Entity, With<CommandPalette>>()
            .iter(world)
            .next()
    }

    fn open_palette(app: &mut App) -> Entity {
        press_palette_keys(app);
        app.update();
        palette(app).expect("the palette is open")
    }

    fn input(app: &mut App) -> Entity {
        let world = app.world_mut();
        world
            .query_filtered::<Entity, With<PaletteInput>>()
            .single(world)
            .unwrap()
    }

    #[derive(Debug, PartialEq)]
    struct Row {
        label: String,
        disabled: bool,
        highlighted: bool,
    }

    fn rows(app: &mut App) -> Vec<Row> {
        let world = app.world_mut();
        let mut rows: Vec<(usize, Entity)> = world
            .query::<(Entity, &PaletteRow)>()
            .iter(world)
            .map(|(entity, row)| (row.0, entity))
            .collect();
        rows.sort_by_key(|(index, _)| *index);
        rows.into_iter()
            .map(|(_, row)| {
                let label = world
                    .get::<Children>(row)
                    .and_then(|children| children.first())
                    .and_then(|&caption| world.get::<Text>(caption))
                    .map(|text| text.0.clone())
                    .unwrap_or_default();
                Row {
                    label,
                    disabled: world.get::<InteractionDisabled>(row).is_some(),
                    highlighted: world.get::<Selected>(row).is_some(),
                }
            })
            .collect()
    }

    fn labels(app: &mut App) -> Vec<String> {
        rows(app).into_iter().map(|row| row.label).collect()
    }

    fn type_query(app: &mut App, query: &str) {
        let input = input(app);
        app.world_mut()
            .entity_mut(input)
            .insert(EditableText::new(query));
        app.update();
    }

    fn key(app: &mut App, key_code: KeyCode, logical_key: Key) {
        let input = input(app);
        let event = KeyboardInput {
            key_code,
            logical_key,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: input,
            timestamp: core::time::Duration::ZERO,
        };
        app.world_mut()
            .trigger(FocusedInput::new(input, event, input));
        app.update();
    }

    #[test]
    fn ctrl_shift_p_opens_and_closes_the_palette() {
        let mut app = test_app();
        press_palette_keys(&mut app);
        assert!(palette(&mut app).is_none());

        press(&mut app);
        open_palette(&mut app);
        let input = input(&mut app);
        assert_eq!(app.world().resource::<InputFocus>().get(), Some(input));

        press_palette_keys(&mut app);
        assert!(palette(&mut app).is_none());
    }

    #[test]
    fn the_palette_lists_parameterless_operations_and_registered_entries_but_not_itself() {
        let mut app = shown_app();
        open_palette(&mut app);
        let listed = labels(&mut app);
        let details = app
            .world()
            .resource::<InspectorPanels>()
            .get(DETAILS)
            .unwrap()
            .title()
            .to_string();
        for expected in [
            "Play",
            "Pause",
            "Toggle Inspector",
            "Set Mode: Edit",
            "Set Mode: Preview",
        ] {
            assert!(listed.iter().any(|label| label == expected), "{expected}");
        }
        assert!(listed.contains(&alloc::format!("Close Panel: {details}")));
        assert!(!listed.iter().any(|label| label == "Command Palette"));
        assert!(!listed.iter().any(|label| label == "Select"));
        assert!(listed.iter().any(|label| label == "Switch to Floating"));
        assert!(!listed.iter().any(|label| label == "Switch to Docked"));
        let listed = rows(&mut app);
        assert!(listed[0].highlighted);
        assert_eq!(listed.iter().filter(|row| row.highlighted).count(), 1);
    }

    #[test]
    fn a_list_of_entries_opens_in_place_of_the_operations() {
        let mut app = shown_app();
        open_palette(&mut app);
        let id = ToggleInspector::ID;
        let entries = ["Pear", "Apple"].map(|label| {
            let entry = PaletteEntry::new(label, id);
            entry.with_description("A fruit")
        });
        open_palette_with(
            app.world_mut(),
            PaletteChoices::new("Search fruits...", entries.into()),
        );
        app.update();
        assert!(palette(&mut app).is_some());
        assert_eq!(labels(&mut app), ["Pear", "Apple"]);
        let mut texts = app.world_mut().query::<&Text>();
        let is_shown = texts.iter(app.world()).any(|text| text.0 == "A fruit");
        assert!(is_shown);
    }

    #[test]
    fn typed_text_becomes_the_last_entry_and_rows_show_their_picture() {
        #[derive(Component)]
        struct Picture(String);

        let mut app = shown_app();
        let id = ToggleInspector::ID;
        let fruit = move |name: &str| {
            let args = OperationArgs::new().with("name", name.to_string());
            PaletteEntry::new(name, id).with_args(args)
        };
        let choices = PaletteChoices::new("Search fruits...", ["Pear", "Apple"].map(fruit).into())
            .with_pictures(|world, node, entry| {
                let picture = Picture(entry.label.clone());
                world.entity_mut(node).insert(picture);
            })
            .with_typed(move |text| (!text.is_empty()).then(|| fruit(text)));
        open_palette_with(app.world_mut(), choices);
        app.update();
        let pictures = |app: &mut App| {
            let mut pictures = app.world_mut().query::<&Picture>();
            let pictures = pictures.iter(app.world());
            pictures
                .map(|picture| picture.0.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(pictures(&mut app), ["Pear", "Apple"]);

        for (text, expected) in [
            ("App", &["Apple", "App"][..]),
            ("Apple", &["Apple"]),
            ("Plum", &["Plum"]),
            ("Plums", &["Plums"]),
        ] {
            type_query(&mut app, text);
            app.update();
            assert_eq!(pictures(&mut app), expected, "{text}");
        }
    }

    #[test]
    fn a_long_list_counts_what_it_does_not_show() {
        let mut app = shown_app();
        let entry = |index: usize| PaletteEntry::new(format!("Fruit {index}"), ToggleInspector::ID);
        let entries = (0..MOST_ROWS + 7).map(entry).collect();
        open_palette_with(app.world_mut(), PaletteChoices::new("Search...", entries));
        app.update();
        assert_eq!(rows(&mut app).len(), MOST_ROWS);
        let note = |app: &mut App| {
            let mut notes = app
                .world_mut()
                .query_filtered::<(&Text, &Node), With<PaletteNote>>();
            let (text, node) = notes.single(app.world()).unwrap();
            (text.0.clone(), node.display)
        };
        assert_eq!(
            note(&mut app),
            ("7 more, type to find them".into(), Display::Flex)
        );
        type_query(&mut app, "Fruit 106");
        app.update();
        assert_eq!(labels(&mut app), ["Fruit 106"]);
        assert_eq!(note(&mut app).1, Display::None);
    }

    #[test]
    fn an_entry_shows_its_tooltip_when_the_pointer_rests_on_its_row() {
        let mut app = shown_app();
        let id = ToggleInspector::ID;
        let entries = [
            PaletteEntry::new("Pear", id).with_tooltip("Grows on trees"),
            PaletteEntry::new("Apple", id),
        ];
        open_palette_with(
            app.world_mut(),
            PaletteChoices::new("Search fruits...", entries.into()),
        );
        app.update();
        let world = app.world_mut();
        let mut rows = world.query::<(&PaletteRow, Option<&FeathersTooltipContent>)>();
        let mut rows: Vec<_> = rows
            .iter(world)
            .map(|(row, content)| (row.0, content.map(|content| content.builder.clone())))
            .collect();
        rows.sort_by_key(|(row, _)| *row);
        let [(_, Some(pear)), (_, None)] = rows.as_slice() else {
            panic!("only the first row has a tooltip");
        };
        let content = pear(Entity::PLACEHOLDER, world);
        world
            .spawn_scene(bsn! { Node Children [ {content} ] })
            .unwrap();
        let mut texts = world.query::<&Text>();
        assert!(texts.iter(world).any(|text| text.0 == "Grows on trees"));
    }

    #[test]
    fn unavailable_entries_come_last_and_do_nothing() {
        let mut app = shown_app();
        open_palette(&mut app);
        let listed = rows(&mut app);
        let first_disabled = listed.iter().position(|row| row.disabled).unwrap();
        assert!(listed[first_disabled..].iter().all(|row| row.disabled));
        assert!(listed[first_disabled..]
            .iter()
            .any(|row| row.label == "Step"));

        type_query(&mut app, "step");
        let listed = rows(&mut app);
        assert_eq!(
            listed.last(),
            Some(&Row {
                label: "Step".into(),
                disabled: true,
                highlighted: false,
            })
        );
        assert!(!listed[0].disabled && listed[0].highlighted);
        key(&mut app, KeyCode::ArrowUp, Key::ArrowUp);
        assert!(rows(&mut app).last().unwrap().highlighted);
        key(&mut app, KeyCode::Enter, Key::Enter);
        assert!(palette(&mut app).is_some());
        assert_eq!(ran(&app, StepTime::ID), 0);
    }

    #[test]
    fn typing_narrows_the_list_best_match_first() {
        let mut app = shown_app();
        open_palette(&mut app);
        let all = labels(&mut app).len();
        type_query(&mut app, "mode");
        let narrowed = labels(&mut app);
        assert!(narrowed.len() < all);
        assert_eq!(narrowed[..2], ["Set Mode: Edit", "Set Mode: Preview"]);
        type_query(&mut app, "pause");
        assert_eq!(labels(&mut app)[0], "Pause");
    }

    #[test]
    fn arrows_move_the_highlight_and_enter_runs_its_entry() {
        let mut app = shown_app();
        open_palette(&mut app);
        type_query(&mut app, "set mode");
        assert_eq!(labels(&mut app), ["Set Mode: Edit", "Set Mode: Preview"]);
        let highlighted = |app: &mut App| rows(app).iter().position(|row| row.highlighted);
        assert_eq!(highlighted(&mut app), Some(0));
        key(&mut app, KeyCode::ArrowDown, Key::ArrowDown);
        assert_eq!(highlighted(&mut app), Some(1));
        key(&mut app, KeyCode::ArrowDown, Key::ArrowDown);
        assert_eq!(highlighted(&mut app), Some(0));
        key(&mut app, KeyCode::ArrowUp, Key::ArrowUp);
        assert_eq!(highlighted(&mut app), Some(1));

        key(&mut app, KeyCode::Enter, Key::Enter);
        assert!(palette(&mut app).is_none());
        assert_eq!(
            *app.world().resource::<InspectorMode>(),
            InspectorMode::Preview
        );
    }

    #[test]
    fn escape_closes_the_palette_and_restores_focus() {
        let mut app = shown_app();
        let before = app.world_mut().spawn_empty().id();
        app.world_mut()
            .resource_mut::<InputFocus>()
            .set(before, FocusCause::Navigated);
        open_palette(&mut app);
        assert_ne!(app.world().resource::<InputFocus>().get(), Some(before));

        key(&mut app, KeyCode::Escape, Key::Escape);
        assert!(palette(&mut app).is_none());
        assert_eq!(app.world().resource::<InputFocus>().get(), Some(before));
    }

    #[test]
    fn a_press_outside_closes_the_palette() {
        let mut app = shown_app();
        let window = app
            .world_mut()
            .spawn((Window::default(), PrimaryWindow))
            .id();
        let root = open_palette(&mut app);
        let location = Location {
            target: bevy_camera::NormalizedRenderTarget::Window(
                WindowRef::Entity(window).normalize(Some(window)).unwrap(),
            ),
            position: Vec2::new(4.0, 4.0),
        };
        let input = input(&mut app);
        app.world_mut().trigger(PointerPress {
            entity: input,
            pointer: bevy_picking::events::Pointer::new(PointerId::Mouse, location.clone()),
            button: PointerButton::Primary,
            hit: HitData::new(window, 0.0, None, None),
            count: 1,
        });
        app.update();
        assert!(palette(&mut app).is_some());

        app.world_mut().trigger(PointerPress {
            entity: root,
            pointer: bevy_picking::events::Pointer::new(PointerId::Mouse, location),
            button: PointerButton::Primary,
            hit: HitData::new(window, 0.0, None, None),
            count: 1,
        });
        app.update();
        assert!(palette(&mut app).is_none());
    }

    #[test]
    fn provider_entries_follow_the_state_when_the_palette_opens() {
        let mut app = shown_app();
        let details = app
            .world()
            .resource::<InspectorPanels>()
            .get(DETAILS)
            .unwrap()
            .title()
            .to_string();
        open_palette(&mut app);
        assert!(labels(&mut app).contains(&alloc::format!("Close Panel: {details}")));
        press_palette_keys(&mut app);

        run::<ClosePanel>(&mut app, ClosePanel::args(DETAILS));
        open_palette(&mut app);
        let listed = labels(&mut app);
        assert!(listed.contains(&alloc::format!("Open Panel: {details}")));
        assert!(!listed.contains(&alloc::format!("Close Panel: {details}")));
    }

    #[test]
    fn a_second_presentation_adds_a_switch_entry() {
        let mut app = shown_app();
        app.register_inspector_presentation("second", RegisteredPresentation::new("Second"));
        open_palette(&mut app);
        type_query(&mut app, "switch second");
        assert_eq!(labels(&mut app), ["Switch to Second"]);
        key(&mut app, KeyCode::Enter, Key::Enter);
        assert_eq!(ran(&app, SetPresentation::ID), 1);
        assert!(palette(&mut app).is_none());
    }

    #[test]
    fn hiding_the_inspector_closes_the_palette() {
        let mut app = shown_app();
        open_palette(&mut app);
        run::<ToggleInspector>(&mut app, OperationArgs::new());
        assert!(palette(&mut app).is_none());
        assert_eq!(app.world().resource::<InputFocus>().get(), None);
    }

    fn focused(app: &App) -> Option<Entity> {
        app.world().resource::<InputFocus>().get()
    }

    #[test]
    fn function_key_bindings_fire_while_a_text_input_has_focus_but_letters_do_not() {
        let mut app = shown_app();
        app.bind_operation::<StepTime>(KeyChord::character('k'))
            .bind_operation::<StepTime>(KeyChord::code(KeyCode::F7));
        app.world_mut().resource_mut::<Time<Virtual>>().pause();
        open_palette(&mut app);
        assert_eq!(focused(&app), Some(input(&mut app)));

        send_key(&mut app, &[], KeyCode::KeyK, Key::Character("k".into()));
        assert_eq!(ran(&app, StepTime::ID), 0);
        send_key(&mut app, &[], KeyCode::F7, Key::F7);
        assert_eq!(ran(&app, StepTime::ID), 1);
        press(&mut app);
        app.update();
        assert!(palette(&mut app).is_none());
    }

    #[test]
    fn pressing_inside_the_popup_keeps_the_keys_working() {
        let mut app = shown_app();
        let window = app
            .world_mut()
            .spawn((Window::default(), PrimaryWindow))
            .id();
        app.add_observer(acquire_focus)
            .add_observer(on_window_acquire_focus_clear);
        open_palette(&mut app);
        type_query(&mut app, "step");
        let row = {
            let world = app.world_mut();
            world
                .query_filtered::<Entity, (With<PaletteRow>, With<InteractionDisabled>)>()
                .iter(world)
                .next()
                .unwrap()
        };
        let location = Location {
            target: bevy_camera::NormalizedRenderTarget::Window(
                WindowRef::Entity(window).normalize(Some(window)).unwrap(),
            ),
            position: Vec2::new(4.0, 4.0),
        };
        app.world_mut().trigger(PointerPress {
            entity: row,
            pointer: bevy_picking::events::Pointer::new(PointerId::Mouse, location),
            button: PointerButton::Primary,
            hit: HitData::new(window, 0.0, None, None),
            count: 1,
        });
        app.world_mut().trigger(AcquireFocus {
            focused_entity: row,
            window,
        });
        assert_ne!(focused(&app), Some(input(&mut app)));
        app.update();
        assert!(palette(&mut app).is_some());
        assert_eq!(focused(&app), Some(input(&mut app)));
        key(&mut app, KeyCode::Escape, Key::Escape);
        assert!(palette(&mut app).is_none());
    }

    #[test]
    fn keys_reach_the_palette_from_anywhere_inside_it() {
        let mut app = shown_app();
        let root = open_palette(&mut app);
        let row = {
            let world = app.world_mut();
            world
                .query_filtered::<Entity, With<PaletteRow>>()
                .iter(world)
                .next()
                .unwrap()
        };
        let event = KeyboardInput {
            key_code: KeyCode::Escape,
            logical_key: Key::Escape,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: root,
            timestamp: core::time::Duration::ZERO,
        };
        app.world_mut().trigger(FocusedInput::new(row, event, root));
        app.update();
        assert!(palette(&mut app).is_none());
    }

    fn typing_app() -> App {
        let mut app = test_app();
        app.add_plugins((
            bevy_text::TextPlugin,
            bevy_ui_widgets::TextInputPlugin,
            InputDispatchPlugin,
        ))
        .add_message::<bevy_window::Ime>()
        .add_message::<bevy_picking::events::PointerRelease>()
        .init_resource::<bevy_picking::events::PointerState>();
        record_runs(&mut app);
        app.world_mut().spawn((Window::default(), PrimaryWindow));
        press(&mut app);
        app.update();
        app
    }

    fn write_text(app: &mut App, text: &str) {
        for character in text.chars() {
            let code = match character {
                ' ' => KeyCode::Space,
                _ => KeyCode::KeyA,
            };
            write_key(
                app,
                code,
                Key::Character(character.to_string().into()),
                ButtonState::Pressed,
            );
        }
    }

    fn write_enter(app: &mut App) {
        write_key(app, KeyCode::Enter, Key::Enter, ButtonState::Pressed);
    }

    #[test]
    fn enter_runs_the_entry_for_text_typed_in_the_same_frame() {
        let mut app = typing_app();
        open_palette(&mut app);
        write_text(&mut app, "preview");
        write_enter(&mut app);
        app.update();
        app.update();
        assert!(palette(&mut app).is_none());
        assert_eq!(
            *app.world().resource::<InspectorMode>(),
            InspectorMode::Preview
        );
    }

    #[test]
    fn enter_runs_the_entry_for_text_typed_in_the_frame_before() {
        let mut app = typing_app();
        open_palette(&mut app);
        for character in "preview".chars() {
            write_text(&mut app, &character.to_string());
            app.update();
        }
        write_enter(&mut app);
        app.update();
        app.update();
        assert!(palette(&mut app).is_none());
        assert_eq!(
            *app.world().resource::<InspectorMode>(),
            InspectorMode::Preview
        );
    }

    #[test]
    fn dimmed_rows_show_their_reason_in_place_of_the_description() {
        let mut app = shown_app();
        open_palette(&mut app);
        app.update();
        let world = app.world_mut();
        let rows: Vec<(String, String, Option<ThemeToken>, bool)> = world
            .query::<(Entity, &PaletteRow)>()
            .iter(world)
            .map(|(row, _)| {
                let children = world.get::<Children>(row).unwrap();
                let text = |index: usize| world.get::<Text>(children[index]).unwrap().0.clone();
                (
                    text(0),
                    text(1),
                    world
                        .get::<ThemeTextColor>(children[1])
                        .map(|color| color.0.clone()),
                    world.get::<bevy_ui_widgets::Tooltip>(row).is_some(),
                )
            })
            .collect();
        let step = rows.iter().find(|(label, ..)| label == "Step").unwrap();
        assert_eq!(step.1, "Time is not paused");
        assert_eq!(step.2, Some(tokens::TEXT_ACCENT));
        let play = rows.iter().find(|(label, ..)| label == "Play").unwrap();
        assert_eq!(play.1, "Resumes paused virtual time");
        assert_eq!(play.2, Some(tokens::TEXT_DIM));
        assert!(rows.iter().all(|(.., tooltip)| !tooltip));
    }
}
