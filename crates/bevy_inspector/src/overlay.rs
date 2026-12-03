//! The inspector overlay, a presentation whose panels open over any app.
//!
//! [`InspectorOverlayPlugin`] is part of `DefaultPlugins` when the `inspector` cargo feature is
//! enabled, so the app needs no code of its own. It is the default
//! [presentation](crate::presentation), hidden until the toggle key is pressed. Its panels are not
//! spawned until they are first shown, and they render through the app's default UI camera, so a
//! camera with a viewport limits them to that viewport.
//!
//! The overlay's panels are tabs of an [`InspectorDock`](crate::dock::InspectorDock) that fills
//! the window, with the entity tree and the resource list on the left and the details on the
//! right. The group between them has no tabs and shows the app, and the pointer reaches the app or
//! picks for the inspector there, depending on the [`InspectorMode`](crate::InspectorMode). Tabs
//! can be dragged between groups or to the edge of one, and a draggable toolbar holds the
//! [`mode_toggle`], the [`time_controls`], the Panel menu and the View menu of presentations. The
//! toolbar's controls run editor actions.

use bevy_app::{App, Plugin};
use bevy_ecs::{component::Component, hierarchy::Children, name::Name};
use bevy_feathers::{
    constants::{icons, size},
    controls::ButtonVariant,
    display::icon,
    theme::{InheritableThemeTextColor, ThemeBackgroundColor, ThemeBorderColor},
    tokens, FeathersPlugins,
};
use bevy_picking::{cursor::EntityCursor, Pickable};
use bevy_scene::prelude::*;
use bevy_ui::{
    percent, px, AlignItems, BorderRadius, FlexDirection, FlexWrap, GlobalZIndex, Node,
    PositionType, UiRect,
};
use bevy_ui_widgets::{Dialog, DialogDragHandle, DragOverlayRoot};
use bevy_window::SystemCursorIcon;

use crate::{
    dock::{inspector_dock, panel_menu},
    entity_tree::InspectorUi,
    mode_toggle::mode_toggle,
    presentation::{
        presentation_menu, InspectorPresentation, InspectorPresentationAppExt,
        InspectorPresentationPlugin, InspectorPresentations,
    },
    time_controls::time_controls,
};

/// Registers the overlay as the presentation [`InspectorPresentations::OVERLAY`].
///
/// It adds `FeathersPlugins`, and [`InspectorPresentationPlugin`] if it has not been added.
#[derive(Default)]
pub struct InspectorOverlayPlugin;

impl Plugin for InspectorOverlayPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(FeathersPlugins);
        if !app.is_plugin_added::<InspectorPresentationPlugin>() {
            app.add_plugins(InspectorPresentationPlugin::default());
        }
        register_overlay_presentation(app);
    }
}

fn register_overlay_presentation(app: &mut App) {
    app.register_inspector_presentation(
        InspectorPresentations::OVERLAY,
        InspectorPresentation::new("Overlay", overlay_scene),
    );
}

const OVERLAY_Z: i32 = 40;

/// Marker for the root entity of the inspector overlay.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct InspectorOverlay;

#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct OverlayDock;

fn overlay_scene() -> impl Scene {
    bsn! {
        InspectorOverlay
        InspectorUi
        Name::new("Inspector")
        GlobalZIndex(OVERLAY_Z)
        Node {
            position_type: PositionType::Absolute,
            width: percent(100),
            height: percent(100),
        }
        DragOverlayRoot
        Pickable::IGNORE
        Children [
            @inspector_dock()
            OverlayDock
            --
            @toolbar()
        ]
    }
}

/// The overlay's draggable toolbar: the mode toggle, the time controls, and the Panel and View
/// menus.
pub(crate) fn toolbar() -> impl Scene {
    bsn! {
        Dialog
        Node {
            position_type: PositionType::Absolute,
            left: percent(20),
            top: px(8),
            max_width: percent(78),
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            align_items: AlignItems::Center,
            column_gap: px(6),
            row_gap: px(3),
            padding: UiRect::all(px(3)),
            border: UiRect::all(px(1)),
            border_radius: BorderRadius::all(px(4)),
        }
        ThemeBackgroundColor(tokens::DIALOG_BG)
        ThemeBorderColor(tokens::DIALOG_BORDER)
        InheritableThemeTextColor(tokens::DIALOG_TEXT)
        Children [
            @mode_toggle()
            --
            @time_controls()
            --
            @panel_menu(ButtonVariant::Normal, true, size::MEDIUM_FONT)
            --
            @presentation_menu(ButtonVariant::Normal)
            --
            DialogDragHandle
            EntityCursor::System(SystemCursorIcon::Grab)
            Node {
                align_items: AlignItems::Center,
            }
            Children [
                @icon(icons::GRIP_VERTICAL)
            ]
        ]
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        actions::*, dock::*, mode_toggle::*, presentation::*, InspectorMode, InspectorPlugin,
    };
    use crate::{
        details_panel_visible,
        entity_tree::{EntityTreeSync, InspectorEntityRow, InspectorHeaderRow, InspectorTreeView},
        entity_tree_visible,
        resource_list::{InspectorResourceList, InspectorResourceRow, ResourceListSync},
        resource_list_visible, InspectableEntity, InspectorSelection, InspectorSource,
    };
    use accesskit::Role;
    use bevy_a11y::AccessibilityNode;
    use bevy_app::PostUpdate;
    use bevy_camera::visibility::InheritedVisibility;
    use bevy_camera::visibility::Visibility;
    use bevy_ecs::{
        entity::Entity, hierarchy::ChildOf, name::Name, prelude::*, system::RunSystemOnce,
    };
    use bevy_editor_actions::{ActionError, EditorAction, EditorActions, EditorActionsWorldExt};
    use bevy_editor_actions::{ActionResult, RunAction};
    use bevy_feathers::controls::FeathersMenuButton;
    use bevy_feathers::{
        controls::{FeathersDockPlugin, FeathersTabsPlugin, SplitPanePlugin},
        dark_theme::create_dark_theme,
        theme::UiTheme,
        FeathersSystems,
    };
    use bevy_input::{keyboard::KeyCode, ButtonInput};
    use bevy_input::{
        keyboard::{Key, KeyboardInput},
        ButtonState,
    };
    use bevy_input_focus::{
        tab_navigation::NavAction, FocusedInput, InputFocus, InputFocusVisible,
    };
    use bevy_ui::UiSystems;
    use bevy_ui::{BackgroundColor, Checkable, Checked, Display};
    use bevy_ui_widgets::{
        Activate, DockChange, DockEdit, DockNodeId, DockPlugin, MenuAction, MenuEvent,
        MenuFocusState, MenuFocusSystem, MenuItemCheckbox, MenuPlugin, SelectedTreeItem, TabPlugin,
        ValueChange,
    };
    use bevy_ui_widgets::{
        DockEdge, DockNodeBinding, DockPanelContent, DockPanelTitle, DockTree, TabList,
    };

    pub(crate) const ENTITIES: &str = InspectorPanels::ENTITIES;
    pub(crate) const RESOURCES: &str = InspectorPanels::RESOURCES;
    pub(crate) const DETAILS: &str = InspectorPanels::DETAILS;

    pub(crate) fn test_app() -> App {
        test_app_with(|_| {})
    }

    pub(crate) fn test_app_with(before_plugins: impl FnOnce(&mut App)) -> App {
        app_with_panels(true, before_plugins)
    }

    /// A test app without [`InspectorDefaultPanelsPlugin`], so no panel is registered.
    pub(crate) fn bare_test_app() -> App {
        app_with_panels(false, |_| {})
    }

    fn app_with_panels(default_panels: bool, before_plugins: impl FnOnce(&mut App)) -> App {
        let mut app = crate::inspector_test_app();
        before_plugins(&mut app);
        if default_panels {
            app.add_plugins(InspectorDefaultPanelsPlugin);
        }
        app.add_plugins((
            bevy_time::TimePlugin,
            TabPlugin,
            DockPlugin,
            FeathersTabsPlugin,
            SplitPanePlugin,
            FeathersDockPlugin,
            MenuPlugin,
            InspectorPlugin,
            InspectorPresentationPlugin::default(),
        ));
        app.init_resource::<ButtonInput<KeyCode>>();
        app.init_resource::<InputFocusVisible>();
        app.add_systems(
            PostUpdate,
            inherit_visibility
                .after(sync_presentation_menu)
                .before(MenuFocusSystem),
        );
        app.configure_sets(PostUpdate, (UiSystems::Prepare, UiSystems::Content).chain());
        app.configure_sets(PostUpdate, FeathersSystems.in_set(UiSystems::Content));
        register_overlay_presentation(&mut app);
        app
    }

    pub(crate) fn inherit_visibility(
        roots: Query<Entity, Without<ChildOf>>,
        children: Query<&Children>,
        mut nodes: Query<(Option<&Visibility>, &mut InheritedVisibility)>,
    ) {
        fn visit(
            entity: Entity,
            parent_visible: bool,
            children: &Query<&Children>,
            nodes: &mut Query<(Option<&Visibility>, &mut InheritedVisibility)>,
        ) {
            let mut visible = parent_visible;
            if let Ok((visibility, mut inherited)) = nodes.get_mut(entity) {
                visible = match visibility {
                    Some(Visibility::Hidden) => false,
                    Some(Visibility::Visible) => true,
                    _ => parent_visible,
                };
                inherited.set_if_neq(if visible {
                    InheritedVisibility::VISIBLE
                } else {
                    InheritedVisibility::HIDDEN
                });
            }
            for &child in children.get(entity).into_iter().flatten() {
                visit(child, visible, children, nodes);
            }
        }
        for root in &roots {
            visit(root, true, &children, &mut nodes);
        }
    }

    pub(crate) fn press(app: &mut App) {
        send_key(app, &[], KeyCode::F12, Key::F12);
    }

    /// Presses `key_code`, which produces `logical_key`, while `modifiers` are held, runs a frame
    /// and releases every key.
    pub(crate) fn send_key(
        app: &mut App,
        modifiers: &[KeyCode],
        key_code: KeyCode,
        logical_key: Key,
    ) {
        write_key(app, modifiers, key_code, logical_key);
        app.update();
        release_keys(app);
    }

    /// Holds `modifiers` and `key_code` and writes the press, without running a frame.
    pub(crate) fn write_key(
        app: &mut App,
        modifiers: &[KeyCode],
        key_code: KeyCode,
        logical_key: Key,
    ) {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        for &modifier in modifiers {
            keys.press(modifier);
        }
        keys.press(key_code);
        let text = match &logical_key {
            Key::Character(text) => Some(text.clone()),
            _ => None,
        };
        let window = app
            .world_mut()
            .query_filtered::<Entity, With<bevy_window::PrimaryWindow>>()
            .iter(app.world())
            .next()
            .unwrap_or(Entity::PLACEHOLDER);
        app.world_mut().write_message(KeyboardInput {
            key_code,
            logical_key,
            state: ButtonState::Pressed,
            text,
            repeat: false,
            window,
        });
    }

    pub(crate) fn release_keys(app: &mut App) {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.release_all();
        keys.clear();
    }

    pub(crate) fn overlays(app: &mut App) -> Vec<Entity> {
        let world = app.world_mut();
        world
            .query_filtered::<Entity, With<InspectorOverlay>>()
            .iter(world)
            .collect()
    }

    pub(crate) fn row_count(app: &mut App, source: Entity) -> usize {
        let world = app.world_mut();
        world
            .query::<&InspectorEntityRow>()
            .iter(world)
            .filter(|row| row.inspected == source)
            .count()
    }

    pub(crate) fn shows(app: &mut App, panel: &str) -> bool {
        let world = app.world_mut();
        match panel {
            ENTITIES => world.run_system_once(entity_tree_visible),
            RESOURCES => world.run_system_once(resource_list_visible),
            DETAILS => world.run_system_once(details_panel_visible),
            _ => unreachable!(),
        }
        .unwrap()
    }

    pub(crate) fn dock_tree(app: &mut App) -> DockTree {
        let dock = single::<With<OverlayDock>>(app);
        app.world().get::<DockTree>(dock).unwrap().clone()
    }

    pub(crate) fn edit_dock(app: &mut App, edit: DockEdit) {
        let dock = single::<With<OverlayDock>>(app);
        app.world_mut().trigger(DockChange {
            dock,
            edit,
            is_final: true,
        });
        app.update();
    }

    fn activate(app: &mut App, panel: &str) {
        let (leaf, tab) = dock_tree(app).find_panel(panel).unwrap();
        edit_dock(app, DockEdit::Activate { leaf, tab });
    }

    fn group(app: &mut App, node: DockNodeId) -> Entity {
        let world = app.world_mut();
        world
            .query::<(Entity, &DockNodeBinding)>()
            .iter(world)
            .find(|(_, binding)| binding.node == node)
            .unwrap()
            .0
    }

    fn see_through(app: &mut App, group: Entity) -> bool {
        let world = app.world();
        let ignores = |entity: Entity| world.get::<Pickable>(entity) == Some(&Pickable::IGNORE);
        let children = world.get::<Children>(group).unwrap();
        ignores(group)
            && world.get::<BackgroundColor>(group).is_none()
            && children.iter().all(|child| {
                if world.get::<TabList>(child).is_some() {
                    world.get::<Node>(child).unwrap().display == Display::None
                } else {
                    ignores(child)
                }
            })
    }

    #[test]
    fn nothing_is_spawned_until_the_key_is_pressed() {
        let mut app = test_app();
        app.update();
        app.update();
        assert!(overlays(&mut app).is_empty());
        assert!(!shows(&mut app, ENTITIES));
        assert!(app
            .world()
            .resource::<UiTheme>()
            .0
            .token_assignments
            .is_empty());
    }

    #[test]
    fn the_key_shows_and_hides_the_overlay() {
        let mut app = test_app();
        press(&mut app);
        let overlay = overlays(&mut app)[0];
        assert!(!app
            .world()
            .resource::<UiTheme>()
            .0
            .token_assignments
            .is_empty());
        assert!(shows(&mut app, ENTITIES));

        press(&mut app);
        assert_eq!(overlays(&mut app), [overlay]);
        assert_eq!(
            app.world().get::<Visibility>(overlay),
            Some(&Visibility::Hidden)
        );
        assert!(!shows(&mut app, ENTITIES));

        press(&mut app);
        assert_eq!(overlays(&mut app), [overlay]);
        assert_eq!(
            app.world().get::<Visibility>(overlay),
            Some(&Visibility::Inherited)
        );
    }

    #[test]
    fn the_dock_opens_with_the_world_views_left_an_empty_center_and_the_details_right() {
        let mut app = test_app();
        press(&mut app);
        let tree = dock_tree(&mut app);
        let root = tree.node(tree.root()).unwrap().as_split().unwrap();
        let groups: Vec<(Vec<&str>, Option<&str>)> = root
            .children()
            .iter()
            .map(|child| {
                let leaf = tree.leaf(child.node).unwrap();
                (
                    leaf.tabs().iter().map(|tab| tab.panel.as_str()).collect(),
                    leaf.active_tab().map(|tab| tab.panel.as_str()),
                )
            })
            .collect();
        let entities = ENTITIES;
        let details = DETAILS;
        assert_eq!(
            groups,
            [
                (vec![entities, RESOURCES], Some(entities)),
                (vec![], None),
                (vec![details], Some(details)),
            ]
        );
        assert!(tree.leaf(root.children()[1].node).unwrap().is_persistent());
        assert_eq!(tree.leaves().count(), 3);
        let sizes: Vec<f32> = root.children().iter().map(|child| child.size).collect();
        let ratios = [sizes[1] / sizes[0], sizes[2] / sizes[0]];
        assert!((ratios[0] - 3.0).abs() < 1e-4 && (ratios[1] - 1.3).abs() < 1e-4);

        let world = app.world_mut();
        let titles: Vec<(String, String)> = world
            .query::<(&DockPanelContent, &DockPanelTitle)>()
            .iter(world)
            .map(|(content, title)| (content.panel.as_str().into(), title.0.clone()))
            .collect();
        assert_eq!(titles.len(), 3);
        for (key, title) in titles {
            let panels = app.world().resource::<InspectorPanels>();
            assert_eq!(panels.get(&key).unwrap().title(), title);
        }
        assert!(shows(&mut app, ENTITIES));
        assert!(!shows(&mut app, RESOURCES));
        assert!(shows(&mut app, DETAILS));
    }

    #[test]
    fn rows_are_current_on_the_frame_the_overlay_opens() {
        let mut app = test_app();
        let subject = app.world_mut().spawn(Name::new("Subject")).id();
        app.update();
        assert_eq!(row_count(&mut app, subject), 0);
        press(&mut app);
        assert_eq!(row_count(&mut app, subject), 1);
    }

    #[test]
    fn the_tree_keeps_syncing_while_virtual_time_is_paused() {
        use bevy_time::{Time, TimeUpdateStrategy, Virtual};

        let mut app = test_app();
        app.insert_resource(TimeUpdateStrategy::ManualDuration(
            core::time::Duration::from_millis(100),
        ));
        press(&mut app);
        app.world_mut().resource_mut::<Time<Virtual>>().pause();
        app.update();
        let late = app.world_mut().spawn(Name::new("Late")).id();
        for _ in 0..5 {
            app.update();
        }
        assert_eq!(row_count(&mut app, late), 1);
    }

    #[test]
    fn hidden_overlay_does_not_sync_and_catches_up_when_shown() {
        let mut app = test_app();
        press(&mut app);
        press(&mut app);
        let subject = app.world_mut().spawn(Name::new("Late")).id();
        app.world_mut().resource_mut::<EntityTreeSync>().set_dirty();
        app.update();
        assert_eq!(row_count(&mut app, subject), 0);
        press(&mut app);
        assert_eq!(row_count(&mut app, subject), 1);
    }

    pub(crate) fn click(app: &mut App, button: Entity) {
        let world = app.world_mut();
        if world.get::<MenuItemCheckbox>(button).is_some() {
            let value = world.get::<Checked>(button).is_none();
            world.trigger(ValueChange {
                source: button,
                value,
                is_final: true,
            });
        } else {
            world.trigger(Activate { entity: button });
        }
        app.update();
    }

    #[test]
    fn dock_tabs_switch_between_the_entity_tree_and_the_resource_list() {
        let mut app = test_app();
        press(&mut app);
        assert!(shows(&mut app, ENTITIES));
        assert!(!shows(&mut app, RESOURCES));

        activate(&mut app, RESOURCES);
        assert!(!shows(&mut app, ENTITIES));
        assert!(shows(&mut app, RESOURCES));
        let world = app.world_mut();
        assert!(world
            .query::<&InspectorResourceRow>()
            .iter(world)
            .next()
            .is_some());

        activate(&mut app, ENTITIES);
        assert!(shows(&mut app, ENTITIES));
        assert!(!shows(&mut app, RESOURCES));
    }

    #[test]
    fn an_inactive_entities_tab_does_not_sync_and_catches_up_when_shown() {
        let mut app = test_app();
        press(&mut app);
        activate(&mut app, RESOURCES);
        let subject = app.world_mut().spawn(Name::new("Late")).id();
        app.world_mut().resource_mut::<EntityTreeSync>().set_dirty();
        app.update();
        assert_eq!(row_count(&mut app, subject), 0);

        activate(&mut app, ENTITIES);
        assert_eq!(row_count(&mut app, subject), 1);
    }

    #[test]
    fn a_tab_moved_to_another_group_keeps_its_content_working() {
        let mut app = test_app();
        press(&mut app);
        let list = single::<With<InspectorResourceList>>(&mut app);
        let tree = dock_tree(&mut app);
        let (right, _) = tree.find_panel(DETAILS).unwrap();
        let (_, resources) = tree.find_panel(RESOURCES).unwrap();
        edit_dock(
            &mut app,
            DockEdit::MoveTab {
                tab: resources,
                to_leaf: right,
                index: None,
            },
        );
        assert_eq!(single::<With<InspectorResourceList>>(&mut app), list);
        assert!(shows(&mut app, ENTITIES));
        assert!(shows(&mut app, RESOURCES));
        assert!(!shows(&mut app, DETAILS));

        app.insert_resource(Marker);
        sync_resources(&mut app);
        let row = resource_row(&mut app).unwrap();
        select_row(&mut app, list, row);
        assert_eq!(
            app.world().get::<SelectedTreeItem>(list).unwrap().0,
            Some(row)
        );
    }

    pub(crate) fn move_tab(app: &mut App, panel: &str, to_leaf: DockNodeId) {
        let (_, tab) = dock_tree(app).find_panel(panel).unwrap();
        edit_dock(
            app,
            DockEdit::MoveTab {
                tab,
                to_leaf,
                index: None,
            },
        );
    }

    fn move_to_edge(app: &mut App, panel: &str, to_node: DockNodeId, edge: DockEdge) {
        let (_, tab) = dock_tree(app).find_panel(panel).unwrap();
        edit_dock(app, DockEdit::MoveToEdge { tab, to_node, edge });
    }

    #[test]
    fn the_center_group_stays_and_shows_the_app_while_it_has_no_tabs() {
        let mut app = test_app();
        press(&mut app);
        let tree = dock_tree(&mut app);
        let center = tree
            .leaves()
            .find(|(_, leaf)| leaf.tabs().is_empty())
            .unwrap()
            .0;
        let (left, _) = tree.find_panel(ENTITIES).unwrap();
        let center_group = group(&mut app, center);
        let left_group = group(&mut app, left);
        let split = group(&mut app, tree.root());
        let pane_background = app
            .world()
            .get::<ThemeBackgroundColor>(left_group)
            .unwrap()
            .0
            .clone();
        assert_eq!(app.world().get::<Pickable>(split), Some(&Pickable::IGNORE));
        assert!(see_through(&mut app, center_group));
        assert!(!see_through(&mut app, left_group));

        move_tab(&mut app, DETAILS, center);
        assert!(!see_through(&mut app, center_group));
        assert_eq!(
            app.world()
                .get::<ThemeBackgroundColor>(center_group)
                .map(|background| &background.0),
            Some(&pane_background)
        );
        assert!(shows(&mut app, DETAILS));

        move_to_edge(&mut app, DETAILS, center, DockEdge::Bottom);
        let tree = dock_tree(&mut app);
        assert!(tree.leaf(center).is_some_and(|leaf| leaf.tabs().is_empty()));
        let column = tree.parent_of(center).unwrap();
        assert_ne!(column, tree.root());
        let column = group(&mut app, column);
        assert_eq!(app.world().get::<Pickable>(column), Some(&Pickable::IGNORE));
        assert_eq!(group(&mut app, center), center_group);
        assert!(see_through(&mut app, center_group));
        assert!(shows(&mut app, DETAILS));

        for panel in [ENTITIES, RESOURCES, DETAILS] {
            move_tab(&mut app, panel, center);
        }
        assert_eq!(dock_tree(&mut app).root(), center);
        assert_eq!(group(&mut app, center), center_group);
        let dock = single::<With<OverlayDock>>(&mut app);
        assert_eq!(
            app.world()
                .get::<ChildOf>(center_group)
                .map(ChildOf::parent),
            Some(dock)
        );
        assert!(!see_through(&mut app, center_group));
        assert!(shows(&mut app, DETAILS));

        move_to_edge(&mut app, DETAILS, center, DockEdge::Right);
        move_to_edge(&mut app, ENTITIES, center, DockEdge::Left);
        let (left, _) = dock_tree(&mut app).find_panel(ENTITIES).unwrap();
        move_tab(&mut app, RESOURCES, left);
        let tree = dock_tree(&mut app);
        assert_ne!(tree.root(), center);
        assert!(tree.leaf(center).is_some_and(|leaf| leaf.tabs().is_empty()));
        assert_eq!(group(&mut app, center), center_group);
        assert!(see_through(&mut app, center_group));
        assert!(!shows(&mut app, ENTITIES));
        assert!(shows(&mut app, RESOURCES));
        assert!(shows(&mut app, DETAILS));
    }

    #[test]
    fn inspector_keys_in_another_dock_are_left_alone() {
        let mut app = test_app();
        let mut tree = DockTree::new();
        let root = tree.root();
        tree.add_tab(root, ENTITIES).unwrap();
        app.world_mut().spawn((tree, Node::default()));
        press(&mut app);
        let world = app.world_mut();
        let contents: Vec<Entity> = world
            .query::<(Entity, &DockPanelContent)>()
            .iter(world)
            .filter(|(_, content)| world.get::<OverlayDock>(content.dock).is_none())
            .map(|(entity, _)| entity)
            .collect();
        assert_eq!(contents.len(), 1);
        assert!(world.get::<DockPanelTitle>(contents[0]).is_none());
        assert!(world.get::<Children>(contents[0]).is_none());
        single::<With<InspectorTreeView>>(&mut app);
    }

    #[test]
    fn selecting_a_resource_clears_the_entity_tree_highlight() {
        let mut app = test_app();
        let subject = app.world_mut().spawn(Name::new("Subject")).id();
        app.insert_resource(Marker);
        press(&mut app);
        app.world_mut().resource_mut::<InspectorSelection>().0 =
            Some(InspectableEntity::new(subject, InspectorSource::Local));
        app.update();
        let tree = single::<With<InspectorTreeView>>(&mut app);
        assert!(app
            .world()
            .get::<SelectedTreeItem>(tree)
            .unwrap()
            .0
            .is_some());

        activate(&mut app, RESOURCES);
        let list = single::<With<InspectorResourceList>>(&mut app);
        let row = resource_row(&mut app).unwrap();
        select_row(&mut app, list, row);
        assert_eq!(app.world().get::<SelectedTreeItem>(tree).unwrap().0, None);
        assert_eq!(
            app.world().get::<SelectedTreeItem>(list).unwrap().0,
            Some(row)
        );
    }

    #[derive(Resource)]
    struct Marker;

    pub(crate) fn single<F: bevy_ecs::query::QueryFilter>(app: &mut App) -> Entity {
        let world = app.world_mut();
        world.query_filtered::<Entity, F>().single(world).unwrap()
    }

    fn resource_row(app: &mut App) -> Option<Entity> {
        let world = app.world_mut();
        let id = world.component_id::<Marker>()?;
        let inspected = world.resource_entities().get(id)?;
        world
            .query::<(Entity, &InspectorResourceRow)>()
            .iter(world)
            .find_map(|(row, shown)| (shown.inspected == inspected).then_some(row))
    }

    fn sync_resources(app: &mut App) {
        app.world_mut()
            .resource_mut::<ResourceListSync>()
            .set_dirty();
        app.update();
    }

    fn select_row(app: &mut App, list: Entity, row: Entity) {
        app.world_mut().trigger(ValueChange {
            source: list,
            value: Some(row),
            is_final: true,
        });
        app.update();
    }

    #[test]
    fn a_selected_header_stays_highlighted_until_a_resource_is_selected() {
        let mut app = test_app();
        app.insert_resource(Marker);
        press(&mut app);
        let tree = single::<With<InspectorTreeView>>(&mut app);
        let header = single::<With<InspectorHeaderRow>>(&mut app);
        select_row(&mut app, tree, header);
        assert_eq!(app.world().resource::<InspectorSelection>().0, None);
        assert_eq!(
            app.world().get::<SelectedTreeItem>(tree).unwrap().0,
            Some(header)
        );
        app.world_mut().resource_mut::<EntityTreeSync>().set_dirty();
        app.update();
        assert_eq!(
            app.world().get::<SelectedTreeItem>(tree).unwrap().0,
            Some(header)
        );

        activate(&mut app, RESOURCES);
        let list = single::<With<InspectorResourceList>>(&mut app);
        let row = resource_row(&mut app).unwrap();
        select_row(&mut app, list, row);
        assert_eq!(app.world().get::<SelectedTreeItem>(tree).unwrap().0, None);
    }

    #[test]
    fn a_reinserted_resource_keeps_its_highlight() {
        let mut app = test_app();
        app.insert_resource(Marker);
        press(&mut app);
        activate(&mut app, RESOURCES);
        let list = single::<With<InspectorResourceList>>(&mut app);
        let row = resource_row(&mut app).unwrap();
        select_row(&mut app, list, row);

        app.world_mut().remove_resource::<Marker>();
        sync_resources(&mut app);
        assert!(resource_row(&mut app).is_none());

        app.insert_resource(Marker);
        sync_resources(&mut app);
        let respawned = resource_row(&mut app).unwrap();
        assert_ne!(respawned, row);
        assert_eq!(
            app.world().get::<SelectedTreeItem>(list).unwrap().0,
            Some(respawned)
        );
    }

    #[test]
    fn a_hidden_resource_tab_does_not_sync_and_catches_up_when_shown() {
        let mut app = test_app();
        press(&mut app);
        activate(&mut app, RESOURCES);
        activate(&mut app, ENTITIES);
        app.insert_resource(Marker);
        sync_resources(&mut app);
        assert!(resource_row(&mut app).is_none());

        activate(&mut app, RESOURCES);
        assert!(resource_row(&mut app).is_some());
    }

    #[test]
    fn keeps_the_apps_theme() {
        let mut app = test_app();
        let mut theme = create_dark_theme();
        theme.semantic_base.clear();
        app.insert_resource(UiTheme(theme));
        press(&mut app);
        assert!(app.world().resource::<UiTheme>().0.semantic_base.is_empty());
    }

    #[test]
    fn plugin_can_be_added_more_than_once() {
        let mut app = test_app();
        app.add_plugins(InspectorPlugin);
        app.update();
    }

    #[test]
    fn a_hidden_ancestor_hides_a_panel() {
        let mut world = World::new();
        let root = world.spawn(Visibility::Hidden).id();
        let panel = world.spawn((InspectorTreeView, ChildOf(root))).id();
        assert!(!world.run_system_once(entity_tree_visible).unwrap());

        world.entity_mut(root).insert(Visibility::Inherited);
        assert!(world.run_system_once(entity_tree_visible).unwrap());

        world.entity_mut(panel).insert(Visibility::Hidden);
        assert!(!world.run_system_once(entity_tree_visible).unwrap());
    }

    fn mode_button(app: &mut App, mode: InspectorMode) -> Entity {
        let world = app.world_mut();
        world
            .query::<(Entity, &ModeToggle)>()
            .iter(world)
            .find(|(_, toggle)| toggle.0 == mode)
            .unwrap()
            .0
    }

    #[test]
    fn the_toolbar_switches_and_shows_the_mode() {
        let mut app = test_app();
        press(&mut app);
        let edit = mode_button(&mut app, InspectorMode::Edit);
        let preview = mode_button(&mut app, InspectorMode::Preview);
        assert_eq!(
            app.world().get::<ButtonVariant>(edit),
            Some(&ButtonVariant::Primary)
        );
        assert_eq!(
            app.world().get::<ButtonVariant>(preview),
            Some(&ButtonVariant::Normal)
        );

        click(&mut app, preview);
        assert_eq!(
            *app.world().resource::<InspectorMode>(),
            InspectorMode::Preview
        );
        assert_eq!(
            app.world().get::<ButtonVariant>(preview),
            Some(&ButtonVariant::Primary)
        );

        *app.world_mut().resource_mut::<InspectorMode>() = InspectorMode::Edit;
        app.update();
        assert_eq!(
            app.world().get::<ButtonVariant>(edit),
            Some(&ButtonVariant::Primary)
        );
        assert_eq!(
            app.world().get::<ButtonVariant>(preview),
            Some(&ButtonVariant::Normal)
        );
    }

    #[derive(Component)]
    struct Extra;

    fn detail_sections(app: &mut App) -> usize {
        let world = app.world_mut();
        world
            .query::<&crate::details_panel::InspectorDetailsComponent>()
            .iter(world)
            .count()
    }

    #[test]
    fn the_tree_and_details_keep_syncing_while_time_is_paused() {
        use crate::time_controls::TimeControl;
        use bevy_time::{Time, TimeUpdateStrategy, Virtual};

        let mut app = test_app();
        app.insert_resource(TimeUpdateStrategy::ManualDuration(
            core::time::Duration::from_millis(100),
        ));
        let subject = app.world_mut().spawn(Name::new("Subject")).id();
        press(&mut app);
        let world = app.world_mut();
        let pause = world
            .query::<(Entity, &TimeControl)>()
            .iter(world)
            .find(|(_, control)| **control == TimeControl::Pause)
            .unwrap()
            .0;
        click(&mut app, pause);
        assert!(app.world().resource::<Time<Virtual>>().is_paused());
        app.world_mut().resource_mut::<InspectorSelection>().0 =
            Some(InspectableEntity::new(subject, InspectorSource::Local));
        app.update();
        let sections = detail_sections(&mut app);

        let late = app.world_mut().spawn(Name::new("Late")).id();
        app.world_mut().entity_mut(subject).insert(Extra);
        for _ in 0..3 {
            app.update();
        }
        assert_eq!(row_count(&mut app, late), 1);
        assert_eq!(detail_sections(&mut app), sections + 1);
    }

    #[test]
    fn picking_from_the_resources_tab_selects_and_shows_the_entity_tree() {
        use bevy_picking::{
            backend::{HitData, PointerHits},
            pointer::{Location, PointerAction, PointerButton, PointerId, PointerInput},
        };

        let mut app = test_app();
        press(&mut app);
        activate(&mut app, RESOURCES);
        assert!(!shows(&mut app, ENTITIES));
        let root = app.world_mut().spawn(Name::new("Root")).id();
        let subject = app
            .world_mut()
            .spawn((Name::new("Subject"), ChildOf(root)))
            .id();
        let camera = app.world_mut().spawn_empty().id();
        for action in [
            PointerAction::Press(PointerButton::Primary),
            PointerAction::Release(PointerButton::Primary),
        ] {
            app.world_mut().write_message(PointerHits::new(
                PointerId::Mouse,
                alloc::vec![(subject, HitData::new(camera, 1.0, None, None))],
                0.0,
            ));
            app.world_mut().write_message(PointerInput::new(
                PointerId::Mouse,
                Location {
                    target: bevy_camera::NormalizedRenderTarget::None {
                        width: 1,
                        height: 1,
                    },
                    position: bevy_math::Vec2::ZERO,
                },
                action,
            ));
            app.update();
        }
        assert_eq!(
            app.world().resource::<InspectorSelection>().0,
            Some(InspectableEntity::new(subject, InspectorSource::Local))
        );
        assert!(shows(&mut app, ENTITIES));
        assert!(!shows(&mut app, RESOURCES));
        app.update();
        let tree = single::<With<InspectorTreeView>>(&mut app);
        let row = app
            .world()
            .resource::<crate::entity_tree::TreeRowIndex>()
            .row(subject, InspectorSource::Local);
        assert!(row.is_some());
        assert_eq!(app.world().get::<SelectedTreeItem>(tree).unwrap().0, row);
    }

    #[derive(Component, Default, Clone)]
    struct AppPanel;

    fn app_panel() -> impl Scene {
        bsn! { AppPanel }
    }

    #[derive(Component, Default, Clone)]
    struct OtherPanel;

    fn register(app: &mut App, key: &str, title: &str, placement: InspectorPanelPlacement) {
        app.register_inspector_panel(key, InspectorPanel::new(title, placement, app_panel));
    }

    pub(crate) fn group_tabs(app: &mut App, panel: &str) -> (Vec<String>, Option<String>) {
        let tree = dock_tree(app);
        let (leaf, _) = tree.find_panel(panel).unwrap();
        let leaf = tree.leaf(leaf).unwrap();
        (
            leaf.tabs()
                .iter()
                .map(|tab| tab.panel.as_str().into())
                .collect(),
            leaf.active_tab().map(|tab| tab.panel.as_str().into()),
        )
    }

    pub(crate) fn panel_content(app: &mut App, panel: &str) -> Entity {
        let world = app.world_mut();
        world
            .query::<(Entity, &DockPanelContent)>()
            .iter(world)
            .find(|(_, content)| content.panel.as_str() == panel)
            .unwrap()
            .0
    }

    pub(crate) fn title(app: &mut App, panel: &str) -> String {
        let content = panel_content(app, panel);
        app.world()
            .get::<DockPanelTitle>(content)
            .unwrap()
            .0
            .clone()
    }

    pub(crate) fn center(tree: &DockTree) -> DockNodeId {
        tree.leaves()
            .find(|(_, leaf)| leaf.is_persistent())
            .unwrap()
            .0
    }

    #[test]
    fn a_registered_panel_is_a_tab_in_its_group_with_its_title_and_content() {
        let mut app = test_app();
        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::edge(DockEdge::Right),
        );
        press(&mut app);
        let (tabs, active) = group_tabs(&mut app, DETAILS);
        assert_eq!(tabs, [DETAILS, "app.stats"]);
        assert_eq!(active.as_deref(), Some(DETAILS));
        assert_eq!(title(&mut app, "app.stats"), "Stats");

        let content = panel_content(&mut app, "app.stats");
        let body = single::<With<AppPanel>>(&mut app);
        assert_eq!(
            app.world().get::<ChildOf>(body).map(ChildOf::parent),
            Some(content)
        );
        assert_eq!(app.world().get::<Node>(body).unwrap().flex_grow, 1.0);
        let overlay = overlays(&mut app)[0];
        let under_overlay = app
            .world_mut()
            .run_system_once(move |parents: Query<&ChildOf>| {
                parents.iter_ancestors(body).any(|entity| entity == overlay)
            })
            .unwrap();
        assert!(under_overlay);
    }

    pub(crate) fn assert_sides_and_middle(
        tree: &DockTree,
        left: &str,
        right: &str,
        middle: &[Option<&str>],
    ) {
        let center = center(tree);
        let group = |key: Option<&str>| key.map_or(center, |key| tree.find_panel(key).unwrap().0);
        let column = tree.parent_of(center).unwrap();
        let root = tree.node(tree.root()).unwrap().as_split().unwrap();
        assert_eq!(root.orientation(), DockEdge::Left.orientation());
        let nodes: Vec<DockNodeId> = root.children().iter().map(|child| child.node).collect();
        assert_eq!(nodes, [group(Some(left)), column, group(Some(right))]);
        let column = tree.node(column).unwrap().as_split().unwrap();
        assert_eq!(column.orientation(), DockEdge::Bottom.orientation());
        let nodes: Vec<DockNodeId> = column.children().iter().map(|child| child.node).collect();
        let wanted: Vec<DockNodeId> = middle.iter().map(|key| group(*key)).collect();
        assert_eq!(nodes, wanted);
    }

    #[test]
    fn panels_at_the_bottom_edge_share_one_group_below_the_app_between_the_sides() {
        let mut app = test_app();
        for (key, title) in [("app.log", "Log"), ("app.console", "Console")] {
            register(
                &mut app,
                key,
                title,
                InspectorPanelPlacement::edge(DockEdge::Bottom),
            );
        }
        press(&mut app);
        let (tabs, active) = group_tabs(&mut app, "app.log");
        assert_eq!(tabs, ["app.log", "app.console"]);
        assert_eq!(active.as_deref(), Some("app.log"));

        let tree = dock_tree(&mut app);
        assert_sides_and_middle(&tree, ENTITIES, DETAILS, &[None, Some("app.log")]);
        let column = tree.node(tree.parent_of(center(&tree)).unwrap()).unwrap();
        let column = column.as_split().unwrap();
        let ratio = column.children()[0].size / column.children()[1].size;
        assert!((ratio - 3.0).abs() < 1e-4);
        assert_eq!(tree.leaves().count(), 4);
        assert_eq!(title(&mut app, "app.console"), "Console");
    }

    #[test]
    fn a_panel_within_another_is_the_last_tab_of_its_group_and_not_active() {
        let mut app = test_app();
        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::within(DETAILS),
        );
        register(
            &mut app,
            "app.systems",
            "Systems",
            InspectorPanelPlacement::within(ENTITIES),
        );
        press(&mut app);
        let (tabs, active) = group_tabs(&mut app, DETAILS);
        assert_eq!(tabs, [DETAILS, "app.stats"]);
        assert_eq!(active.as_deref(), Some(DETAILS));
        let (tabs, active) = group_tabs(&mut app, ENTITIES);
        assert_eq!(tabs, [ENTITIES, RESOURCES, "app.systems"]);
        assert_eq!(active.as_deref(), Some(ENTITIES));
        assert_eq!(dock_tree(&mut app).leaves().count(), 3);
    }

    fn center_share(tree: &DockTree) -> f32 {
        let center = center(tree);
        let split = tree.node(tree.parent_of(center).unwrap()).unwrap();
        let children = split.as_split().unwrap().children();
        let total: f32 = children.iter().map(|child| child.size).sum();
        children
            .iter()
            .find(|child| child.node == center)
            .unwrap()
            .size
            / total
    }

    #[test]
    fn a_panel_beside_another_splits_its_group_and_leaves_the_app_its_share() {
        let mut app = test_app();
        press(&mut app);
        let default_share = center_share(&dock_tree(&mut app));

        let mut app = test_app();
        register(
            &mut app,
            "app.log",
            "Log",
            InspectorPanelPlacement::beside(DETAILS, DockEdge::Bottom),
        );
        register(
            &mut app,
            "app.outline",
            "Outline",
            InspectorPanelPlacement::beside(ENTITIES, DockEdge::Left),
        );
        press(&mut app);
        let tree = dock_tree(&mut app);
        assert!((center_share(&tree) - default_share).abs() < 1e-4);

        let (details, _) = tree.find_panel(DETAILS).unwrap();
        let (log, _) = tree.find_panel("app.log").unwrap();
        let column = tree.parent_of(details).unwrap();
        assert_eq!(tree.parent_of(log), Some(column));
        assert_eq!(tree.parent_of(column), Some(tree.root()));
        let column = tree.node(column).unwrap().as_split().unwrap();
        assert_eq!(column.orientation(), DockEdge::Bottom.orientation());
        let nodes: Vec<DockNodeId> = column.children().iter().map(|child| child.node).collect();
        assert_eq!(nodes, [details, log]);

        let (entities, _) = tree.find_panel(ENTITIES).unwrap();
        let (outline, _) = tree.find_panel("app.outline").unwrap();
        let root = tree.node(tree.root()).unwrap().as_split().unwrap();
        let nodes: Vec<DockNodeId> = root.children().iter().map(|child| child.node).collect();
        assert_eq!(nodes[..3], [outline, entities, center(&tree)]);
        assert_eq!(
            group_tabs(&mut app, "app.log").1.as_deref(),
            Some("app.log")
        );
    }

    #[test]
    fn a_panel_placed_relative_to_a_key_not_in_the_dock_goes_to_the_dock_edge() {
        let mut app = test_app();
        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::beside("app.missing", DockEdge::Right),
        );
        register(
            &mut app,
            "app.log",
            "Log",
            InspectorPanelPlacement::within("app.missing"),
        );
        register(
            &mut app,
            "app.console",
            "Console",
            InspectorPanelPlacement::edge(DockEdge::Bottom),
        );
        press(&mut app);
        let (tabs, _) = group_tabs(&mut app, DETAILS);
        assert_eq!(tabs, [DETAILS, "app.stats"]);
        let (tabs, active) = group_tabs(&mut app, "app.log");
        assert_eq!(tabs, ["app.log", "app.console"]);
        assert_eq!(active.as_deref(), Some("app.log"));
        assert_sides_and_middle(
            &dock_tree(&mut app),
            ENTITIES,
            DETAILS,
            &[None, Some("app.log")],
        );
    }

    fn bottom_strip(tree: &DockTree, panel: &str) -> bool {
        let (group, _) = tree.find_panel(panel).unwrap();
        let Some(column) = tree.parent_of(center(tree)) else {
            return false;
        };
        let split = tree.node(column).unwrap().as_split().unwrap();
        let root = tree.node(tree.root()).unwrap().as_split().unwrap();
        tree.parent_of(group) == Some(column)
            && split.orientation() == DockEdge::Bottom.orientation()
            && split.children().last().map(|child| child.node) == Some(group)
            && tree.parent_of(column) == Some(tree.root())
            && root.orientation() == DockEdge::Left.orientation()
    }

    #[test]
    fn panels_registered_before_the_dock_is_built_can_refer_to_later_ones() {
        let mut app = test_app();
        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::within("app.trace"),
        );
        register(
            &mut app,
            "app.trace",
            "Trace",
            InspectorPanelPlacement::beside("app.log", DockEdge::Right),
        );
        register(
            &mut app,
            "app.log",
            "Log",
            InspectorPanelPlacement::edge(DockEdge::Bottom),
        );
        press(&mut app);
        let (tabs, active) = group_tabs(&mut app, "app.trace");
        assert_eq!(tabs, ["app.trace", "app.stats"]);
        assert_eq!(active.as_deref(), Some("app.trace"));
        let tree = dock_tree(&mut app);
        let (log, _) = tree.find_panel("app.log").unwrap();
        let (trace, _) = tree.find_panel("app.trace").unwrap();
        let strip = tree.parent_of(log).unwrap();
        assert_eq!(tree.parent_of(trace), Some(strip));
        assert_eq!(tree.parent_of(strip), tree.parent_of(center(&tree)));
    }

    #[test]
    fn a_panel_placed_relative_to_itself_goes_to_the_dock_edge() {
        let mut app = test_app();
        register(
            &mut app,
            "app.loop",
            "Loop",
            InspectorPanelPlacement::within("app.loop"),
        );
        press(&mut app);
        assert_eq!(group_tabs(&mut app, "app.loop").0, ["app.loop"]);
        assert!(bottom_strip(&dock_tree(&mut app), "app.loop"));
    }

    #[test]
    fn in_a_cycle_the_first_panel_registered_falls_back_and_the_others_follow_it() {
        let mut app = test_app();
        register(
            &mut app,
            "app.a",
            "A",
            InspectorPanelPlacement::within("app.b"),
        );
        register(
            &mut app,
            "app.b",
            "B",
            InspectorPanelPlacement::within("app.a"),
        );
        press(&mut app);
        let (tabs, active) = group_tabs(&mut app, "app.a");
        assert_eq!(tabs, ["app.a", "app.b"]);
        assert_eq!(active.as_deref(), Some("app.a"));
        assert!(bottom_strip(&dock_tree(&mut app), "app.a"));
    }

    #[test]
    fn a_panel_at_the_top_edge_gets_a_group_above_the_app_between_the_sides() {
        let mut app = test_app();
        register(
            &mut app,
            "app.toolbar",
            "Toolbar",
            InspectorPanelPlacement::edge(DockEdge::Top),
        );
        press(&mut app);
        let tree = dock_tree(&mut app);
        assert_sides_and_middle(&tree, ENTITIES, DETAILS, &[Some("app.toolbar"), None]);
        let column = tree.node(tree.parent_of(center(&tree)).unwrap()).unwrap();
        let column = column.as_split().unwrap();
        let ratio = column.children()[1].size / column.children()[0].size;
        assert!((ratio - 3.0).abs() < 1e-4);
    }

    #[test]
    fn a_panel_whose_reference_is_registered_in_a_later_frame_stays_at_the_dock_edge() {
        let mut app = test_app();
        press(&mut app);
        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::within("app.log"),
        );
        app.update();
        register(
            &mut app,
            "app.log",
            "Log",
            InspectorPanelPlacement::edge(DockEdge::Left),
        );
        app.update();
        assert_eq!(group_tabs(&mut app, "app.stats").0, ["app.stats"]);
        assert!(bottom_strip(&dock_tree(&mut app), "app.stats"));
        let (tabs, _) = group_tabs(&mut app, ENTITIES);
        assert_eq!(tabs, [ENTITIES, RESOURCES, "app.log"]);
    }

    #[test]
    fn a_panel_that_fell_back_to_an_edge_keeps_that_edge_group_after_its_reference_appears() {
        let mut app = test_app();
        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::within("app.log"),
        );
        press(&mut app);
        register(
            &mut app,
            "app.log",
            "Log",
            InspectorPanelPlacement::edge(DockEdge::Right),
        );
        app.update();
        register(
            &mut app,
            "app.console",
            "Console",
            InspectorPanelPlacement::edge(DockEdge::Bottom),
        );
        app.update();
        assert_eq!(group_tabs(&mut app, DETAILS).0, [DETAILS, "app.log"]);
        assert_eq!(
            group_tabs(&mut app, "app.stats").0,
            ["app.stats", "app.console"]
        );
        assert_eq!(dock_tree(&mut app).leaves().count(), 4);
    }

    #[test]
    fn a_panel_beside_the_app_splits_the_app_view_with_the_share_of_an_edge_group() {
        let mut app = test_app();
        register(
            &mut app,
            "app.log",
            "Log",
            InspectorPanelPlacement::beside(InspectorPanels::APP, DockEdge::Bottom),
        );
        press(&mut app);
        let tree = dock_tree(&mut app);
        let center = center(&tree);
        let (log, _) = tree.find_panel("app.log").unwrap();
        let column = tree.parent_of(center).unwrap();
        assert_eq!(tree.parent_of(column), Some(tree.root()));
        let column = tree.node(column).unwrap().as_split().unwrap();
        assert_eq!(column.orientation(), DockEdge::Bottom.orientation());
        let nodes: Vec<DockNodeId> = column.children().iter().map(|child| child.node).collect();
        assert_eq!(nodes, [center, log]);
        let ratio = column.children()[0].size / column.children()[1].size;
        assert!((ratio - 3.0).abs() < 1e-4);
        let root = tree.node(tree.root()).unwrap().as_split().unwrap();
        assert_eq!(root.children().len(), 3);
        assert!(tree.leaf(center).unwrap().tabs().is_empty());
    }

    #[test]
    fn a_panel_within_the_app_goes_to_the_bottom_edge() {
        let mut app = test_app();
        register(
            &mut app,
            "app.log",
            "Log",
            InspectorPanelPlacement::within(InspectorPanels::APP),
        );
        press(&mut app);
        let tree = dock_tree(&mut app);
        assert!(tree.leaf(center(&tree)).unwrap().tabs().is_empty());
        assert!(bottom_strip(&tree, "app.log"));
    }

    fn log_at_bottom(app: &mut App) {
        register(
            app,
            "app.log",
            "Log",
            InspectorPanelPlacement::edge(DockEdge::Bottom),
        );
    }

    fn move_to(app: &mut App, key: &str, edge: DockEdge) {
        app.world_mut()
            .run_editor_action_by_id_with(MovePanel::ID, MovePanel::args(key, edge))
            .unwrap();
        app.update();
    }

    #[test]
    fn a_bottom_panel_registered_before_the_side_panels_stays_between_them() {
        let mut app = test_app_with(log_at_bottom);
        press(&mut app);
        let tree = dock_tree(&mut app);
        assert_sides_and_middle(&tree, ENTITIES, DETAILS, &[None, Some("app.log")]);
        let column = tree.node(tree.parent_of(center(&tree)).unwrap()).unwrap();
        let column = column.as_split().unwrap();
        let ratio = column.children()[0].size / column.children()[1].size;
        assert!((ratio - 3.0).abs() < 1e-4);
    }

    #[test]
    fn a_right_panel_registered_late_beside_a_bottom_group_spans_the_full_height() {
        let mut app = test_app();
        log_at_bottom(&mut app);
        press(&mut app);
        close_panel(&mut app, DETAILS);
        register(
            &mut app,
            "app.side",
            "Side",
            InspectorPanelPlacement::edge(DockEdge::Right),
        );
        app.update();
        assert_sides_and_middle(
            &dock_tree(&mut app),
            ENTITIES,
            "app.side",
            &[None, Some("app.log")],
        );
    }

    #[test]
    fn moving_panels_to_an_edge_keeps_the_side_panes_full_height() {
        let mut app = test_app();
        press(&mut app);
        move_to(&mut app, RESOURCES, DockEdge::Bottom);
        assert_sides_and_middle(
            &dock_tree(&mut app),
            ENTITIES,
            DETAILS,
            &[None, Some(RESOURCES)],
        );

        log_at_bottom(&mut app);
        app.update();
        assert_eq!(group_tabs(&mut app, RESOURCES).0, [RESOURCES, "app.log"]);

        close_panel(&mut app, DETAILS);
        move_to(&mut app, RESOURCES, DockEdge::Right);
        assert_sides_and_middle(
            &dock_tree(&mut app),
            ENTITIES,
            RESOURCES,
            &[None, Some("app.log")],
        );

        open_panel(&mut app, DETAILS);
        assert_eq!(group_tabs(&mut app, RESOURCES).0, [RESOURCES, DETAILS]);
        move_to(&mut app, "app.log", DockEdge::Left);
        assert_eq!(group_tabs(&mut app, ENTITIES).0, [ENTITIES, "app.log"]);
        move_to(&mut app, "app.log", DockEdge::Bottom);
        assert_sides_and_middle(
            &dock_tree(&mut app),
            ENTITIES,
            RESOURCES,
            &[None, Some("app.log")],
        );
    }

    #[test]
    fn reopening_a_closed_side_panel_beside_a_bottom_group_spans_the_full_height() {
        let mut app = test_app();
        log_at_bottom(&mut app);
        press(&mut app);
        close_panel(&mut app, DETAILS);
        open_panel(&mut app, DETAILS);
        assert_sides_and_middle(
            &dock_tree(&mut app),
            ENTITIES,
            DETAILS,
            &[None, Some("app.log")],
        );

        close_panel(&mut app, ENTITIES);
        close_panel(&mut app, RESOURCES);
        open_panel(&mut app, ENTITIES);
        assert_sides_and_middle(
            &dock_tree(&mut app),
            ENTITIES,
            DETAILS,
            &[None, Some("app.log")],
        );
    }

    #[test]
    fn reset_layout_puts_the_bottom_group_back_between_the_side_panes() {
        let mut app = test_app();
        log_at_bottom(&mut app);
        press(&mut app);
        move_to(&mut app, DETAILS, DockEdge::Bottom);
        move_to(&mut app, ENTITIES, DockEdge::Right);
        app.world_mut().run_editor_action::<ResetLayout>().unwrap();
        app.update();
        assert_sides_and_middle(
            &dock_tree(&mut app),
            ENTITIES,
            DETAILS,
            &[None, Some("app.log")],
        );
        assert_eq!(group_tabs(&mut app, ENTITIES).0, [ENTITIES, RESOURCES]);
    }

    #[test]
    fn a_panel_beside_the_app_sits_between_the_app_and_the_bottom_group() {
        let mut app = test_app();
        log_at_bottom(&mut app);
        register(
            &mut app,
            "app.spin",
            "Spin",
            InspectorPanelPlacement::beside(InspectorPanels::APP, DockEdge::Bottom),
        );
        press(&mut app);
        assert_sides_and_middle(
            &dock_tree(&mut app),
            ENTITIES,
            DETAILS,
            &[None, Some("app.spin"), Some("app.log")],
        );
    }

    fn left_group_tabs_and_groups(app: &mut App) -> (Vec<String>, usize) {
        let tree = dock_tree(app);
        let (left, _) = tree.find_panel(RESOURCES).unwrap();
        let root = tree.node(tree.root()).unwrap().as_split().unwrap();
        assert_eq!(root.children().first().map(|child| child.node), Some(left));
        (group_tabs(app, RESOURCES).0, root.children().len())
    }

    #[test]
    fn closing_and_reopening_entities_puts_it_back_in_the_left_group() {
        let mut app = test_app();
        press(&mut app);
        close_panel(&mut app, ENTITIES);
        open_panel(&mut app, ENTITIES);
        let (tabs, columns) = left_group_tabs_and_groups(&mut app);
        assert_eq!(tabs, [RESOURCES, ENTITIES]);
        assert_eq!(columns, 3);
        assert_eq!(dock_tree(&mut app).leaves().count(), 3);
    }

    #[test]
    fn a_panel_within_a_closed_panel_goes_to_the_edge_of_that_panel() {
        let mut app = test_app();
        press(&mut app);
        close_panel(&mut app, ENTITIES);
        close_panel(&mut app, RESOURCES);
        open_panel(&mut app, RESOURCES);
        let (tabs, columns) = left_group_tabs_and_groups(&mut app);
        assert_eq!(tabs, [RESOURCES]);
        assert_eq!(columns, 3);

        open_panel(&mut app, ENTITIES);
        let (tabs, columns) = left_group_tabs_and_groups(&mut app);
        assert_eq!(tabs, [RESOURCES, ENTITIES]);
        assert_eq!(columns, 3);
    }

    #[test]
    fn a_dock_built_while_entities_is_closed_keeps_resources_on_the_left() {
        let mut app = test_app();
        app.update();
        app.world_mut().trigger(CloseInspectorPanel::new(ENTITIES));
        press(&mut app);
        let (tabs, columns) = left_group_tabs_and_groups(&mut app);
        assert_eq!(tabs, [RESOURCES]);
        assert_eq!(columns, 3);
    }

    #[test]
    fn the_app_key_cannot_be_registered() {
        let mut app = test_app();
        register(
            &mut app,
            InspectorPanels::APP,
            "App",
            InspectorPanelPlacement::edge(DockEdge::Left),
        );
        assert!(app
            .world()
            .resource::<InspectorPanels>()
            .get(InspectorPanels::APP)
            .is_none());
        press(&mut app);
        let tree = dock_tree(&mut app);
        assert!(tree.find_panel(InspectorPanels::APP).is_none());
        assert!(tree.leaf(center(&tree)).unwrap().tabs().is_empty());
    }

    #[test]
    fn a_key_with_no_registration_gets_an_empty_panel_titled_with_the_key() {
        let mut app = test_app();
        press(&mut app);
        let dock = single::<With<OverlayDock>>(&mut app);
        let mut tree = app.world_mut().get_mut::<DockTree>(dock).unwrap();
        let center = center(&tree);
        tree.add_tab(center, "other.build.panel").unwrap();
        app.update();
        assert_eq!(title(&mut app, "other.build.panel"), "other.build.panel");
        let content = panel_content(&mut app, "other.build.panel");
        assert!(app.world().get::<Children>(content).is_none());
    }

    #[test]
    fn panels_join_their_group_in_the_order_they_are_registered() {
        let mut app = test_app_with(|app| {
            register(
                app,
                "app.early",
                "Early",
                InspectorPanelPlacement::edge(DockEdge::Left),
            );
        });
        register(
            &mut app,
            "app.late",
            "Late",
            InspectorPanelPlacement::edge(DockEdge::Left),
        );
        press(&mut app);
        let (tabs, active) = group_tabs(&mut app, ENTITIES);
        assert_eq!(tabs, ["app.early", ENTITIES, RESOURCES, "app.late"]);
        assert_eq!(active.as_deref(), Some("app.early"));
        assert_eq!(title(&mut app, "app.early"), "Early");
        assert_eq!(title(&mut app, "app.late"), "Late");
    }

    #[test]
    fn panels_registered_while_the_overlay_is_open_are_placed_together() {
        let mut app = test_app();
        press(&mut app);
        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::edge(DockEdge::Right),
        );
        register(
            &mut app,
            "app.trace",
            "Trace",
            InspectorPanelPlacement::beside("app.log", DockEdge::Right),
        );
        register(
            &mut app,
            "app.log",
            "Log",
            InspectorPanelPlacement::edge(DockEdge::Bottom),
        );
        app.update();
        let (tabs, active) = group_tabs(&mut app, DETAILS);
        assert_eq!(tabs, [DETAILS, "app.stats"]);
        assert_eq!(active.as_deref(), Some(DETAILS));
        assert!(shows(&mut app, DETAILS));
        assert_eq!(title(&mut app, "app.stats"), "Stats");

        let tree = dock_tree(&mut app);
        let (log, _) = tree.find_panel("app.log").unwrap();
        let (trace, _) = tree.find_panel("app.trace").unwrap();
        let strip = tree.parent_of(log).unwrap();
        assert_eq!(tree.parent_of(trace), Some(strip));
        assert_eq!(tree.parent_of(strip), tree.parent_of(center(&tree)));
        assert_eq!(title(&mut app, "app.trace"), "Trace");
    }

    #[test]
    fn a_key_registered_after_its_tab_was_built_gets_its_title_and_content() {
        let mut app = test_app();
        press(&mut app);
        let dock = single::<With<OverlayDock>>(&mut app);
        let mut tree = app.world_mut().get_mut::<DockTree>(dock).unwrap();
        let center = center(&tree);
        tree.add_tab(center, "app.stats").unwrap();
        app.update();
        assert_eq!(title(&mut app, "app.stats"), "app.stats");

        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::edge(DockEdge::Right),
        );
        app.update();
        assert_eq!(title(&mut app, "app.stats"), "Stats");
        let content = panel_content(&mut app, "app.stats");
        let body = single::<With<AppPanel>>(&mut app);
        assert_eq!(
            app.world().get::<ChildOf>(body).map(ChildOf::parent),
            Some(content)
        );
        let (tabs, _) = group_tabs(&mut app, "app.stats");
        assert_eq!(tabs, ["app.stats"]);
    }

    #[test]
    fn registering_a_key_again_rebuilds_only_its_open_tab() {
        let mut app = test_app();
        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::edge(DockEdge::Right),
        );
        press(&mut app);
        let tree_view = single::<With<InspectorTreeView>>(&mut app);
        let content = panel_content(&mut app, "app.stats");

        app.register_inspector_panel(
            "app.stats",
            InspectorPanel::new(
                "Totals",
                InspectorPanelPlacement::edge(DockEdge::Left),
                || {
                    bsn! { OtherPanel }
                },
            ),
        );
        app.update();
        assert_eq!(title(&mut app, "app.stats"), "Totals");
        let world = app.world_mut();
        assert_eq!(world.query::<&AppPanel>().iter(world).count(), 0);
        let body = single::<With<OtherPanel>>(&mut app);
        assert_eq!(
            app.world().get::<ChildOf>(body).map(ChildOf::parent),
            Some(content)
        );
        assert_eq!(single::<With<InspectorTreeView>>(&mut app), tree_view);
        let (tabs, _) = group_tabs(&mut app, DETAILS);
        assert_eq!(tabs, [DETAILS, "app.stats"]);
    }

    pub(crate) fn open_panel(app: &mut App, key: &str) {
        app.world_mut().trigger(OpenInspectorPanel::new(key));
        app.update();
    }

    pub(crate) fn close_panel(app: &mut App, key: &str) {
        app.world_mut().trigger(CloseInspectorPanel::new(key));
        app.update();
    }

    pub(crate) fn is_open(app: &mut App, key: &str) -> bool {
        app.world().resource::<InspectorPanels>().is_open(key)
    }

    #[derive(Debug, PartialEq)]
    struct MenuEntry {
        key: String,
        title: String,
        checked: bool,
    }

    fn menu_entries(app: &mut App) -> Vec<MenuEntry> {
        let menu = single::<With<PanelMenu>>(app);
        app.world_mut()
            .run_system_once(
                move |children: Query<&Children>,
                      items: Query<(
                    &PanelMenuItem,
                    Has<Checked>,
                    Has<Checkable>,
                    Has<MenuItemCheckbox>,
                    &AccessibilityNode,
                )>,
                      texts: Query<&bevy_ui::widget::Text>| {
                    children
                        .get(menu)
                        .unwrap()
                        .iter()
                        .filter(|item| items.contains(*item))
                        .map(|item| {
                            let (PanelMenuItem(key), checked, checkable, check_item, node) =
                                items.get(item).unwrap();
                            assert!(checkable && check_item);
                            assert_eq!(node.role(), Role::MenuItemCheckBox);
                            let mut title = None;
                            for entity in children.iter_descendants(item) {
                                if let Ok(text) = texts.get(entity) {
                                    title = Some(text.0.clone());
                                }
                            }
                            MenuEntry {
                                key: key.clone(),
                                title: title.unwrap(),
                                checked,
                            }
                        })
                        .collect::<Vec<_>>()
                },
            )
            .unwrap()
    }

    /// Whether the icon slot of the menu entry `item` takes space, and the icon it shows.
    pub(crate) fn entry_icon(world: &World, item: Entity) -> (bool, Option<String>) {
        let mut pending = alloc::vec![item];
        while let Some(entity) = pending.pop() {
            if world.get::<PanelMenuIcon>(entity).is_some() {
                let shown = world.get::<Node>(entity).unwrap().display != Display::None;
                let image = world
                    .get::<bevy_ui::widget::ImageNode>(entity)
                    .and_then(|image| image.image.path())
                    .map(ToString::to_string);
                return (shown, image);
            }
            pending.extend(world.get::<Children>(entity).into_iter().flatten());
        }
        panic!("menu entry {item} has no icon slot");
    }

    #[test]
    fn panel_menu_entries_show_their_panel_icon_with_titles_aligned() {
        let mut app = test_app_with(|app| {
            app.register_inspector_panel(
                "app.plain",
                InspectorPanel::new(
                    "Plain",
                    InspectorPanelPlacement::edge(DockEdge::Left),
                    app_panel,
                ),
            );
        });
        press(&mut app);
        let icon_of = |app: &mut App, key: &str| {
            let item = menu_item(app, key);
            entry_icon(app.world(), item)
        };
        assert_eq!(
            icon_of(&mut app, ENTITIES),
            (true, Some(crate::icons::ENTITIES_PANEL.into()))
        );
        assert_eq!(
            icon_of(&mut app, RESOURCES),
            (true, Some(crate::icons::RESOURCES_PANEL.into()))
        );
        assert_eq!(
            icon_of(&mut app, DETAILS),
            (true, Some(crate::icons::DETAILS_PANEL.into()))
        );
        assert_eq!(icon_of(&mut app, "app.plain"), (true, None));
    }

    #[test]
    fn a_panel_menu_without_icons_leaves_no_icon_space() {
        let mut app = bare_test_app();
        app.register_inspector_panel(
            "app.plain",
            InspectorPanel::new(
                "Plain",
                InspectorPanelPlacement::edge(DockEdge::Left),
                app_panel,
            ),
        );
        press(&mut app);
        let item = menu_item(&mut app, "app.plain");
        assert_eq!(entry_icon(app.world(), item), (false, None));
    }

    fn entry(key: &str, title: &str, checked: bool) -> MenuEntry {
        MenuEntry {
            key: key.into(),
            title: title.into(),
            checked,
        }
    }

    fn menu_item(app: &mut App, key: &str) -> Entity {
        let world = app.world_mut();
        world
            .query::<(Entity, &PanelMenuItem)>()
            .iter(world)
            .find(|(_, item)| item.0 == key)
            .unwrap()
            .0
    }

    fn menu_items(app: &mut App) -> Vec<Entity> {
        let menu = single::<With<PanelMenu>>(app);
        app.world().get::<Children>(menu).unwrap().to_vec()
    }

    fn menu_is_open(app: &mut App) -> bool {
        popup_is_open::<PanelMenu>(app)
    }

    pub(crate) fn popup_is_open<M: Component>(app: &mut App) -> bool {
        let menu = single::<With<M>>(app);
        app.world().get::<Visibility>(menu) == Some(&Visibility::Visible)
            && app.world().get::<MenuFocusState>(menu) == Some(&MenuFocusState::Open)
    }

    fn open_menu(app: &mut App) {
        open_popup::<PanelMenu>(app);
    }

    pub(crate) fn open_popup<M: Component>(app: &mut App) {
        let popup = single::<With<M>>(app);
        let menu = app.world().get::<ChildOf>(popup).unwrap().parent();
        let button = app
            .world()
            .get::<Children>(menu)
            .unwrap()
            .iter()
            .find(|&child| app.world().get::<FeathersMenuButton>(child).is_some())
            .unwrap();
        app.world_mut().trigger(MenuEvent {
            source: button,
            action: MenuAction::Open(NavAction::First),
        });
        app.update();
        assert!(popup_is_open::<M>(app));
    }

    fn choose(app: &mut App, key: &str) {
        let item = menu_item(app, key);
        choose_item(app, item);
    }

    pub(crate) fn choose_item(app: &mut App, item: Entity) {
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

    #[test]
    fn a_closed_panel_loses_its_tab_and_stays_closed_when_another_panel_is_registered() {
        let mut app = test_app();
        press(&mut app);
        close_panel(&mut app, RESOURCES);
        assert!(dock_tree(&mut app).find_panel(RESOURCES).is_none());
        assert!(!is_open(&mut app, RESOURCES));
        let world = app.world_mut();
        assert_eq!(
            world.query::<&InspectorResourceList>().iter(world).count(),
            0
        );

        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::edge(DockEdge::Left),
        );
        app.update();
        let (tabs, _) = group_tabs(&mut app, ENTITIES);
        assert_eq!(tabs, [ENTITIES, "app.stats"]);
        assert!(!is_open(&mut app, RESOURCES));

        app.register_inspector_panel(
            RESOURCES,
            InspectorPanel::new(
                "Resources",
                InspectorPanelPlacement::edge(DockEdge::Left),
                app_panel,
            ),
        );
        app.update();
        assert!(!is_open(&mut app, RESOURCES));
        assert!(dock_tree(&mut app).find_panel(RESOURCES).is_none());
    }

    #[test]
    fn panels_closed_or_opened_before_the_overlay_is_first_shown_shape_its_dock() {
        let mut app = test_app();
        app.update();
        app.world_mut().trigger(CloseInspectorPanel::new(RESOURCES));
        app.world_mut().trigger(CloseInspectorPanel::new(DETAILS));
        app.world_mut().trigger(OpenInspectorPanel::new(DETAILS));
        assert!(!is_open(&mut app, RESOURCES));
        assert!(is_open(&mut app, DETAILS));
        assert!(is_open(&mut app, ENTITIES));
        assert!(!is_open(&mut app, "app.unknown"));

        press(&mut app);
        let tree = dock_tree(&mut app);
        assert!(tree.find_panel(RESOURCES).is_none());
        let (tabs, _) = group_tabs(&mut app, ENTITIES);
        assert_eq!(tabs, [ENTITIES]);
        let (tabs, _) = group_tabs(&mut app, DETAILS);
        assert_eq!(tabs, [DETAILS]);
        assert_eq!(tree.leaves().count(), 3);

        press(&mut app);
        open_panel(&mut app, RESOURCES);
        assert!(is_open(&mut app, RESOURCES));
        let (tabs, active) = group_tabs(&mut app, ENTITIES);
        assert_eq!(tabs, [ENTITIES, RESOURCES]);
        assert_eq!(active.as_deref(), Some(RESOURCES));
    }

    #[test]
    fn opening_a_closed_panel_puts_it_back_in_its_placement_group() {
        let mut app = test_app();
        press(&mut app);
        close_panel(&mut app, RESOURCES);
        open_panel(&mut app, RESOURCES);
        let (tabs, active) = group_tabs(&mut app, ENTITIES);
        assert_eq!(tabs, [ENTITIES, RESOURCES]);
        assert_eq!(active.as_deref(), Some(RESOURCES));
        assert!(shows(&mut app, RESOURCES));

        close_panel(&mut app, DETAILS);
        open_panel(&mut app, DETAILS);
        let tree = dock_tree(&mut app);
        let (right, _) = tree.find_panel(DETAILS).unwrap();
        let root = tree.node(tree.root()).unwrap().as_split().unwrap();
        let nodes: Vec<DockNodeId> = root.children().iter().map(|child| child.node).collect();
        let (left, _) = tree.find_panel(ENTITIES).unwrap();
        assert_eq!(nodes, [left, center(&tree), right]);
        assert!(shows(&mut app, DETAILS));
    }

    #[test]
    fn opening_an_open_panel_makes_it_the_active_tab() {
        let mut app = test_app();
        press(&mut app);
        let tree = dock_tree(&mut app);
        open_panel(&mut app, RESOURCES);
        let (tabs, active) = group_tabs(&mut app, ENTITIES);
        assert_eq!(tabs, [ENTITIES, RESOURCES]);
        assert_eq!(active.as_deref(), Some(RESOURCES));
        assert_eq!(dock_tree(&mut app).leaves().count(), tree.leaves().count());
        assert!(shows(&mut app, RESOURCES));
        assert!(!shows(&mut app, ENTITIES));
    }

    #[test]
    fn closing_the_last_panel_of_a_side_group_keeps_the_center_and_the_other_side() {
        let mut app = test_app();
        press(&mut app);
        let tree = dock_tree(&mut app);
        let center = center(&tree);
        let center_group = group(&mut app, center);
        let (left, _) = tree.find_panel(ENTITIES).unwrap();

        close_panel(&mut app, DETAILS);
        let tree = dock_tree(&mut app);
        let root = tree.node(tree.root()).unwrap().as_split().unwrap();
        let nodes: Vec<DockNodeId> = root.children().iter().map(|child| child.node).collect();
        assert_eq!(nodes, [left, center]);
        assert!(tree.leaf(center).unwrap().is_persistent());
        assert_eq!(group(&mut app, center), center_group);
        assert!(see_through(&mut app, center_group));
        let (tabs, active) = group_tabs(&mut app, ENTITIES);
        assert_eq!(tabs, [ENTITIES, RESOURCES]);
        assert_eq!(active.as_deref(), Some(ENTITIES));
        assert!(!shows(&mut app, DETAILS));
        assert!(shows(&mut app, ENTITIES));
    }

    #[test]
    fn the_panel_menu_lists_panels_in_order_checks_open_ones_and_toggles_them() {
        let mut app = test_app();
        press(&mut app);
        close_panel(&mut app, RESOURCES);
        assert_eq!(
            menu_entries(&mut app),
            [
                entry(ENTITIES, "Entities", true),
                entry(RESOURCES, "Resources", false),
                entry(DETAILS, "Details", true),
            ]
        );

        open_menu(&mut app);
        choose(&mut app, RESOURCES);
        assert!(!menu_is_open(&mut app));
        assert!(is_open(&mut app, RESOURCES));
        assert!(dock_tree(&mut app).find_panel(RESOURCES).is_some());

        open_menu(&mut app);
        choose(&mut app, DETAILS);
        assert!(!is_open(&mut app, DETAILS));
        assert!(dock_tree(&mut app).find_panel(DETAILS).is_none());
        assert_eq!(
            menu_entries(&mut app),
            [
                entry(ENTITIES, "Entities", true),
                entry(RESOURCES, "Resources", true),
                entry(DETAILS, "Details", false),
            ]
        );
    }

    #[test]
    fn hiding_the_overlay_closes_the_panel_menu() {
        let mut app = test_app();
        press(&mut app);
        open_menu(&mut app);
        assert!(app.world().resource::<InputFocus>().get().is_some());

        press(&mut app);
        let menu = single::<With<PanelMenu>>(&mut app);
        assert_eq!(
            app.world().get::<Visibility>(menu),
            Some(&Visibility::Hidden)
        );
        assert_eq!(app.world().resource::<InputFocus>().get(), None);

        press(&mut app);
        assert_eq!(
            app.world().get::<Visibility>(menu),
            Some(&Visibility::Hidden)
        );
    }

    #[test]
    fn a_panel_registered_after_the_menu_was_built_appears_in_it() {
        let mut app = test_app();
        press(&mut app);
        assert_eq!(menu_entries(&mut app).len(), 3);
        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::edge(DockEdge::Right),
        );
        app.update();
        let entries = menu_entries(&mut app);
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[3], entry("app.stats", "Stats", true));

        close_panel(&mut app, "app.stats");
        assert_eq!(
            menu_entries(&mut app)[3],
            entry("app.stats", "Stats", false)
        );
    }

    #[test]
    fn an_open_menu_keeps_its_entries_until_a_title_key_or_icon_changes() {
        let mut app = test_app();
        press(&mut app);
        let items = menu_items(&mut app);
        open_menu(&mut app);

        close_panel(&mut app, RESOURCES);
        app.register_inspector_panel(
            DETAILS,
            InspectorPanel::new(
                "Details",
                InspectorPanelPlacement::edge(DockEdge::Right),
                app_panel,
            )
            .with_icon(crate::icons::DETAILS_PANEL),
        );
        app.update();
        assert_eq!(menu_items(&mut app), items);
        assert!(menu_is_open(&mut app));
        assert_eq!(
            menu_entries(&mut app)[1],
            entry(RESOURCES, "Resources", false)
        );

        app.register_inspector_panel(
            DETAILS,
            InspectorPanel::new(
                "Properties",
                InspectorPanelPlacement::edge(DockEdge::Right),
                app_panel,
            ),
        );
        app.update();
        assert_ne!(menu_items(&mut app), items);
        assert_eq!(
            menu_entries(&mut app)[2],
            entry(DETAILS, "Properties", true)
        );
    }

    #[test]
    fn a_closed_key_with_no_registration_stays_in_the_menu_and_reopens() {
        let mut app = test_app();
        press(&mut app);
        let dock = single::<With<OverlayDock>>(&mut app);
        let mut tree = app.world_mut().get_mut::<DockTree>(dock).unwrap();
        let center = center(&tree);
        tree.add_tab(center, "other.build.panel").unwrap();
        app.update();
        assert_eq!(
            menu_entries(&mut app)[3],
            entry("other.build.panel", "other.build.panel", true)
        );

        close_panel(&mut app, "other.build.panel");
        assert!(dock_tree(&mut app)
            .find_panel("other.build.panel")
            .is_none());
        assert_eq!(
            menu_entries(&mut app)[3],
            entry("other.build.panel", "other.build.panel", false)
        );

        open_menu(&mut app);
        choose(&mut app, "other.build.panel");
        let tree = dock_tree(&mut app);
        let (bottom, _) = tree.find_panel("other.build.panel").unwrap();
        assert_eq!(tree.parent_of(bottom), tree.parent_of(center));
        assert_eq!(title(&mut app, "other.build.panel"), "other.build.panel");
        assert_eq!(
            menu_entries(&mut app)[3],
            entry("other.build.panel", "other.build.panel", true)
        );
    }

    #[test]
    fn the_overlay_registers_the_panel_and_overlay_actions() {
        let app = test_app();
        let actions = app.world().resource::<EditorActions>();
        for id in [
            ToggleInspector::ID,
            OpenPanel::ID,
            ClosePanel::ID,
            TogglePanel::ID,
        ] {
            assert!(actions.contains(id), "{id} is not registered");
        }
    }

    #[test]
    fn running_the_toggle_overlay_action_shows_and_hides_the_overlay() {
        let mut app = test_app();
        app.update();
        assert!(overlays(&mut app).is_empty());

        let result = app.world_mut().run_editor_action_by_id(ToggleInspector::ID);
        assert_eq!(result.unwrap(), ActionResult::Finished);
        app.update();
        let overlay = overlays(&mut app)[0];
        assert!(shows(&mut app, ENTITIES));

        app.world_mut()
            .run_editor_action::<ToggleInspector>()
            .unwrap();
        app.update();
        assert_eq!(
            app.world().get::<Visibility>(overlay),
            Some(&Visibility::Hidden)
        );
        assert!(!shows(&mut app, ENTITIES));

        app.world_mut()
            .run_editor_action::<ToggleInspector>()
            .unwrap();
        app.update();
        assert_eq!(overlays(&mut app), [overlay]);
        assert!(shows(&mut app, ENTITIES));
    }

    #[test]
    fn a_panel_menu_entry_runs_toggle_panel_with_its_key() {
        let mut app = test_app();
        press(&mut app);
        let item = menu_item(&mut app, RESOURCES);
        assert_eq!(
            app.world().get::<RunAction>(item),
            Some(&RunAction::new::<TogglePanel>().with_args(TogglePanel::args(RESOURCES)))
        );

        click(&mut app, item);
        assert!(!is_open(&mut app, RESOURCES));
        assert!(dock_tree(&mut app).find_panel(RESOURCES).is_none());

        let item = menu_item(&mut app, RESOURCES);
        click(&mut app, item);
        assert!(is_open(&mut app, RESOURCES));
        assert!(dock_tree(&mut app).find_panel(RESOURCES).is_some());
    }

    #[test]
    fn panels_opened_and_closed_by_id_before_the_overlay_is_first_shown_shape_its_dock() {
        let mut app = test_app();
        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::edge(DockEdge::Bottom),
        );
        app.update();
        let world = app.world_mut();
        world
            .run_editor_action_by_id_with(ClosePanel::ID, ClosePanel::args("app.stats"))
            .unwrap();
        world
            .run_editor_action_by_id_with(ClosePanel::ID, ClosePanel::args(RESOURCES))
            .unwrap();
        assert!(!is_open(&mut app, "app.stats"));

        app.world_mut()
            .run_editor_action_by_id_with(OpenPanel::ID, OpenPanel::args("app.stats"))
            .unwrap();
        assert!(is_open(&mut app, "app.stats"));
        assert!(overlays(&mut app).is_empty());

        press(&mut app);
        let tree = dock_tree(&mut app);
        assert!(tree.find_panel("app.stats").is_some());
        assert!(tree.find_panel(RESOURCES).is_none());
        assert_eq!(title(&mut app, "app.stats"), "Stats");
    }

    #[test]
    fn the_panel_actions_require_a_key() {
        let mut app = test_app();
        let result = app.world_mut().run_editor_action::<OpenPanel>();
        assert!(matches!(result, Err(ActionError::Argument { .. })));
    }

    fn panel_menu_children(app: &mut App) -> Vec<Entity> {
        let menu = single::<With<PanelMenu>>(app);
        app.world()
            .get::<Children>(menu)
            .map(|children| children.to_vec())
            .unwrap_or_default()
    }

    #[test]
    fn without_the_default_panels_the_dock_is_an_empty_see_through_center() {
        let mut app = bare_test_app();
        assert_eq!(app.world().resource::<InspectorPanels>().iter().count(), 0);
        press(&mut app);
        app.update();
        let tree = dock_tree(&mut app);
        assert_eq!(tree.tabs().count(), 0);
        assert_eq!(tree.leaves().count(), 1);
        let world = app.world_mut();
        let groups: Vec<bool> = world
            .query::<(&DockNodeBinding, Has<SeeThroughGroup>)>()
            .iter(world)
            .map(|(_, see_through)| see_through)
            .collect();
        assert_eq!(groups, [true]);
        assert!(panel_menu_children(&mut app).is_empty());
        assert!(!shows(&mut app, ENTITIES));
    }

    #[test]
    fn registering_only_the_details_panel_shows_only_it() {
        let mut app = bare_test_app();
        app.register_inspector_panel(InspectorPanels::DETAILS, InspectorPanel::details());
        press(&mut app);
        app.update();
        let tabs: Vec<String> = dock_tree(&mut app)
            .tabs()
            .map(|(_, tab)| tab.panel.as_str().into())
            .collect();
        assert_eq!(tabs, [DETAILS]);
        assert!(shows(&mut app, DETAILS));
        assert!(!shows(&mut app, ENTITIES));
        assert_eq!(menu_entries(&mut app), [entry(DETAILS, "Details", true)]);
    }

    #[test]
    fn reset_layout_restores_the_default_tree_and_reopens_closed_panels() {
        let mut app = test_app();
        press(&mut app);
        let default = dock_tree(&mut app);
        let (left, _) = default.find_panel(ENTITIES).unwrap();
        move_tab(&mut app, DETAILS, left);
        close_panel(&mut app, RESOURCES);
        assert_ne!(dock_tree(&mut app), default);

        let result = app.world_mut().run_editor_action::<ResetLayout>();
        assert_eq!(result.unwrap(), ActionResult::Finished);
        app.update();
        assert!(is_open(&mut app, RESOURCES));
        assert_eq!(dock_tree(&mut app), default);
        assert!(shows(&mut app, ENTITIES));
        assert!(shows(&mut app, DETAILS));
    }

    #[test]
    fn the_panel_menu_ends_with_reset_layout_after_a_separator() {
        let mut app = test_app();
        press(&mut app);
        let children = panel_menu_children(&mut app);
        let world = app.world();
        let [.., divider, reset] = children[..] else {
            panic!("{children:?}");
        };
        assert!(world
            .get::<bevy_feathers::controls::FeathersMenuDivider>(divider)
            .is_some());
        assert_eq!(
            world.get::<RunAction>(reset),
            Some(&RunAction::new::<ResetLayout>())
        );
        assert_eq!(menu_entries(&mut app).len(), 3);
    }

    #[test]
    fn reset_key_bindings_restores_the_default_chords() {
        let mut app = test_app();
        let args = bevy_editor_actions::ActionArgs::new();
        app.world_mut()
            .resource_mut::<bevy_editor_actions::ActionKeymap>()
            .replace(
                ToggleInspector::ID,
                &args,
                bevy_editor_actions::KeyChord::code(KeyCode::F11),
            );
        app.world_mut()
            .run_editor_action::<ResetKeyBindings>()
            .unwrap();
        let keymap = app.world().resource::<bevy_editor_actions::ActionKeymap>();
        assert!(keymap.overrides().is_empty());
        assert_eq!(
            keymap.chord_for(ToggleInspector::ID, &args),
            Some(bevy_editor_actions::KeyChord::code(KeyCode::F12))
        );
    }
}
