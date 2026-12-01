//! Saves the inspector's presentation, dock layouts and closed panels with `bevy_settings`, for
//! apps that add [`InspectorSettingsPlugin`].

use alloc::{
    collections::BTreeMap,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::{App, AppExit, Last, Plugin, PostUpdate, PreStartup};
use bevy_ecs::{
    change_detection::{DetectChanges, DetectChangesMut, Ref},
    entity::Entity,
    hierarchy::ChildOf,
    message::MessageReader,
    query::With,
    reflect::ReflectResource,
    resource::Resource,
    schedule::{common_conditions::resource_changed, IntoScheduleConfigs},
    system::{Commands, Query, Res, ResMut},
};
use bevy_editor_actions::KeyBindingSettingsPlugin;
use bevy_log::warn;
use bevy_platform::collections::HashMap;
use bevy_reflect::{prelude::ReflectDefault, Reflect, ReflectDeserialize, ReflectSerialize};
use bevy_settings::{
    ReflectSettingsGroup, SaveSettingsDeferred, SaveSettingsSync, SettingsGroup, SettingsPlugin,
};
use bevy_ui_widgets::DockTree;
use serde::{ser::SerializeMap, Deserialize, Deserializer, Serialize, Serializer};

use crate::{
    dock::{follow_inspector_panels, InspectorDock, InspectorPanels},
    presentation::{
        CurrentPresentation, InspectorPresentationRoot, InspectorPresentations, PresentationLayouts,
    },
    InspectorPresentationPlugin,
};

/// Saves the current presentation, each presentation's dock layout and the closed panels in the
/// [`SavedPresentation`] and [`SavedLayouts`] settings groups, and the changed key bindings
/// with [`KeyBindingSettingsPlugin`], which it adds.
///
/// It needs `SettingsPlugin`, added before or after it, and [`InspectorPresentationPlugin`].
/// Without this plugin the groups are not settings groups, so an app that uses `SettingsPlugin`
/// for its own settings saves no inspector state. It is not part of `DefaultPlugins`;
/// `EditorPlugin` adds it when given a settings app name.
///
/// The saved values are applied in `PreStartup`, before any presentation is shown:
///
/// - a saved presentation key that is not registered leaves the configured one current for this
///   run and stays saved until another presentation is chosen,
/// - a saved layout is used the next time its presentation is spawned; a tab of a panel that is
///   not registered keeps an empty panel titled with its key, a registered panel missing from the
///   layout joins it unless it is saved as closed, and a tab repeated for one panel is dropped,
/// - a layout that cannot be read, or has no single center group, is skipped with a warning and
///   kept as saved,
/// - a saved closed panel stays closed, and one that is not registered yet is closed when it
///   registers.
///
/// The groups change only when the user or the app changes what they hold after that: another
/// presentation is chosen, a tab is moved or activated, a splitter is dragged, a panel is closed
/// or opened, or the layout is reset. Each such change queues a write a second after the last
/// change, and the app writing [`AppExit`] writes what changed. A run without such a change writes
/// nothing.
#[derive(Default)]
pub struct InspectorSettingsPlugin;

impl Plugin for InspectorSettingsPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<KeyBindingSettingsPlugin>() {
            app.add_plugins(KeyBindingSettingsPlugin);
        }
        app.register_type::<SavedPresentation>()
            .register_type_data::<SavedPresentation, ReflectSettingsGroup>()
            .register_type::<SavedLayouts>()
            .register_type_data::<SavedLayouts, ReflectSettingsGroup>()
            .init_resource::<LayoutSettingsState>();
    }

    fn finish(&self, app: &mut App) {
        if !app.is_plugin_added::<SettingsPlugin>() {
            warn!("InspectorSettingsPlugin needs SettingsPlugin, so the inspector is not saved");
            return;
        }
        if !app.is_plugin_added::<InspectorPresentationPlugin>() {
            warn!(
                "InspectorSettingsPlugin needs InspectorPresentationPlugin, so the inspector is \
                 not saved"
            );
            return;
        }
        app.add_systems(
            PreStartup,
            (apply_saved_presentation, apply_saved_layouts).run_if(loaded),
        )
        .add_systems(
            PostUpdate,
            close_pending_panels
                .run_if(resource_changed::<InspectorPanels>)
                .before(follow_inspector_panels)
                .run_if(loaded),
        )
        .add_systems(
            Last,
            (
                store_presentation.run_if(resource_changed::<CurrentPresentation>),
                store_layouts,
                save_settings_on_exit,
            )
                .chain()
                .run_if(loaded),
        );
    }
}

/// The key of the presentation chosen last, kept in the `inspector_presentation` settings group
/// by [`InspectorSettingsPlugin`]. Empty when none is saved.
#[derive(Resource, SettingsGroup, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Resource, Default)]
#[settings_group(group = "inspector_presentation")]
pub struct SavedPresentation {
    /// The presentation key.
    pub key: String,
}

/// The dock layout of each presentation and the closed panels, kept in the `inspector_layout`
/// settings group by [`InspectorSettingsPlugin`].
#[derive(Resource, SettingsGroup, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Resource, Default)]
#[settings_group(group = "inspector_layout")]
pub struct SavedLayouts {
    /// The layout of each presentation that has been shown.
    pub presentations: PresentationDockTrees,
    /// The keys of the closed panels.
    pub closed_panels: Vec<String>,
}

/// Dock layouts by presentation key.
///
/// It reflects as an opaque value that serializes as a table of [`DockTree`]s, since reflection
/// cannot rebuild a [`DockTree`] from its dynamic form. Each layout is read on its own: one that
/// cannot be read is skipped with a warning naming its presentation, kept as it was, and written
/// back until a layout for that presentation replaces it.
#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(opaque)]
#[reflect(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PresentationDockTrees {
    trees: BTreeMap<String, DockTree>,
    unreadable: BTreeMap<String, toml::Value>,
}

impl PresentationDockTrees {
    /// The layout of the presentation under `key`, if it was read.
    pub fn get(&self, key: &str) -> Option<&DockTree> {
        self.trees.get(key)
    }

    /// Every layout that was read, by presentation key.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &DockTree)> {
        self.trees.iter().map(|(key, tree)| (key.as_str(), tree))
    }

    /// The presentation keys of the layouts that could not be read.
    pub fn unreadable(&self) -> impl Iterator<Item = &str> {
        self.unreadable.keys().map(String::as_str)
    }

    /// Sets the layout of the presentation under `key`, replacing one that could not be read.
    pub fn insert(&mut self, key: impl Into<String>, tree: DockTree) {
        let key = key.into();
        self.unreadable.remove(&key);
        self.trees.insert(key, tree);
    }
}

impl Serialize for PresentationDockTrees {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut entries: BTreeMap<&str, Result<&DockTree, &toml::Value>> = BTreeMap::new();
        entries.extend(
            self.trees
                .iter()
                .map(|(key, tree)| (key.as_str(), Ok(tree))),
        );
        entries.extend(
            self.unreadable
                .iter()
                .map(|(key, value)| (key.as_str(), Err(value))),
        );
        let mut map = serializer.serialize_map(Some(entries.len()))?;
        for (key, entry) in entries {
            match entry {
                Ok(tree) => map.serialize_entry(key, tree)?,
                Err(value) => map.serialize_entry(key, value)?,
            }
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for PresentationDockTrees {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut trees = Self::default();
        for (key, value) in BTreeMap::<String, toml::Value>::deserialize(deserializer)? {
            match DockTree::deserialize(value.clone()) {
                Ok(tree) => {
                    trees.trees.insert(key, tree);
                }
                Err(error) => {
                    warn!("Kept the saved inspector layout of {key:?}, which could not be read: {error}");
                    trees.unreadable.insert(key, value);
                }
            }
        }
        Ok(trees)
    }
}

/// What the saved groups were measured against: the values after loading, and since then after
/// each change the app or the user made.
#[derive(Resource, Default)]
struct LayoutSettingsState {
    presentation: Option<String>,
    closed: Option<Vec<String>>,
    pending_closed: Vec<String>,
    docks: HashMap<Entity, SettledDock>,
}

/// A live dock's presentation, whether its saved layout is still waiting to be restored, and its
/// tree as last seen without a change by the user or the app.
struct SettledDock {
    key: String,
    pending: bool,
    tree: DockTree,
}

/// The tree with repeated tabs of a panel removed, or `None` when it has no single center group.
fn usable_layout(key: &str, tree: &DockTree) -> Option<DockTree> {
    let centers = tree
        .leaves()
        .filter(|(_, leaf)| leaf.is_persistent())
        .count();
    if centers != 1 {
        warn!("Ignored the saved inspector layout of {key:?}: it has {centers} center groups");
        return None;
    }
    let mut tree = tree.clone();
    let mut seen: Vec<String> = Vec::new();
    let repeated: Vec<_> = tree
        .tabs()
        .filter_map(|(_, tab)| {
            let panel = tab.panel.as_str().to_string();
            if seen.contains(&panel) {
                Some(tab.id)
            } else {
                seen.push(panel);
                None
            }
        })
        .collect();
    if !repeated.is_empty() {
        warn!("Dropped repeated tabs of a panel from the saved inspector layout of {key:?}");
    }
    for tab in repeated {
        tree.remove_tab(tab).ok()?;
    }
    Some(tree)
}

fn loaded(
    presentation: Option<Res<SavedPresentation>>,
    layouts: Option<Res<SavedLayouts>>,
) -> bool {
    presentation.is_some() && layouts.is_some()
}

fn apply_saved_presentation(
    saved: Res<SavedPresentation>,
    presentations: Res<InspectorPresentations>,
    mut current: ResMut<CurrentPresentation>,
) {
    if saved.key.is_empty() || saved.key == current.key() {
        return;
    }
    if presentations.get(&saved.key).is_none() {
        warn!(
            "The saved inspector presentation {:?} is not registered, so {:?} is shown",
            saved.key,
            current.key()
        );
        return;
    }
    *current = CurrentPresentation::new(saved.key.clone());
}

fn apply_saved_layouts(
    saved: Res<SavedLayouts>,
    mut layouts: ResMut<PresentationLayouts>,
    mut panels: ResMut<InspectorPanels>,
    mut state: ResMut<LayoutSettingsState>,
) {
    for (key, tree) in saved.presentations.iter() {
        if let Some(tree) = usable_layout(key, tree) {
            layouts.0.insert(key.into(), tree);
        }
    }
    let mut closed: Vec<String> = Vec::new();
    for key in &saved.closed_panels {
        if closed.contains(key) || state.pending_closed.contains(key) {
            continue;
        }
        if panels.get(key).is_some() {
            closed.push(key.clone());
        } else {
            state.pending_closed.push(key.clone());
        }
    }
    if panels.closed != closed {
        panels.closed = closed;
    }
}

fn close_pending_panels(
    mut panels: ResMut<InspectorPanels>,
    mut state: ResMut<LayoutSettingsState>,
) {
    let state = &mut *state;
    let registered: Vec<String> = state
        .pending_closed
        .iter()
        .filter(|key| panels.get(key).is_some())
        .cloned()
        .collect();
    if registered.is_empty() {
        return;
    }
    state.pending_closed.retain(|key| !registered.contains(key));
    for key in registered {
        if !panels.is_closed(&key) {
            panels.closed.push(key.clone());
            if let Some(closed) = state.closed.as_mut() {
                closed.push(key);
            }
        }
    }
}

fn store_presentation(
    current: Res<CurrentPresentation>,
    mut saved: ResMut<SavedPresentation>,
    mut state: ResMut<LayoutSettingsState>,
    mut commands: Commands,
) {
    let changed = state
        .presentation
        .as_deref()
        .is_some_and(|seen| seen != current.key());
    state.presentation = Some(current.key().into());
    if changed && saved.key != current.key() {
        saved.key = current.key().into();
        commands.queue(SaveSettingsDeferred::default());
    }
}

fn store_layouts(
    layouts: Res<PresentationLayouts>,
    panels: Res<InspectorPanels>,
    docks: Query<(Entity, Ref<DockTree>), With<InspectorDock>>,
    roots: Query<&InspectorPresentationRoot>,
    parents: Query<&ChildOf>,
    mut saved: ResMut<SavedLayouts>,
    mut state: ResMut<LayoutSettingsState>,
    mut commands: Commands,
) {
    let state = &mut *state;
    let mut changed = false;
    match &state.closed {
        None => state.closed = Some(panels.closed.clone()),
        Some(seen) if *seen != panels.closed => {
            changed = true;
            state.closed = Some(panels.closed.clone());
        }
        Some(_) => {}
    }
    let registration = panels.is_changed() && !changed;
    let gone: Vec<Entity> = state
        .docks
        .keys()
        .copied()
        .filter(|dock| !docks.contains(*dock))
        .collect();
    for dock in gone {
        if let Some(settled) = state.docks.remove(&dock)
            && !settled.pending
            && layouts
                .0
                .get(&settled.key)
                .is_some_and(|tree| *tree != settled.tree)
        {
            changed = true;
        }
    }
    let mut live: Vec<(String, DockTree)> = Vec::new();
    for (dock, tree) in &docks {
        let Some(root) = parents
            .iter_ancestors(dock)
            .find_map(|ancestor| roots.get(ancestor).ok())
        else {
            continue;
        };
        let pending = layouts.0.contains_key(root.key());
        if !pending {
            live.push((root.key().into(), DockTree::clone(&tree)));
        }
        match state.docks.get_mut(&dock) {
            None => {
                state.docks.insert(
                    dock,
                    SettledDock {
                        key: root.key().into(),
                        pending,
                        tree: DockTree::clone(&tree),
                    },
                );
            }
            Some(settled) => {
                if tree.is_changed() && *tree != settled.tree {
                    let restored = settled.pending && !pending;
                    if !(pending || restored || registration) {
                        changed = true;
                    }
                    settled.tree = DockTree::clone(&tree);
                }
                settled.pending = pending;
            }
        }
    }
    if !changed {
        return;
    }
    let mut next = saved.clone();
    for (key, tree) in &layouts.0 {
        next.presentations.insert(key.clone(), tree.clone());
    }
    for (key, tree) in live {
        next.presentations.insert(key, tree);
    }
    next.closed_panels = panels.closed.clone();
    for key in &state.pending_closed {
        if !next.closed_panels.contains(key) {
            next.closed_panels.push(key.clone());
        }
    }
    if saved.set_if_neq(next) {
        commands.queue(SaveSettingsDeferred::default());
    }
}

fn save_settings_on_exit(mut exits: MessageReader<AppExit>, mut commands: Commands) {
    if exits.read().count() > 0 {
        commands.queue(SaveSettingsSync::IfChanged);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    use bevy_app::{App, AppExit};
    use bevy_ecs::{prelude::*, query::With};
    use bevy_editor_actions::{
        ActionArgs, ActionKeymap, EditorAction, EditorActionsWorldExt, KeyChord,
    };
    use bevy_input::keyboard::KeyCode;
    use bevy_scene::prelude::*;
    use bevy_settings::SettingsPlugin;
    use bevy_time::TimeUpdateStrategy;
    use bevy_ui::{percent, Node, PositionType};
    use core::time::Duration;

    use super::*;
    use crate::{
        dock::inspector_dock,
        overlay::tests::{
            close_panel, dock_tree, is_open, move_tab, press, shows, single, test_app, title,
            DETAILS, ENTITIES, RESOURCES,
        },
        overlay::OverlayDock,
        InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement, InspectorPresentation,
        InspectorPresentationAppExt, SetPresentation, ToggleInspector,
    };

    const TEST: &str = "test";

    fn test_presentation() -> impl Scene {
        bsn! {
            Node {
                position_type: PositionType::Absolute,
                width: percent(100),
                height: percent(100),
            }
            Children [ @inspector_dock() ]
        }
    }

    fn empty_panel() -> impl Scene {
        bsn! { Node }
    }

    fn settings_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(alloc::format!(
            "bevy_inspector_settings_{name}_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn write_settings(dir: &Path, text: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("settings.toml"), text).unwrap();
    }

    fn read_settings(dir: &Path) -> Option<String> {
        fs::read_to_string(dir.join("settings.toml")).ok()
    }

    /// A test app that adds `SettingsPlugin` before [`InspectorSettingsPlugin`] when
    /// `settings_first`, as the `bevy_settings` docs recommend, and after it otherwise.
    fn app_with_order(dir: &Path, settings_first: bool, setup: impl FnOnce(&mut App)) -> App {
        let mut app = test_app();
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            100,
        )))
        .register_inspector_presentation(
            TEST,
            InspectorPresentation::new("Test", test_presentation),
        );
        setup(&mut app);
        let settings = SettingsPlugin::new(dir.to_str().unwrap());
        if settings_first {
            app.add_plugins((settings, InspectorSettingsPlugin));
        } else {
            app.add_plugins((InspectorSettingsPlugin, settings));
        }
        app.finish();
        app.cleanup();
        app.update();
        app
    }

    fn settings_app(dir: &Path, setup: impl FnOnce(&mut App)) -> App {
        app_with_order(dir, true, setup)
    }

    fn frames(app: &mut App, count: usize) {
        for _ in 0..count {
            app.update();
        }
    }

    fn current(app: &App) -> String {
        app.world().resource::<CurrentPresentation>().key().into()
    }

    fn set_presentation(app: &mut App, key: &str) {
        app.world_mut()
            .run_editor_action_by_id_with(SetPresentation::ID, SetPresentation::args(key))
            .unwrap();
        app.update();
    }

    fn toggle(app: &mut App) {
        app.world_mut()
            .run_editor_action::<ToggleInspector>()
            .unwrap();
        app.update();
        app.update();
    }

    fn exit(app: &mut App) {
        app.world_mut().write_message(AppExit::Success);
        app.update();
    }

    fn move_details_left(app: &mut App) {
        let (left, _) = dock_tree(app).find_panel(ENTITIES).unwrap();
        move_tab(app, DETAILS, left);
    }

    #[test]
    fn layout_closed_panels_presentation_and_key_bindings_survive_a_restart() {
        for settings_first in [true, false] {
            let dir = settings_dir(if settings_first {
                "round_trip_a"
            } else {
                "round_trip_b"
            });
            let mut app = app_with_order(&dir, settings_first, |_| {});
            press(&mut app);
            move_details_left(&mut app);
            close_panel(&mut app, RESOURCES);
            let overlay = dock_tree(&mut app);
            set_presentation(&mut app, TEST);
            app.world_mut().resource_mut::<ActionKeymap>().replace(
                ToggleInspector::ID,
                &ActionArgs::new(),
                KeyChord::code(KeyCode::F11),
            );
            app.update();
            exit(&mut app);
            let text = read_settings(&dir).unwrap();
            for group in [
                "[inspector_presentation]",
                "[inspector_layout]",
                "[inspector_layout.presentations.overlay]",
                "[[keybindings.replaced]]",
            ] {
                assert!(text.contains(group), "{group} in {text}");
            }

            let mut fresh = app_with_order(&dir, settings_first, |_| {});
            assert_eq!(current(&fresh), TEST);
            assert!(!is_open(&mut fresh, RESOURCES));
            assert_eq!(
                fresh
                    .world()
                    .resource::<ActionKeymap>()
                    .chord_for(ToggleInspector::ID, &ActionArgs::new()),
                Some(KeyChord::code(KeyCode::F11))
            );
            set_presentation(&mut fresh, InspectorPresentations::OVERLAY);
            toggle(&mut fresh);
            assert_eq!(dock_tree(&mut fresh), overlay);
            assert!(shows(&mut fresh, DETAILS));
            assert!(!shows(&mut fresh, RESOURCES));
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn a_run_without_changes_writes_nothing_and_a_change_writes_once() {
        let dir = settings_dir("no_change");
        let mut app = settings_app(&dir, |_| {});
        press(&mut app);
        press(&mut app);
        press(&mut app);
        frames(&mut app, 30);
        exit(&mut app);
        assert_eq!(read_settings(&dir), None);

        let mut app = settings_app(&dir, |_| {});
        press(&mut app);
        frames(&mut app, 5);
        close_panel(&mut app, RESOURCES);
        frames(&mut app, 5);
        assert_eq!(read_settings(&dir), None);
        frames(&mut app, 10);
        assert!(read_settings(&dir).is_some());
        fs::remove_file(dir.join("settings.toml")).unwrap();
        frames(&mut app, 30);
        assert_eq!(read_settings(&dir), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unknown_saved_presentation_falls_back_and_stays_saved_until_another_is_chosen() {
        let dir = settings_dir("unknown_presentation");
        write_settings(&dir, "[inspector_presentation]\nkey = \"missing\"\n");
        let mut app = settings_app(&dir, |_| {});
        assert_eq!(current(&app), InspectorPresentations::OVERLAY);
        press(&mut app);
        assert!(shows(&mut app, ENTITIES));
        close_panel(&mut app, RESOURCES);
        exit(&mut app);
        let text = read_settings(&dir).unwrap();
        assert!(text.contains("key = \"missing\""), "{text}");

        let mut app = settings_app(&dir, |_| {});
        set_presentation(&mut app, TEST);
        exit(&mut app);
        let text = read_settings(&dir).unwrap();
        assert!(text.contains("key = \"test\""), "{text}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saved_tabs_of_missing_panels_stay_and_new_panels_join() {
        let dir = settings_dir("panels");
        let mut app = settings_app(&dir, |app| {
            app.register_inspector_panel(
                "app.gone",
                InspectorPanel::new("Gone", InspectorPanelPlacement::Bottom, empty_panel),
            );
        });
        press(&mut app);
        move_details_left(&mut app);
        exit(&mut app);

        let mut fresh = settings_app(&dir, |app| {
            app.register_inspector_panel(
                "app.new",
                InspectorPanel::new("New", InspectorPanelPlacement::Right, empty_panel),
            );
        });
        press(&mut fresh);
        fresh.update();
        let tree = dock_tree(&mut fresh);
        assert!(tree.find_panel("app.gone").is_some());
        assert!(tree.find_panel("app.new").is_some());
        assert_eq!(title(&mut fresh, "app.gone"), "app.gone");
        assert_eq!(title(&mut fresh, "app.new"), "New");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_saved_closed_panel_registered_later_starts_closed_and_stays_saved() {
        let dir = settings_dir("closed_later");
        write_settings(&dir, "[inspector_layout]\nclosed_panels = [\"app.late\"]\n");
        let mut app = settings_app(&dir, |_| {});
        press(&mut app);
        close_panel(&mut app, RESOURCES);
        exit(&mut app);
        let saved = app.world().resource::<SavedLayouts>();
        assert_eq!(saved.closed_panels, [RESOURCES, "app.late"]);

        let mut app = settings_app(&dir, |_| {});
        press(&mut app);
        app.register_inspector_panel(
            "app.late",
            InspectorPanel::new("Late", InspectorPanelPlacement::Right, empty_panel),
        );
        frames(&mut app, 3);
        assert!(!is_open(&mut app, "app.late"));
        assert!(dock_tree(&mut app).find_panel("app.late").is_none());
        exit(&mut app);
        let saved = app.world().resource::<SavedLayouts>();
        assert_eq!(saved.closed_panels, [RESOURCES, "app.late"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    const BROKEN_OVERLAY: &str = "[inspector_layout.presentations.overlay]\nroot = 9\nnext_node = 1\nnext_tab = 0\n\n[[inspector_layout.presentations.overlay.nodes]]\nid = 0\n\n[inspector_layout.presentations.overlay.nodes.node.Leaf]\npersistent = true\ntabs = []\n";

    #[test]
    fn one_unreadable_layout_is_skipped_kept_and_the_others_load() {
        let dir = settings_dir("one_bad");
        let mut app = settings_app(&dir, |_| {});
        set_presentation(&mut app, TEST);
        toggle(&mut app);
        let dock = single::<With<InspectorDock>>(&mut app);
        let test_tree = {
            let mut tree = app.world_mut().get_mut::<DockTree>(dock).unwrap();
            let root = tree.root();
            tree.set_sizes(root, &[2.0, 1.0, 1.0]).unwrap();
            tree.clone()
        };
        app.update();
        exit(&mut app);
        let saved = read_settings(&dir).unwrap();
        write_settings(&dir, &alloc::format!("{saved}\n{BROKEN_OVERLAY}"));

        let mut app = settings_app(&dir, |_| {});
        let saved = app.world().resource::<SavedLayouts>();
        assert_eq!(saved.presentations.get(TEST), Some(&test_tree));
        assert_eq!(
            saved.presentations.unreadable().collect::<Vec<_>>(),
            ["overlay"]
        );
        assert_eq!(current(&app), TEST);
        toggle(&mut app);
        let dock = single::<With<InspectorDock>>(&mut app);
        assert_eq!(app.world().get::<DockTree>(dock), Some(&test_tree));
        close_panel(&mut app, RESOURCES);
        exit(&mut app);
        let text = read_settings(&dir).unwrap();
        assert!(text.contains("root = 9"), "{text}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_presentation_despawned_before_its_layout_is_restored_keeps_the_saved_layout() {
        let dir = settings_dir("despawn_early");
        let mut app = settings_app(&dir, |_| {});
        press(&mut app);
        move_details_left(&mut app);
        let overlay = dock_tree(&mut app);
        exit(&mut app);

        let mut app = settings_app(&dir, |_| {});
        let world = app.world_mut();
        world.run_editor_action::<ToggleInspector>().unwrap();
        world
            .run_editor_action_by_id_with(SetPresentation::ID, SetPresentation::args(TEST))
            .unwrap();
        app.update();
        set_presentation(&mut app, InspectorPresentations::OVERLAY);
        app.update();
        assert_eq!(dock_tree(&mut app), overlay);
        exit(&mut app);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unreadable_saved_layouts_fall_back_to_the_defaults() {
        let dir = settings_dir("corrupt");
        let default = {
            let mut app = test_app();
            press(&mut app);
            dock_tree(&mut app)
        };
        for text in [
            "[inspector_layout\npresentations = 3",
            "[inspector_layout]\nclosed_panels = 5\npresentations = \"x\"\n",
            BROKEN_OVERLAY,
            "[inspector_layout.presentations.overlay]\nroot = 0\nnext_node = 1\nnext_tab = 0\n\
             nodes = [{ id = 0, node = { Leaf = { tabs = [], persistent = false } } }]\n",
            "[inspector_presentation]\nkey = 4\n",
        ] {
            write_settings(&dir, text);
            let mut app = settings_app(&dir, |_| {});
            assert_eq!(current(&app), InspectorPresentations::OVERLAY, "{text}");
            press(&mut app);
            assert_eq!(
                dock_tree(&mut app).leaves().count(),
                default.leaves().count(),
                "{text}"
            );
            assert!(shows(&mut app, ENTITIES), "{text}");
            exit(&mut app);
            assert_eq!(read_settings(&dir).as_deref(), Some(text), "{text}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_saved_layout_with_a_panel_twice_keeps_its_first_tab() {
        let dir = settings_dir("repeated");
        let mut app = settings_app(&dir, |_| {});
        press(&mut app);
        move_details_left(&mut app);
        exit(&mut app);
        let text = read_settings(&dir).unwrap();
        write_settings(
            &dir,
            &text.replace("inspector.details", "inspector.entities"),
        );

        let mut app = settings_app(&dir, |_| {});
        press(&mut app);
        let tree = dock_tree(&mut app);
        let entities = tree
            .tabs()
            .filter(|(_, tab)| tab.panel.as_str() == ENTITIES)
            .count();
        assert_eq!(entities, 1);
        assert!(tree.find_panel(DETAILS).is_some());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn nothing_is_saved_without_the_inspector_settings_plugin() {
        let dir = settings_dir("not_opted_in");
        let mut app = test_app();
        app.add_plugins(SettingsPlugin::new(dir.to_str().unwrap()));
        app.finish();
        app.cleanup();
        press(&mut app);
        close_panel(&mut app, RESOURCES);
        exit(&mut app);
        assert!(!app.world().contains_resource::<SavedLayouts>());
        assert!(!app.world().contains_resource::<SavedPresentation>());
        assert_eq!(read_settings(&dir), None);
    }

    #[test]
    fn many_layout_changes_are_written_once_after_they_stop() {
        let dir = settings_dir("debounce");
        let file = dir.join("settings.toml");
        let mut app = settings_app(&dir, |_| {});
        press(&mut app);
        let dock = single::<With<OverlayDock>>(&mut app);
        for step in 0..20 {
            let mut tree = app.world_mut().get_mut::<DockTree>(dock).unwrap();
            let root = tree.root();
            let size = 1.0 + step as f32 * 0.01;
            tree.set_sizes(root, &[size, 1.0, 1.0]).unwrap();
            app.update();
            assert!(!file.exists(), "written during the changes at step {step}");
        }
        frames(&mut app, 12);
        assert!(file.exists());
        fs::remove_file(&file).unwrap();
        frames(&mut app, 20);
        assert!(!file.exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
