//! Menus whose items run operations, drawn with `bevy_feathers`.
//!
//! [`operation_menu_scenes`] builds the items of a menu from [`OperationMenuItem`]s, for the editor's
//! menu bar and for context menus. An item shows the chord bound to its operation in the
//! [`OperationKeymap`] at its trailing edge. [`InspectorPlugin`](crate::InspectorPlugin) opens the
//! menu of a [`ShowOperationContextMenu`] at the point it asks for.

use alloc::{borrow::Cow, boxed::Box, string::ToString, vec::Vec};

use bevy_ecs::{
    change_detection::{DetectChanges, Ref},
    component::Component,
    hierarchy::{ChildOf, Children},
    observer::On,
    query::With,
    system::{Commands, Query, Res},
};
use bevy_feathers::{
    controls::{context_menu, FeathersMenuDivider, FeathersMenuItem, FeathersSubmenuItem},
    display::caption,
    theme::ThemeTextColor,
    tokens,
};
use bevy_operations::{
    OperationArgs, OperationKeymap, OperationMenuItem, OperationTooltipOptions,
    ShowOperationContextMenu,
};
use bevy_scene::prelude::*;
use bevy_ui::{px, widget::Text, Display, Node, UiGlobalTransform, UiRect, Val};
use bevy_ui_widgets::{popover::PopoverSide, MenuFocusState, MenuPopup, SubmenuItem};

use crate::entity_tree::InspectorUi;

/// Marker for a menu item built from an [`OperationMenuItem::Operation`].
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct OperationMenuItemNode;

/// Shows the chord bound to an operation with its arguments in the [`OperationKeymap`], in the `Text`
/// it is on. The text is hidden while nothing is bound, and follows changes to the keymap.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct OperationShortcut {
    /// The id of the operation.
    pub id: Cow<'static, str>,
    /// The arguments it runs with.
    pub args: OperationArgs,
}

impl OperationShortcut {
    /// The shortcut of the operation registered under `id`, run with `args`.
    pub fn new(id: impl Into<Cow<'static, str>>, args: OperationArgs) -> Self {
        Self {
            id: id.into(),
            args,
        }
    }
}

/// A dimmed text at the trailing edge of a row that shows the chord of `shortcut`.
pub fn shortcut_label(shortcut: OperationShortcut) -> impl Scene {
    bsn! {
        Text("")
        ThemeTextColor(tokens::TEXT_DIM)
        Node {
            margin: UiRect::left(Val::Auto),
            padding: UiRect::left(px(24)),
            flex_shrink: 0.0,
            display: Display::None,
        }
        shortcut
    }
}

pub(crate) fn sync_operation_shortcuts(
    keymap: Res<OperationKeymap>,
    mut labels: Query<(Ref<OperationShortcut>, &mut Text, &mut Node)>,
) {
    let refresh = keymap.is_changed();
    for (shortcut, mut text, mut node) in &mut labels {
        if !(refresh || shortcut.is_added()) {
            continue;
        }
        let chord = keymap
            .chord_for(&shortcut.id, &shortcut.args)
            .map(|chord| chord.to_string())
            .unwrap_or_default();
        let display = if chord.is_empty() {
            Display::None
        } else {
            Display::Flex
        };
        if text.0 != chord {
            text.0 = chord;
        }
        if node.display != display {
            node.display = display;
        }
    }
}

/// The scenes of the items of a menu built from `items`, in order.
///
/// An item that runs an operation shows the chord bound to it at its trailing edge, see
/// [`OperationShortcut`]. Its tooltip shows only the operation's description and why it is unavailable,
/// see [`OperationTooltipOptions::MENU_ITEM`].
pub fn operation_menu_scenes(items: Vec<OperationMenuItem>) -> Vec<Box<dyn Scene>> {
    items.into_iter().map(operation_menu_scene).collect()
}

fn operation_menu_scene(item: OperationMenuItem) -> Box<dyn Scene> {
    match item {
        OperationMenuItem::Operation { label, run } => {
            let shortcut = OperationShortcut::new(run.id.clone(), run.args.clone());
            let tooltip = OperationTooltipOptions::MENU_ITEM;
            Box::new(bsn! {
                @FeathersMenuItem {
                    @caption: bsn_list! { @caption(label) },
                }
                OperationMenuItemNode
                run
                tooltip
                Children [
                    @shortcut_label(shortcut)
                ]
            })
        }
        OperationMenuItem::Separator => Box::new(bsn! { @FeathersMenuDivider }),
        OperationMenuItem::Submenu { title, items } => {
            let items = operation_menu_scenes(items);
            Box::new(bsn! {
                @FeathersSubmenuItem {
                    @caption: bsn_list! { @caption(title) },
                    @items: bsn_list! { {items} },
                }
            })
        }
    }
}

/// Puts the tooltip of each item of an open submenu on the side away from the menu the submenu
/// opened from: on the right when the submenu opened to the right, on the left when it opened to
/// the left. Items of other menus keep the side of [`OperationTooltipOptions::MENU_ITEM`].
pub(crate) fn place_submenu_item_tooltips(
    mut items: Query<(&ChildOf, &mut OperationTooltipOptions), With<OperationMenuItemNode>>,
    popups: Query<(&ChildOf, &MenuFocusState, &UiGlobalTransform), With<MenuPopup>>,
    submenus: Query<&UiGlobalTransform, With<SubmenuItem>>,
) {
    for (parent, mut options) in &mut items {
        let Ok((popup_parent, state, popup)) = popups.get(parent.parent()) else {
            continue;
        };
        if *state == MenuFocusState::Closed {
            continue;
        }
        let Ok(submenu) = submenus.get(popup_parent.parent()) else {
            continue;
        };
        let side = if popup.translation.x >= submenu.translation.x {
            PopoverSide::Right
        } else {
            PopoverSide::Left
        };
        if options.side != side {
            options.side = side;
        }
    }
}

pub(crate) fn show_operation_context_menu(
    show: On<ShowOperationContextMenu>,
    mut commands: Commands,
) {
    let menu = context_menu(&show.request, operation_menu_scenes(show.items.clone()));
    commands.spawn_scene(bsn! {
        @{menu}
        InspectorUi
    });
}

#[cfg(test)]
mod tests {
    use alloc::{string::String, vec::Vec};

    use bevy_app::App;
    use bevy_camera::visibility::Visibility;
    use bevy_ecs::system::In;
    use bevy_ecs::{
        entity::Entity,
        hierarchy::{ChildOf, Children},
        name::Name,
        query::With,
    };
    use bevy_feathers::controls::FeathersTooltipContent;
    use bevy_input::{
        keyboard::{Key, KeyCode, KeyboardInput},
        ButtonState,
    };
    use bevy_input_focus::FocusedInput;
    use bevy_input_focus::{InputFocus, InputFocusVisible};
    use bevy_operations::{
        OperationArgs, OperationContextMenu, OperationContextMenuAppExt, OperationInfo,
        OperationMenuEntry, OperationRegistration, OperationResult, OperationTooltip,
        OperationValue, OperationsAppExt, RunOperation,
    };
    use bevy_time::TimeUpdateStrategy;

    use super::{place_submenu_item_tooltips, OperationMenuItemNode};
    use bevy_math::Vec2;
    use bevy_operations::OperationTooltipOptions;
    use bevy_picking::{
        backend::HitData,
        events::{Pointer, PointerClick},
        pointer::{Location, PointerButton, PointerId},
    };
    use bevy_ui::{Expanded, InteractionDisabled, UiGlobalTransform};
    use bevy_ui_widgets::{
        popover::PopoverSide, ContextMenu, DockTabBinding, MenuFocusState, MenuPopup, SubmenuItem,
        Tooltip, TooltipPlugin, TooltipState,
    };
    use bevy_window::{PrimaryWindow, Window, WindowRef};
    use core::time::Duration;

    use crate::{
        details_panel::{ComponentKey, DetailsCollapsed, DetailsPanelSync},
        dock::InspectorPanels,
        entity_tree::EntityTreeSync,
        operations::{COMPONENT_CONTEXT, ENTITY_CONTEXT, PANEL_CONTEXT},
        overlay::tests::*,
        InspectableEntity, InspectorSelection, InspectorSource,
    };

    /// The overlay, shown, with a primary window for pointer events.
    fn shown_app() -> (App, Entity) {
        let mut app = test_app();
        let window = app
            .world_mut()
            .spawn((Window::default(), PrimaryWindow))
            .id();
        press(&mut app);
        (app, window)
    }

    /// The entity whose [`OperationContextMenu`] is for `context` and has `arg` set to `value`.
    fn menu_target(app: &mut App, context: &str, arg: &str, value: OperationValue) -> Entity {
        let world = app.world_mut();
        world
            .query::<(Entity, &OperationContextMenu)>()
            .iter(world)
            .find(|(_, menu)| menu.context == context && menu.args.get(arg) == Some(&value))
            .unwrap_or_else(|| panic!("no {context} menu with {arg} = {value:?}"))
            .0
    }

    fn right_click(app: &mut App, window: Entity, target: Entity) {
        let location = Location {
            target: bevy_camera::NormalizedRenderTarget::Window(
                WindowRef::Entity(window).normalize(Some(window)).unwrap(),
            ),
            position: Vec2::new(20.0, 20.0),
        };
        app.world_mut().trigger(PointerClick {
            entity: target,
            pointer: Pointer::new(PointerId::Mouse, location),
            button: PointerButton::Secondary,
            hit: HitData::new(window, 0.0, None, None),
            duration: Duration::from_millis(10),
            count: 1,
        });
        app.update();
    }

    fn open_menus(app: &mut App) -> Vec<Entity> {
        let world = app.world_mut();
        world
            .query_filtered::<Entity, With<ContextMenu>>()
            .iter(world)
            .collect()
    }

    /// The items under `root` that run operations, in order, with their operation ids and arguments.
    fn items(app: &App, root: Entity) -> Vec<(Entity, String, Vec<(String, OperationValue)>)> {
        let mut found = Vec::new();
        let mut stack = alloc::vec![root];
        while let Some(entity) = stack.pop() {
            if let Some(run) = app.world().get::<RunOperation>(entity) {
                let args = run
                    .args
                    .iter()
                    .map(|(name, value)| (String::from(name), value.clone()))
                    .collect();
                found.push((entity, run.id.clone().into_owned(), args));
            }
            if let Some(children) = app.world().get::<Children>(entity) {
                stack.extend(children.iter().rev());
            }
        }
        found
    }

    fn item(app: &App, root: Entity, id: &str, args: &[(&str, OperationValue)]) -> Entity {
        items(app, root)
            .into_iter()
            .find(|(_, item_id, item_args)| {
                item_id == id
                    && args
                        .iter()
                        .all(|(name, value)| item_args.iter().any(|(n, v)| n == name && v == value))
            })
            .unwrap_or_else(|| panic!("no item for {id}"))
            .0
    }

    fn submenu_item(app: &App, root: Entity) -> Entity {
        let mut stack = alloc::vec![root];
        while let Some(entity) = stack.pop() {
            if app.world().get::<SubmenuItem>(entity).is_some() {
                return entity;
            }
            if let Some(children) = app.world().get::<Children>(entity) {
                stack.extend(children.iter());
            }
        }
        panic!("no submenu under {root}");
    }

    fn press_enter(app: &mut App, item: Entity) {
        let input = KeyboardInput {
            key_code: KeyCode::Enter,
            logical_key: Key::Enter,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: item,
        };
        app.world_mut()
            .trigger(FocusedInput::new(item, input, item));
        app.update();
    }

    fn spawn_shown(app: &mut App, bundle: impl bevy_ecs::bundle::Bundle) -> Entity {
        let entity = app.world_mut().spawn(bundle).id();
        app.world_mut().resource_mut::<EntityTreeSync>().set_dirty();
        app.update();
        entity
    }

    fn tab_header(app: &mut App, key: &str) -> Entity {
        menu_target(app, PANEL_CONTEXT, "key", OperationValue::from(key))
    }

    #[test]
    fn tree_row_menu_lists_the_entity_operations_and_toggles_visibility() {
        let (mut app, window) = shown_app();
        let subject = spawn_shown(&mut app, (Name::new("Subject"), Visibility::Inherited));
        let row = menu_target(&mut app, ENTITY_CONTEXT, "entity", subject.into());

        right_click(&mut app, window, row);

        let menus = open_menus(&mut app);
        assert_eq!(menus.len(), 1);
        let listed: Vec<(String, Vec<(String, OperationValue)>)> = items(&app, menus[0])
            .into_iter()
            .map(|(_, id, args)| (id, args))
            .collect();
        let with_entity = |id: &str| {
            (
                String::from(id),
                alloc::vec![(String::from("entity"), subject.into())],
            )
        };
        assert_eq!(
            listed,
            [
                with_entity("inspector.entity.select"),
                with_entity("inspector.entity.visibility.toggle"),
                with_entity("inspector.tree.expand_all"),
                with_entity("inspector.tree.collapse_all"),
            ]
        );

        let toggle = item(&app, menus[0], "inspector.entity.visibility.toggle", &[]);
        press_enter(&mut app, toggle);

        assert_eq!(
            app.world().get::<Visibility>(subject),
            Some(&Visibility::Hidden)
        );
        assert!(open_menus(&mut app).is_empty());
    }

    #[test]
    fn tree_row_menu_selects_the_entity() {
        let (mut app, window) = shown_app();
        let subject = spawn_shown(&mut app, Name::new("Subject"));
        let row = menu_target(&mut app, ENTITY_CONTEXT, "entity", subject.into());
        right_click(&mut app, window, row);
        let root = open_menus(&mut app)[0];

        let select = item(&app, root, "inspector.entity.select", &[]);
        press_enter(&mut app, select);

        assert_eq!(
            app.world().resource::<InspectorSelection>().0,
            Some(InspectableEntity::new(subject, InspectorSource::Local))
        );
    }

    #[test]
    fn tree_row_menu_expands_and_collapses_the_rows_below() {
        let (mut app, window) = shown_app();
        let parent = spawn_shown(&mut app, Name::new("Parent"));
        let child = app
            .world_mut()
            .spawn((Name::new("Child"), ChildOf(parent)))
            .id();
        let grandchild = spawn_shown(&mut app, (Name::new("Grandchild"), ChildOf(child)));
        let row = menu_target(&mut app, ENTITY_CONTEXT, "entity", parent.into());

        right_click(&mut app, window, row);
        let root = open_menus(&mut app)[0];
        let expand = item(&app, root, "inspector.tree.expand_all", &[]);
        press_enter(&mut app, expand);

        let index = app.world().resource::<crate::entity_tree::TreeRowIndex>();
        let rows: Vec<Option<Entity>> = [parent, child, grandchild]
            .iter()
            .map(|entity| index.row(*entity, InspectorSource::Local))
            .collect();
        assert!(rows.iter().all(Option::is_some), "every row below exists");
        for row in &rows[..2] {
            assert!(app.world().entity(row.unwrap()).contains::<Expanded>());
        }

        right_click(&mut app, window, row);
        let root = open_menus(&mut app)[0];
        let collapse = item(&app, root, "inspector.tree.collapse_all", &[]);
        press_enter(&mut app, collapse);

        for row in &rows[..2] {
            assert!(!app.world().entity(row.unwrap()).contains::<Expanded>());
        }
    }

    #[test]
    fn tree_row_menu_items_are_disabled_for_targets_they_do_not_apply_to() {
        let (mut app, window) = shown_app();
        let plain = spawn_shown(&mut app, Name::new("Plain"));
        let visible = spawn_shown(&mut app, (Name::new("Visible"), Visibility::Inherited));
        let disabled = |app: &mut App, entity: Entity, id: &str| {
            let row = menu_target(app, ENTITY_CONTEXT, "entity", entity.into());
            right_click(app, window, row);
            let root = open_menus(app)[0];
            let found = item(app, root, id, &[]);
            app.world().get::<InteractionDisabled>(found).is_some()
        };

        assert!(disabled(
            &mut app,
            plain,
            "inspector.entity.visibility.toggle"
        ));
        assert!(!disabled(
            &mut app,
            visible,
            "inspector.entity.visibility.toggle"
        ));
        assert!(disabled(&mut app, plain, "inspector.tree.expand_all"));
        assert!(disabled(&mut app, plain, "inspector.tree.collapse_all"));
        assert!(!disabled(&mut app, plain, "inspector.entity.select"));

        app.world_mut().resource_mut::<InspectorSelection>().0 =
            Some(InspectableEntity::new(plain, InspectorSource::Local));
        assert!(disabled(&mut app, plain, "inspector.entity.select"));
        assert!(!disabled(&mut app, visible, "inspector.entity.select"));
    }

    #[test]
    fn hiding_the_inspector_closes_its_context_menu() {
        let (mut app, window) = shown_app();
        let subject = spawn_shown(&mut app, Name::new("Subject"));
        let row = menu_target(&mut app, ENTITY_CONTEXT, "entity", subject.into());
        right_click(&mut app, window, row);
        assert_eq!(open_menus(&mut app).len(), 1);

        press(&mut app);
        app.update();

        assert!(open_menus(&mut app).is_empty());
    }

    #[test]
    fn tab_menu_close_closes_the_panel() {
        let (mut app, window) = shown_app();
        let header = tab_header(&mut app, DETAILS);
        assert!(app.world().get::<DockTabBinding>(header).is_some());

        right_click(&mut app, window, header);
        let root = open_menus(&mut app)[0];
        let close = item(
            &app,
            root,
            "inspector.panel.close",
            &[("key", DETAILS.into())],
        );
        press_enter(&mut app, close);

        assert!(!app.world().resource::<InspectorPanels>().is_open(DETAILS));
        assert!(dock_tree(&mut app).find_panel(DETAILS).is_none());
    }

    #[test]
    fn tab_menu_move_to_right_moves_the_panel_to_the_right_group() {
        let (mut app, window) = shown_app();
        let header = tab_header(&mut app, RESOURCES);

        right_click(&mut app, window, header);
        let root = open_menus(&mut app)[0];
        let submenu = submenu_item(&app, root);
        press_enter(&mut app, submenu);
        let popup = app
            .world()
            .get::<Children>(submenu)
            .unwrap()
            .iter()
            .copied()
            .find(|child| app.world().get::<MenuPopup>(*child).is_some())
            .unwrap();
        assert_eq!(
            app.world().get::<MenuFocusState>(popup),
            Some(&MenuFocusState::Open)
        );
        assert_eq!(
            app.world().get::<Visibility>(popup),
            Some(&Visibility::Inherited)
        );
        let left = item(
            &app,
            submenu,
            "inspector.panel.move",
            &[("key", RESOURCES.into()), ("placement", "left".into())],
        );
        assert!(app.world().get::<InteractionDisabled>(left).is_some());
        let right = item(
            &app,
            submenu,
            "inspector.panel.move",
            &[("key", RESOURCES.into()), ("placement", "right".into())],
        );
        assert!(app.world().get::<InteractionDisabled>(right).is_none());
        assert_eq!(app.world().resource::<InputFocus>().get(), Some(left));
        press_enter(&mut app, right);

        let (tabs, active) = group_tabs(&mut app, RESOURCES);
        assert!(tabs.iter().any(|tab| tab == DETAILS));
        assert_eq!(active.as_deref(), Some(RESOURCES));
        assert!(open_menus(&mut app).is_empty());
    }

    #[test]
    fn component_card_menu_collapses_and_expands_cards() {
        let (mut app, window) = shown_app();
        app.register_type::<Name>();
        let subject = app.world_mut().spawn(Name::new("Card")).id();
        app.world_mut().resource_mut::<InspectorSelection>().0 =
            Some(InspectableEntity::new(subject, InspectorSource::Local));
        app.world_mut()
            .resource_mut::<DetailsPanelSync>()
            .set_dirty();
        app.update();
        let name = "bevy_ecs::name::Name";
        let key = ComponentKey::from(name);
        assert!(app
            .world()
            .resource::<DetailsCollapsed>()
            .is_collapsed(&key));
        let choose = |app: &mut App, id: &str| {
            let header = menu_target(app, COMPONENT_CONTEXT, "component", name.into());
            right_click(app, window, header);
            let root = open_menus(app)[0];
            let chosen = item(app, root, id, &[]);
            press_enter(app, chosen);
        };

        let collapse_disabled = |app: &mut App| {
            let header = menu_target(app, COMPONENT_CONTEXT, "component", name.into());
            right_click(app, window, header);
            let root = open_menus(app)[0];
            let collapse = item(app, root, "inspector.details.collapse", &[]);
            app.world().get::<InteractionDisabled>(collapse).is_some()
        };
        assert!(collapse_disabled(&mut app));

        choose(&mut app, "inspector.details.expand");
        assert!(!collapse_disabled(&mut app));
        assert!(!app
            .world()
            .resource::<DetailsCollapsed>()
            .is_collapsed(&key));

        choose(&mut app, "inspector.details.collapse");
        assert!(app
            .world()
            .resource::<DetailsCollapsed>()
            .is_collapsed(&key));

        choose(&mut app, "inspector.details.expand_all");
        assert!(!app
            .world()
            .resource::<DetailsCollapsed>()
            .is_collapsed(&key));

        choose(&mut app, "inspector.details.collapse_all");
        assert!(app
            .world()
            .resource::<DetailsCollapsed>()
            .is_collapsed(&key));
    }

    fn tooltip_text(app: &App, entity: Entity) -> Option<String> {
        app.world()
            .get::<Tooltip>(entity)
            .map(|tooltip| tooltip.text.clone())
    }

    #[test]
    fn disabled_tree_row_entries_give_their_reasons() {
        let (mut app, window) = shown_app();
        let leaf = spawn_shown(&mut app, Name::new("Leaf"));
        let row = menu_target(&mut app, ENTITY_CONTEXT, "entity", leaf.into());
        right_click(&mut app, window, row);
        let root = open_menus(&mut app)[0];
        let expand = item(&app, root, "inspector.tree.expand_all", &[]);
        let visibility = item(&app, root, "inspector.entity.visibility.toggle", &[]);
        app.update();

        assert_eq!(
            tooltip_text(&app, expand).as_deref(),
            Some("Expands an entity's row and every row below it\nThis row has no children")
        );
        assert_eq!(
            app.world().get::<Tooltip>(expand).unwrap().side,
            PopoverSide::Left
        );
        let parts = app.world().get::<OperationTooltip>(visibility).unwrap();
        assert_eq!(parts.label, None);
        assert_eq!(
            parts.reason.as_deref(),
            Some("This entity has no Visibility")
        );
        assert!(app.world().get::<FeathersTooltipContent>(expand).is_some());
    }

    #[test]
    fn menu_entry_with_nothing_but_its_label_gets_no_tooltip() {
        let (mut app, window) = shown_app();
        app.register_operation_with(OperationRegistration::new(
            OperationInfo::new("test.plain", "Plain"),
            |In(_): In<OperationArgs>| OperationResult::Finished,
        ))
        .add_context_menu_entry(
            ENTITY_CONTEXT,
            OperationMenuEntry::operation_by_id("test.plain"),
        );
        let subject = spawn_shown(&mut app, Name::new("Subject"));
        let row = menu_target(&mut app, ENTITY_CONTEXT, "entity", subject.into());
        right_click(&mut app, window, row);
        let root = open_menus(&mut app)[0];
        let plain = item(&app, root, "test.plain", &[]);
        let select = item(&app, root, "inspector.entity.select", &[]);
        app.update();

        assert_eq!(tooltip_text(&app, plain), None);
        assert_eq!(
            tooltip_text(&app, select).as_deref(),
            Some("Selects an entity in the inspector")
        );
    }

    fn press_key(app: &mut App, item: Entity, key_code: KeyCode, logical_key: Key) {
        let input = KeyboardInput {
            key_code,
            logical_key,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: item,
        };
        app.world_mut()
            .trigger(FocusedInput::new(item, input, item));
        app.update();
    }

    #[test]
    fn moving_through_a_menu_with_the_keyboard_shows_no_tooltip() {
        let (mut app, window) = shown_app();
        app.add_plugins(TooltipPlugin)
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                100,
            )));
        app.world_mut().resource_mut::<InputFocusVisible>().0 = true;
        let subject = spawn_shown(&mut app, Name::new("Subject"));
        let row = menu_target(&mut app, ENTITY_CONTEXT, "entity", subject.into());
        right_click(&mut app, window, row);
        for _ in 0..3 {
            let focused = app.world().resource::<InputFocus>().get().unwrap();
            assert!(app.world().get::<Tooltip>(focused).is_some());
            for _ in 0..8 {
                app.update();
            }
            assert_eq!(app.world().resource::<TooltipState>().shown(), None);
            press_key(&mut app, focused, KeyCode::ArrowDown, Key::ArrowDown);
        }
    }

    #[test]
    fn submenu_item_tooltips_go_on_the_side_away_from_the_parent_menu() {
        let mut world = bevy_ecs::world::World::new();
        let mut system = bevy_ecs::system::IntoSystem::into_system(place_submenu_item_tooltips);
        let mut placed = |world: &mut bevy_ecs::world::World, popup_x: f32| {
            let submenu = world
                .spawn((SubmenuItem, UiGlobalTransform::from_xy(100.0, 50.0)))
                .id();
            let popup = world
                .spawn((
                    MenuPopup::default(),
                    MenuFocusState::Open,
                    UiGlobalTransform::from_xy(popup_x, 60.0),
                    ChildOf(submenu),
                ))
                .id();
            let item = world
                .spawn((
                    OperationMenuItemNode,
                    OperationTooltipOptions::MENU_ITEM,
                    ChildOf(popup),
                ))
                .id();
            let top_level = world
                .spawn((OperationMenuItemNode, OperationTooltipOptions::MENU_ITEM))
                .id();
            bevy_ecs::system::System::initialize(&mut system, world);
            bevy_ecs::system::System::run(&mut system, (), world).unwrap();
            world.flush();
            (
                world.get::<OperationTooltipOptions>(item).unwrap().side,
                world
                    .get::<OperationTooltipOptions>(top_level)
                    .unwrap()
                    .side,
            )
        };
        assert_eq!(
            placed(&mut world, 220.0),
            (PopoverSide::Right, PopoverSide::Left)
        );
        assert_eq!(
            placed(&mut world, -20.0),
            (PopoverSide::Left, PopoverSide::Left)
        );
    }
}
