//! The command palette: a search box over the editor actions.
//!
//! [`ToggleCommandPalette`] opens a popup near the top of the window with a text input and a list
//! of the entries of [`ActionPalette::list`], leaving out itself. Typing filters the entries by
//! label with [`FuzzyPattern`], best match first, and entries whose action is unavailable follow
//! the others, dimmed. Up and Down move the highlight, Enter or a click runs the highlighted entry
//! and closes the palette, and Escape or a click outside closes it. Enter acts on the text as it is
//! once the frame's edits are applied.
//!
//! While the palette is open its input keeps the keyboard focus. When something outside the
//! palette takes the focus, such as a menu that closes after opening it, the palette takes it back
//! and gives it to that entity when it closes. The palette also closes when the inspector is
//! hidden or switches presentation.

use alloc::{borrow::Cow, format, string::String, vec::Vec};

use bevy_app::{App, PostUpdate, Propagate, Update};
use bevy_camera::visibility::Visibility;
use bevy_color::{Alpha, Srgba};
use bevy_ecs::{
    change_detection::{DetectChanges, Ref},
    component::Component,
    entity::Entity,
    event::EntityEvent,
    hierarchy::{ChildOf, Children},
    name::Name,
    observer::On,
    query::{Changed, Has, With},
    schedule::IntoScheduleConfigs,
    system::{Commands, In, Query, ResMut},
    template::template,
    world::World,
};
use bevy_editor_actions::{
    ActionArgs, ActionPalette, ActionPaletteAppExt, ActionResult, ActionTooltip, EditorAction,
    EditorActions, EditorActionsAppExt, EditorActionsCommandsExt, EditorActionsWorldExt,
    PaletteEntry,
};
use bevy_feathers::{
    controls::{FeathersListRow, FeathersListView, FeathersTextInput, FeathersTextInputContainer},
    display::caption,
    theme::{SurfaceLevel, ThemeBackgroundColor, ThemeBorderColor, ThemeContext, ThemeTextColor},
    tokens,
};
use bevy_fuzzy::FuzzyPattern;
use bevy_input::keyboard::{KeyCode, KeyboardInput};
use bevy_input_focus::{AutoFocus, FocusCause, FocusedInput, InputFocus};
use bevy_log::warn;
use bevy_picking::events::PointerPress;
use bevy_scene::prelude::*;
use bevy_text::{EditableText, EditableTextSystems, LineBreak, Placeholder, TextLayout};
use bevy_ui::{
    percent, px, vh, widget::Text, AlignItems, BorderRadius, BoxShadow, FlexDirection,
    GlobalZIndex, InteractionDisabled, Node, Overflow, PositionType, ScrollIntoView,
    ScrollIntoViewContainer, Selected, UiRect, UiSystems,
};
use bevy_ui_widgets::{popover::PopoverSide, ReselectListRow, ScrollArea, ValueChange};
use bevy_window::Window;

use crate::{
    action_menu::{shortcut_label, ActionShortcut},
    action_tooltip::described_tooltip,
    actions::{ClosePanel, OpenPanel, SetInspectorMode, SetPresentation, ToggleCommandPalette},
    dock::InspectorPanels,
    entity_tree::InspectorUi,
    presentation::{CurrentPresentation, InspectorPresentationRoot, InspectorPresentations},
    InspectorMode,
};

const PALETTE_Z: i32 = 95;

/// The root of an open command palette, which covers the window and closes the palette when
/// pressed.
#[derive(Component)]
pub(crate) struct CommandPalette {
    restore_focus: Option<Entity>,
    items: Vec<PaletteItem>,
    query: String,
    shown: Vec<usize>,
    highlight: Option<usize>,
    submit: bool,
}

struct PaletteItem {
    label: String,
    description: String,
    action: Cow<'static, str>,
    args: ActionArgs,
    available: bool,
    reason: Option<String>,
}

/// The text input of the command palette.
#[derive(Component, Clone, Default)]
pub(crate) struct PaletteInput;

/// The list of the command palette, with the indices of the items its rows show.
#[derive(Component, Clone, Default)]
pub(crate) struct PaletteList(Vec<usize>);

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
            .rank(&self.items, |item| item.label.as_str())
            .into_iter()
            .map(|ranked| ranked.index)
            .partition(|&index| self.items[index].available);
        self.shown = available;
        self.shown.extend(unavailable);
        self.highlight = (!self.shown.is_empty()).then_some(0);
    }

    fn step(&mut self, delta: isize) {
        let Some(highlight) = self.highlight else {
            return;
        };
        let len = self.shown.len() as isize;
        self.highlight = Some((highlight as isize + delta).rem_euclid(len) as usize);
    }

    fn available_row(&self, row: usize) -> Option<&PaletteItem> {
        self.shown
            .get(row)
            .map(|&index| &self.items[index])
            .filter(|item| item.available)
    }
}

pub(crate) fn build(app: &mut App) {
    app.register_editor_action::<ToggleCommandPalette>()
        .add_palette_entry(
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
                keep_palette_focus.ambiguous_with_all(),
                sync_palette_rows,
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
        world.get_resource::<CurrentPresentation>(),
    ) else {
        return Vec::new();
    };
    if presentations.iter().count() < 2 {
        return Vec::new();
    }
    presentations
        .iter()
        .filter(|(key, _)| *key != current.key())
        .map(|(key, presentation)| {
            PaletteEntry::of::<SetPresentation>(format!("Switch to {}", presentation.label()))
                .with_args(SetPresentation::args(key))
        })
        .collect()
}

pub(crate) fn palette_available(
    In(_): In<ActionArgs>,
    roots: Query<&Visibility, With<InspectorPresentationRoot>>,
) -> bool {
    roots
        .iter()
        .any(|visibility| *visibility != Visibility::Hidden)
}

pub(crate) fn palette_unavailable_reason(_: In<ActionArgs>) -> Option<String> {
    Some("The inspector is hidden".into())
}

pub(crate) fn toggle_palette(In(_): In<ActionArgs>, world: &mut World) -> ActionResult {
    let open = world
        .query::<(Entity, &CommandPalette)>()
        .iter(world)
        .next()
        .map(|(root, palette)| (root, palette.restore_focus));
    match open {
        Some((root, restore_focus)) => close_palette(world, root, restore_focus),
        None => open_palette(world),
    }
    ActionResult::Finished
}

fn open_palette(world: &mut World) {
    let entries = ActionPalette::list(world);
    let mut items: Vec<PaletteItem> = {
        let actions = world.resource::<EditorActions>();
        entries
            .into_iter()
            .filter(|entry| entry.action != ToggleCommandPalette::ID)
            .map(|entry| PaletteItem {
                description: actions
                    .get(&entry.action)
                    .map(|info| info.description().into())
                    .unwrap_or_default(),
                label: entry.label,
                action: entry.action,
                args: entry.args,
                available: false,
                reason: None,
            })
            .collect()
    };
    for item in &mut items {
        item.available = world
            .is_editor_action_available_with(&item.action, item.args.clone())
            .unwrap_or(false);
        if !item.available {
            item.reason = world
                .editor_action_unavailable_reason(&item.action, item.args.clone())
                .ok()
                .flatten();
        }
    }
    let mut palette = CommandPalette {
        restore_focus: world.get_resource::<InputFocus>().and_then(InputFocus::get),
        items,
        query: String::new(),
        shown: Vec::new(),
        highlight: None,
        submit: false,
    };
    palette.filter();
    match world.spawn_scene(palette_scene()) {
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
    commands.run_editor_action_by_id_with(item.action.clone(), item.args.clone());
}

fn palette_scene() -> impl Scene {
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
                    template(|_| Ok(Placeholder::new("Search actions...")))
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
            ]
        ]
    }
}

fn palette_row(row: usize, item: &PaletteItem, highlighted: bool) -> impl Scene {
    let label = item.label.clone();
    let description = item.description.clone();
    let shortcut = ActionShortcut::new(item.action.clone(), item.args.clone());
    let disabled = (!item.available).then_some(bsn! { InteractionDisabled });
    let reason = item.reason.clone().map(|reason| {
        let (tooltip, parts) = described_tooltip(
            ActionTooltip {
                reason: Some(reason),
                ..Default::default()
            },
            PopoverSide::Right,
        );
        bsn! { tooltip parts }
    });
    let selected = highlighted.then_some(bsn! { Selected });
    bsn! {
        @FeathersListRow
        PaletteRow(row)
        Node {
            column_gap: px(12),
        }
        @{disabled}
        @{reason}
        @{selected}
        Children [
            @caption(label)
            Node {
                flex_shrink: 0.0,
            }
            --
            Text(description)
            ThemeTextColor(tokens::TEXT_DIM)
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
    mut commands: Commands,
) {
    let (Ok(palette), Ok((mut list, children))) = (palettes.single(), lists.single_mut()) else {
        return;
    };
    if !(palette.is_changed() || list.is_added()) {
        return;
    }
    if list.0 != palette.shown {
        let Some(inner) = children
            .iter()
            .copied()
            .find(|child| scroll_areas.contains(*child))
        else {
            return;
        };
        list.0.clone_from(&palette.shown);
        let scenes: Vec<_> = palette
            .shown
            .iter()
            .enumerate()
            .map(|(row, &index)| {
                palette_row(row, &palette.items[index], palette.highlight == Some(row))
            })
            .collect();
        commands
            .entity(inner)
            .despawn_related::<Children>()
            .apply_scene(bsn! { Children [ {scenes} ] });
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
    use alloc::{string::ToString, vec::Vec};

    use bevy_app::App;
    use bevy_ecs::{observer::On, prelude::*};
    use bevy_editor_actions::{
        ActionArgs, ActionKeymap, ActionKeymapAppExt, ActionRan, EditorAction,
        EditorActionsWorldExt, KeyChord,
    };
    use bevy_input::{
        keyboard::{Key, KeyCode, KeyboardInput},
        ButtonState,
    };
    use bevy_input_focus::{
        acquire_focus, on_window_acquire_focus_clear, AcquireFocus, FocusCause, FocusedInput,
        InputDispatchPlugin, InputFocus,
    };
    use bevy_math::Vec2;
    use bevy_picking::{
        backend::HitData,
        events::PointerPress,
        pointer::{Location, PointerButton, PointerId},
    };
    use bevy_text::EditableText;
    use bevy_time::{Time, Virtual};
    use bevy_ui::{widget::Text, InteractionDisabled, Node, Selected};
    use bevy_window::{PrimaryWindow, Window, WindowRef};

    use super::{CommandPalette, PaletteInput, PaletteRow};
    use crate::{
        actions::{SetPresentation, StepTime, ToggleInspector},
        dock::InspectorPanels,
        overlay::tests::{
            close_panel, press, release_keys, send_key, test_app, write_key, DETAILS,
        },
        presentation::{InspectorOverlayKey, InspectorPresentation, InspectorPresentationAppExt},
        InspectorMode,
    };

    #[derive(Resource, Default)]
    struct Ran(Vec<String>);

    fn record_runs(app: &mut App) {
        app.init_resource::<Ran>()
            .add_observer(|ran: On<ActionRan>, mut log: ResMut<Ran>| {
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

    fn press_code(app: &mut App, code: KeyCode, logical_key: Key) {
        send_key(app, &[], code, logical_key);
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
        };
        app.world_mut()
            .trigger(FocusedInput::new(input, event, input));
        app.update();
    }

    #[test]
    fn f12_toggles_the_inspector_through_the_keymap() {
        let mut app = test_app();
        record_runs(&mut app);
        press(&mut app);
        press(&mut app);
        assert_eq!(ran(&app, ToggleInspector::ID), 2);
        assert_eq!(
            app.world()
                .resource::<ActionKeymap>()
                .chord_for(ToggleInspector::ID, &ActionArgs::new()),
            Some(KeyChord::code(KeyCode::F12))
        );

        app.insert_resource(InspectorOverlayKey(KeyCode::F2));
        press_code(&mut app, KeyCode::F12, Key::F12);
        assert_eq!(ran(&app, ToggleInspector::ID), 2);
        press_code(&mut app, KeyCode::F2, Key::F2);
        assert_eq!(ran(&app, ToggleInspector::ID), 3);
    }

    #[test]
    fn f10_steps_only_while_paused_and_shown() {
        let mut app = test_app();
        record_runs(&mut app);
        app.world_mut().resource_mut::<Time<Virtual>>().pause();
        press_code(&mut app, KeyCode::F10, Key::F10);
        assert_eq!(ran(&app, StepTime::ID), 0);

        press(&mut app);
        app.world_mut().resource_mut::<Time<Virtual>>().unpause();
        press_code(&mut app, KeyCode::F10, Key::F10);
        assert_eq!(ran(&app, StepTime::ID), 0);

        app.world_mut().resource_mut::<Time<Virtual>>().pause();
        press_code(&mut app, KeyCode::F10, Key::F10);
        assert_eq!(ran(&app, StepTime::ID), 1);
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
    fn the_palette_lists_parameterless_actions_and_registered_entries_but_not_itself() {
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
            "Expand All",
            "Set Mode: Edit",
            "Set Mode: Preview",
        ] {
            assert!(listed.iter().any(|label| label == expected), "{expected}");
        }
        assert!(listed.contains(&alloc::format!("Close Panel: {details}")));
        assert!(!listed.iter().any(|label| label == "Command Palette"));
        assert!(!listed.iter().any(|label| label == "Select"));
        assert!(!listed.iter().any(|label| label.starts_with("Switch to")));
        let listed = rows(&mut app);
        assert!(listed[0].highlighted);
        assert_eq!(listed.iter().filter(|row| row.highlighted).count(), 1);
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

        close_panel(&mut app, DETAILS);
        open_palette(&mut app);
        let listed = labels(&mut app);
        assert!(listed.contains(&alloc::format!("Open Panel: {details}")));
        assert!(!listed.contains(&alloc::format!("Close Panel: {details}")));
    }

    #[test]
    fn a_second_presentation_adds_a_switch_entry() {
        let mut app = shown_app();
        app.register_inspector_presentation(
            "second",
            InspectorPresentation::new("Second", || bevy_scene::prelude::bsn! { Node }),
        );
        open_palette(&mut app);
        type_query(&mut app, "switch");
        assert_eq!(labels(&mut app), ["Switch to Second"]);
        key(&mut app, KeyCode::Enter, Key::Enter);
        assert_eq!(ran(&app, SetPresentation::ID), 1);
        assert!(palette(&mut app).is_none());
    }

    #[test]
    fn hiding_the_inspector_or_switching_presentation_closes_the_palette() {
        let mut app = shown_app();
        open_palette(&mut app);
        app.world_mut()
            .run_editor_action::<ToggleInspector>()
            .unwrap();
        app.update();
        assert!(palette(&mut app).is_none());
        assert_eq!(app.world().resource::<InputFocus>().get(), None);

        app.world_mut()
            .run_editor_action::<ToggleInspector>()
            .unwrap();
        app.register_inspector_presentation(
            "second",
            InspectorPresentation::new("Second", || bevy_scene::prelude::bsn! { Node }),
        );
        open_palette(&mut app);
        app.world_mut()
            .run_editor_action_by_id_with(SetPresentation::ID, SetPresentation::args("second"))
            .unwrap();
        app.update();
        assert!(palette(&mut app).is_none());
    }

    fn focused(app: &App) -> Option<Entity> {
        app.world().resource::<InputFocus>().get()
    }

    #[test]
    fn function_keys_fire_while_a_text_input_has_focus_but_letters_do_not() {
        let mut app = shown_app();
        app.bind_editor_action::<StepTime>(KeyChord::character('k'));
        app.world_mut().resource_mut::<Time<Virtual>>().pause();
        open_palette(&mut app);
        assert_eq!(focused(&app), Some(input(&mut app)));

        send_key(&mut app, &[], KeyCode::KeyK, Key::Character("k".into()));
        assert_eq!(ran(&app, StepTime::ID), 0);
        press_code(&mut app, KeyCode::F10, Key::F10);
        assert_eq!(ran(&app, StepTime::ID), 1);
        press_code(&mut app, KeyCode::F12, Key::F12);
        assert_eq!(ran(&app, ToggleInspector::ID), 2);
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
        };
        app.world_mut().trigger(FocusedInput::new(row, event, root));
        app.update();
        assert!(palette(&mut app).is_none());
    }

    fn typing_app() -> App {
        let mut app = test_app();
        app.add_plugins((
            bevy_input::InputPlugin,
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
            write_key(app, &[], code, Key::Character(character.to_string().into()));
        }
    }

    fn write_enter(app: &mut App) {
        write_key(app, &[], KeyCode::Enter, Key::Enter);
    }

    #[test]
    fn enter_runs_the_entry_for_text_typed_in_the_same_frame() {
        let mut app = typing_app();
        open_palette(&mut app);
        write_text(&mut app, "preview");
        write_enter(&mut app);
        app.update();
        release_keys(&mut app);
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
            release_keys(&mut app);
        }
        write_enter(&mut app);
        app.update();
        release_keys(&mut app);
        app.update();
        assert!(palette(&mut app).is_none());
        assert_eq!(
            *app.world().resource::<InspectorMode>(),
            InspectorMode::Preview
        );
    }

    #[test]
    fn dimmed_rows_give_their_reason_and_others_have_no_tooltip() {
        let mut app = shown_app();
        open_palette(&mut app);
        app.update();
        let world = app.world_mut();
        let rows: Vec<(String, bool, Option<String>)> = world
            .query::<(Entity, &PaletteRow)>()
            .iter(world)
            .map(|(row, _)| {
                let label = world
                    .get::<Children>(row)
                    .and_then(|children| children.first())
                    .and_then(|&caption| world.get::<Text>(caption))
                    .map(|text| text.0.clone())
                    .unwrap_or_default();
                (
                    label,
                    world.get::<InteractionDisabled>(row).is_some(),
                    world
                        .get::<bevy_ui_widgets::Tooltip>(row)
                        .map(|tooltip| tooltip.text.clone()),
                )
            })
            .collect();
        let step = rows.iter().find(|(label, ..)| label == "Step").unwrap();
        assert!(step.1);
        assert_eq!(step.2.as_deref(), Some("Time is not paused"));
        assert!(rows
            .iter()
            .filter(|(_, disabled, _)| !disabled)
            .all(|(.., tooltip)| tooltip.is_none()));
    }
}
