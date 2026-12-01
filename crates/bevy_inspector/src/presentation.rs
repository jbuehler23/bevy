//! Presentations: the ways the inspector can show its registered panels.
//!
//! [`InspectorPresentations`] lists the presentations by key, and [`CurrentPresentation`] holds
//! the key of the one that [`ToggleInspector`] shows and hides. The overlay registers itself under
//! [`InspectorPresentations::OVERLAY`], the floating presentation under
//! [`InspectorPresentations::FLOATING`], and another crate adds one with
//! [`register_inspector_presentation`](InspectorPresentationAppExt::register_inspector_presentation).
//! [`InspectorPresentationPlugin`] chooses the presentation the inspector starts with, whether it
//! is shown at startup and the key that toggles it. While a presentation is shown, the key
//! bindings of [`InspectorPresentationPlugin::KEY_CONTEXT`] are active.
//!
//! At most one presentation is spawned at a time. [`SetPresentation`] despawns the current one
//! and, if it was shown, spawns the new one in the same frame. While the inspector is hidden, only
//! the presentation the next toggle shows changes. A presentation's dock layout is kept when it is
//! despawned and restored when it is spawned again.
//!
//! Every presentation shows the panels in [`InspectorPanels`] and shares their open and closed
//! state. The View menu of [`presentation_menu`] and the dropdown of [`presentation_dropdown`]
//! list the presentations and run [`SetPresentation`].

use alloc::{
    boxed::Box,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::{App, Plugin, PostStartup, PostUpdate, PreUpdate, Update};
use bevy_camera::visibility::{Visibility, VisibilitySystems};
use bevy_ecs::{
    change_detection::{DetectChanges, DetectChangesMut, Ref},
    component::Component,
    entity::Entity,
    event::Event,
    hierarchy::{ChildOf, Children},
    query::{Added, Has, With, Without},
    resource::Resource,
    schedule::{common_conditions::resource_changed, IntoScheduleConfigs},
    system::{Commands, In, Query, Res, ResMut, SystemParam},
};
use bevy_editor_actions::{
    ActionArgs, ActionContextSystems, ActionKeymap, ActionKeymapAppExt, ActionKeymapSystems,
    ActionResult, ActiveActionContexts, EditorAction, EditorActionsAppExt, KeyBinding, KeyChord,
    RunAction,
};
use bevy_feathers::{
    controls::{ButtonVariant, FeathersMenu, FeathersMenuButton, FeathersMenuPopup},
    dark_theme::create_dark_theme,
    display::caption,
    theme::UiTheme,
};
use bevy_input::keyboard::KeyCode;
use bevy_input_focus::InputFocus;
use bevy_log::warn;
use bevy_platform::collections::HashMap;
use bevy_scene::prelude::*;
use bevy_ui::{widget::Text, Checked, DefaultUiCamera, Display, Node, UiSystems};
use bevy_ui_widgets::{ContextMenu, DockSystems, DockTree, MenuAction, MenuEvent, MenuPopup};

use crate::{
    actions::{
        add_panel_context_menu, ClosePanel, MovePanel, OpenPanel, ResetKeyBindings, ResetLayout,
        SetPresentation, StepTime, ToggleCommandPalette, ToggleInspector, TogglePanel,
    },
    details_panel::DetailsCollapsed,
    dock::{
        build_inspector_panels, build_panel_menu, check_menu_item, check_visibility,
        close_inspector_panel, follow_inspector_panels, follow_panels, inspector_dock_tree,
        menu_icon, open_inspector_panel, see_through_empty_groups, set_checked, sync_panel_menu,
        sync_tab_context_menus, InspectorDock, InspectorPanels,
    },
    entity_tree::InspectorUi,
    mode_toggle::sync_mode_toggles,
    palette::{self, CommandPalette},
    pane_header::{
        attach_center_headers, attach_pane_headers, build_pane_menus, sync_pane_header_slots,
        sync_pane_selector_checks, sync_pane_selector_icons,
    },
    InspectorPlugin,
};

/// Adds what every inspector presentation needs, without the widget plugins they render with.
///
/// It adds [`InspectorPlugin`], keeps every [`InspectorDock`] in step with [`InspectorPanels`],
/// fills the Panel and View menus, the presentation dropdown and the mode toggles, and registers
/// the [`ToggleInspector`], [`SetPresentation`], [`OpenPanel`], [`ClosePanel`], [`TogglePanel`]
/// and [`ToggleCommandPalette`] actions with the entries of the command palette.
///
/// It binds [`toggle_key`](Self::toggle_key) to [`ToggleInspector`] in the global context of the
/// [`ActionKeymap`], following [`InspectorOverlayKey`]. In [`KEY_CONTEXT`](Self::KEY_CONTEXT) it
/// binds `Ctrl+Shift+P` to [`ToggleCommandPalette`] and `F10` to [`StepTime`].
///
/// It also registers [`ResetLayout`] and [`ResetKeyBindings`]. With the `settings` cargo feature,
/// adding `InspectorSettingsPlugin` saves the current presentation, the dock layouts and the
/// closed panels between runs.
///
/// It is part of `DefaultPlugins` with the `inspector` cargo feature, so an app configures it with
/// `DefaultPlugins.set(InspectorPresentationPlugin { .. })`.
pub struct InspectorPresentationPlugin {
    /// The key that shows and hides the current presentation.
    pub toggle_key: KeyCode,
    /// The key of the presentation the inspector starts with.
    pub presentation: String,
    /// Whether that presentation is shown at startup.
    pub show_at_startup: bool,
}

impl Default for InspectorPresentationPlugin {
    fn default() -> Self {
        Self {
            toggle_key: KeyCode::F12,
            presentation: InspectorPresentations::OVERLAY.to_string(),
            show_at_startup: false,
        }
    }
}

impl InspectorPresentationPlugin {
    /// The key binding context that is active while a presentation is shown.
    pub const KEY_CONTEXT: &'static str = "inspector";
}

impl Plugin for InspectorPresentationPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(InspectorPlugin)
            .init_resource::<InspectorPresentations>()
            .insert_resource(CurrentPresentation::new(self.presentation.clone()))
            .init_resource::<PresentationLayouts>()
            .insert_resource(InspectorOverlayKey(self.toggle_key))
            .add_key_binding(KeyBinding::of::<ToggleInspector>(KeyChord::code(
                self.toggle_key,
            )))
            .add_key_binding(
                KeyBinding::of::<ToggleCommandPalette>(
                    KeyChord::character('p').with_ctrl().with_shift(),
                )
                .in_context(Self::KEY_CONTEXT),
            )
            .add_key_binding(
                KeyBinding::of::<StepTime>(KeyChord::code(KeyCode::F10))
                    .in_context(Self::KEY_CONTEXT),
            )
            .configure_sets(
                PreUpdate,
                ActionKeymapSystems.before(bevy_picking::hover::generate_hovermap),
            )
            .add_systems(
                PreUpdate,
                (
                    follow_overlay_key
                        .run_if(resource_changed::<InspectorOverlayKey>)
                        .before(ActionKeymapSystems),
                    activate_key_context.in_set(ActionContextSystems),
                ),
            )
            .add_systems(Update, sync_mode_toggles)
            .add_observer(open_inspector_panel)
            .add_observer(close_inspector_panel)
            .add_systems(
                PostUpdate,
                (
                    restore_dock_layouts,
                    follow_inspector_panels.run_if(resource_changed::<InspectorPanels>),
                )
                    .chain()
                    .before(DockSystems::Structure),
            )
            .add_systems(
                PostUpdate,
                (
                    build_inspector_panels,
                    sync_tab_context_menus,
                    (
                        see_through_empty_groups,
                        attach_pane_headers,
                        attach_center_headers,
                        build_pane_menus,
                        sync_pane_selector_checks,
                        sync_pane_selector_icons,
                        sync_pane_header_slots,
                    )
                        .chain(),
                )
                    .in_set(DockSystems::Panels),
            )
            .add_systems(
                PostUpdate,
                (
                    build_panel_menu,
                    sync_panel_menu,
                    build_presentation_menu,
                    sync_presentation_menu,
                )
                    .chain()
                    .after(follow_inspector_panels)
                    .before(DockSystems::Structure)
                    .before(VisibilitySystems::VisibilityPropagate),
            );
        app.add_systems(
            PostUpdate,
            sync_presentation_captions
                .after(DockSystems::Titles)
                .before(UiSystems::Prepare),
        );
        if self.show_at_startup {
            app.add_systems(PostStartup, show_current_presentation);
        }
        app.world_mut()
            .resource_mut::<DetailsCollapsed>()
            .by_default = true;
        register_presentation_actions(app);
    }
}

pub(crate) fn register_presentation_actions(app: &mut App) {
    app.register_editor_action::<ToggleInspector>()
        .register_editor_action::<SetPresentation>()
        .register_editor_action::<OpenPanel>()
        .register_editor_action::<ClosePanel>()
        .register_editor_action::<TogglePanel>()
        .register_editor_action::<MovePanel>()
        .register_editor_action::<ResetLayout>()
        .register_editor_action::<ResetKeyBindings>();
    add_panel_context_menu(app);
    palette::build(app);
}

/// The key that shows and hides the current presentation, bound to [`ToggleInspector`] in the
/// global context. Changing it changes that binding.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct InspectorOverlayKey(pub KeyCode);

fn follow_overlay_key(key: Res<InspectorOverlayKey>, mut keymap: ResMut<ActionKeymap>) {
    let chord = KeyChord::code(key.0);
    if keymap.bypass_change_detection().set_default_chord(
        ToggleInspector::ID,
        &ActionArgs::new(),
        chord,
    ) {
        keymap.set_changed();
    }
}

fn activate_key_context(
    roots: Query<&Visibility, With<InspectorPresentationRoot>>,
    mut contexts: ResMut<ActiveActionContexts>,
) {
    let context = InspectorPresentationPlugin::KEY_CONTEXT;
    let shown = roots
        .iter()
        .any(|visibility| *visibility != Visibility::Hidden);
    if contexts.is_active(context) != shown {
        contexts.set(context, shown);
    }
}

/// A way to show the inspector's panels, such as the overlay.
pub struct InspectorPresentation {
    label: String,
    scene: Box<dyn Fn() -> Box<dyn Scene> + Send + Sync>,
}

impl InspectorPresentation {
    /// Creates a presentation whose root is built by `scene` each time it is spawned.
    pub fn new<S: Scene>(
        label: impl Into<String>,
        scene: impl Fn() -> S + Send + Sync + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            scene: Box::new(move || -> Box<dyn Scene> { Box::new(scene()) }),
        }
    }

    /// The name shown in the View menu.
    pub fn label(&self) -> &str {
        &self.label
    }

    pub(crate) fn scene(&self) -> Box<dyn Scene> {
        (self.scene)()
    }
}

/// The registered presentations by key, in registration order.
#[derive(Resource, Default)]
pub struct InspectorPresentations {
    entries: Vec<(String, InspectorPresentation)>,
}

impl InspectorPresentations {
    /// The key of the overlay.
    pub const OVERLAY: &'static str = "overlay";
    /// The key of the floating presentation.
    pub const FLOATING: &'static str = "floating";

    /// Registers a presentation under `key`, replacing one already registered there.
    pub fn register(
        &mut self,
        key: impl Into<String>,
        presentation: InspectorPresentation,
    ) -> &mut Self {
        let key = key.into();
        match self
            .entries
            .iter_mut()
            .find(|(existing, _)| *existing == key)
        {
            Some((_, existing)) => *existing = presentation,
            None => self.entries.push((key, presentation)),
        }
        self
    }

    /// Returns the presentation registered under `key`.
    pub fn get(&self, key: &str) -> Option<&InspectorPresentation> {
        self.entries
            .iter()
            .find(|(existing, _)| existing == key)
            .map(|(_, presentation)| presentation)
    }

    /// Every registered presentation with its key, in registration order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &InspectorPresentation)> {
        self.entries
            .iter()
            .map(|(key, presentation)| (key.as_str(), presentation))
    }
}

/// The key of the presentation the inspector shows.
///
/// [`SetPresentation`] changes it and switches a shown presentation. Changing it directly only
/// changes which presentation the next [`ToggleInspector`] shows.
#[derive(Resource, Clone, Debug, PartialEq, Eq)]
pub struct CurrentPresentation(String);

impl Default for CurrentPresentation {
    fn default() -> Self {
        Self::new(InspectorPresentations::OVERLAY)
    }
}

impl CurrentPresentation {
    /// Selects the presentation registered under `key`.
    pub fn new(key: impl Into<String>) -> Self {
        Self(key.into())
    }

    /// The key of the current presentation.
    pub fn key(&self) -> &str {
        &self.0
    }
}

/// Marker for the root entity of the spawned presentation, with the key it is registered under.
#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub struct InspectorPresentationRoot(String);

impl InspectorPresentationRoot {
    /// The key the presentation is registered under.
    pub fn key(&self) -> &str {
        &self.0
    }
}

/// Registers inspector presentations on an [`App`].
pub trait InspectorPresentationAppExt {
    /// Registers a presentation in [`InspectorPresentations`].
    fn register_inspector_presentation(
        &mut self,
        key: impl Into<String>,
        presentation: InspectorPresentation,
    ) -> &mut Self;
}

impl InspectorPresentationAppExt for App {
    fn register_inspector_presentation(
        &mut self,
        key: impl Into<String>,
        presentation: InspectorPresentation,
    ) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<InspectorPresentations>()
            .register(key, presentation);
        self
    }
}

/// The dock layouts of despawned presentations, by presentation key.
#[derive(Resource, Default)]
pub(crate) struct PresentationLayouts(pub(crate) HashMap<String, DockTree>);

#[derive(SystemParam)]
pub(crate) struct PresentationRoots<'w, 's> {
    roots: Query<
        'w,
        's,
        (
            Entity,
            &'static InspectorPresentationRoot,
            &'static mut Visibility,
        ),
    >,
    popups: Query<
        'w,
        's,
        (Entity, &'static Visibility),
        (With<MenuPopup>, Without<InspectorPresentationRoot>),
    >,
    docks: Query<'w, 's, (Entity, &'static DockTree), With<InspectorDock>>,
    context_menus: Query<'w, 's, Entity, (With<ContextMenu>, With<InspectorUi>)>,
    palettes: Query<'w, 's, Entity, With<CommandPalette>>,
    parents: Query<'w, 's, &'static ChildOf>,
    layouts: ResMut<'w, PresentationLayouts>,
    focus: Option<ResMut<'w, InputFocus>>,
    theme: ResMut<'w, UiTheme>,
    ui_camera: DefaultUiCamera<'w, 's>,
    presentations: Res<'w, InspectorPresentations>,
    commands: Commands<'w, 's>,
}

impl PresentationRoots<'_, '_> {
    fn under(&self, root: Entity, entity: Entity) -> bool {
        entity == root || self.parents.iter_ancestors(entity).any(|e| e == root)
    }

    fn clear_focus_under(&mut self, root: Entity) {
        let focused = self.focus.as_ref().and_then(|focus| focus.get());
        if focused.is_some_and(|focused| self.under(root, focused))
            && let Some(focus) = self.focus.as_mut()
        {
            focus.clear();
        }
    }

    pub(crate) fn is_shown(&self) -> bool {
        self.roots
            .iter()
            .any(|(.., visibility)| *visibility != Visibility::Hidden)
    }

    fn close_popups(&mut self) {
        for menu in &self.context_menus {
            self.commands.entity(menu).try_despawn();
        }
        let palettes: Vec<Entity> = self.palettes.iter().collect();
        for palette in palettes {
            self.clear_focus_under(palette);
            self.commands.entity(palette).try_despawn();
        }
    }

    pub(crate) fn hide(&mut self) {
        self.close_popups();
        let shown: Vec<Entity> = self
            .roots
            .iter()
            .filter(|(.., visibility)| **visibility != Visibility::Hidden)
            .map(|(root, ..)| root)
            .collect();
        for root in shown {
            if let Ok((.., mut visibility)) = self.roots.get_mut(root) {
                *visibility = Visibility::Hidden;
            }
            let popups: Vec<Entity> = self
                .popups
                .iter()
                .filter(|(popup, visibility)| {
                    **visibility != Visibility::Hidden && self.under(root, *popup)
                })
                .map(|(popup, _)| popup)
                .collect();
            for popup in popups {
                self.commands.trigger(MenuEvent {
                    source: popup,
                    action: MenuAction::CloseAll,
                });
            }
            self.clear_focus_under(root);
        }
    }

    fn despawn_all(&mut self) {
        self.close_popups();
        let roots: Vec<(Entity, String)> = self
            .roots
            .iter()
            .map(|(root, presentation, _)| (root, presentation.0.clone()))
            .collect();
        for (root, key) in roots {
            let layout = self
                .docks
                .iter()
                .find(|(dock, _)| self.under(root, *dock))
                .map(|(_, tree)| tree.clone());
            if let Some(layout) = layout
                && !self.layouts.0.contains_key(&key)
            {
                self.layouts.0.insert(key, layout);
            }
            self.clear_focus_under(root);
            self.commands.entity(root).despawn();
        }
    }

    fn spawn(&mut self, key: &str) -> bool {
        let Some(presentation) = self.presentations.get(key) else {
            warn!("No inspector presentation is registered under {key:?}");
            return false;
        };
        if self.theme.0.token_assignments.is_empty() {
            self.theme.0 = create_dark_theme();
        }
        if self.ui_camera.get().is_none() {
            warn!("The inspector renders through the default UI camera, but there is none.");
        }
        self.commands
            .spawn_scene(presentation.scene())
            .insert((InspectorPresentationRoot(key.to_string()), InspectorUi));
        true
    }

    pub(crate) fn show(&mut self, key: &str) -> bool {
        if let Some((.., mut visibility)) = self.roots.iter_mut().find(|(_, root, _)| root.0 == key)
        {
            *visibility = Visibility::Inherited;
            return true;
        }
        if self.presentations.get(key).is_none() {
            warn!("No inspector presentation is registered under {key:?}");
            return false;
        }
        self.despawn_all();
        self.spawn(key)
    }
}

pub(crate) fn toggle_presentation(
    In(_): In<ActionArgs>,
    current: Res<CurrentPresentation>,
    mut roots: PresentationRoots,
) -> ActionResult {
    if roots.is_shown() {
        roots.hide();
        return ActionResult::Finished;
    }
    if roots.show(current.key()) {
        ActionResult::Finished
    } else {
        ActionResult::Canceled
    }
}

pub(crate) fn set_presentation(
    In(args): In<ActionArgs>,
    mut current: ResMut<CurrentPresentation>,
    mut roots: PresentationRoots,
) -> ActionResult {
    let Some(key) = args.get_str("key") else {
        return ActionResult::Canceled;
    };
    if roots.presentations.get(key).is_none() {
        warn!("Unknown inspector presentation {key:?}");
        return ActionResult::Canceled;
    }
    if current.key() == key {
        return ActionResult::Canceled;
    }
    let shown = roots.is_shown();
    roots.despawn_all();
    if shown {
        roots.spawn(key);
    }
    current.0 = key.to_string();
    ActionResult::Finished
}

pub(crate) fn show_current_presentation(
    current: Res<CurrentPresentation>,
    mut roots: PresentationRoots,
) {
    if !roots.is_shown() {
        roots.show(current.key());
    }
}

/// Triggered when [`ResetLayout`] restores the default layout of the presentation under `key`.
///
/// A presentation that keeps a layout of its own, such as the positions of floating panels,
/// observes it to restore that layout.
#[derive(Event, Clone, Debug, PartialEq, Eq)]
pub struct InspectorLayoutReset {
    /// The key of the presentation whose layout was reset.
    pub key: String,
}

pub(crate) fn reset_layout(
    In(_): In<ActionArgs>,
    mut commands: Commands,
    current: Res<CurrentPresentation>,
    mut panels: ResMut<InspectorPanels>,
    mut layouts: ResMut<PresentationLayouts>,
    mut docks: Query<(Entity, &mut DockTree), With<InspectorDock>>,
    roots: Query<&InspectorPresentationRoot>,
    parents: Query<&ChildOf>,
) -> ActionResult {
    if !panels.closed.is_empty() {
        panels.closed.clear();
    }
    layouts.0.remove(current.key());
    let default = match inspector_dock_tree(&panels) {
        Ok(tree) => tree,
        Err(error) => {
            warn!("failed to build the default inspector layout: {error}");
            return ActionResult::Canceled;
        }
    };
    for (dock, mut tree) in &mut docks {
        let in_current = parents
            .iter_ancestors(dock)
            .filter_map(|ancestor| roots.get(ancestor).ok())
            .any(|root| root.key() == current.key());
        if in_current {
            *tree = default.clone();
        }
    }
    commands.trigger(InspectorLayoutReset {
        key: current.key().to_string(),
    });
    ActionResult::Finished
}

pub(crate) fn restore_dock_layouts(
    mut layouts: ResMut<PresentationLayouts>,
    panels: Res<InspectorPanels>,
    mut docks: Query<(Entity, &mut DockTree), Added<InspectorDock>>,
    roots: Query<&InspectorPresentationRoot>,
    parents: Query<&ChildOf>,
) -> bevy_ecs::error::Result {
    for (dock, mut tree) in &mut docks {
        let Some(root) = parents
            .iter_ancestors(dock)
            .find_map(|ancestor| roots.get(ancestor).ok())
        else {
            continue;
        };
        let Some(layout) = layouts.0.remove(root.key()) else {
            continue;
        };
        *tree = layout;
        follow_panels(&panels, &mut tree)?;
    }
    Ok(())
}

#[derive(Component, Clone, Default)]
pub(crate) struct PresentationMenu {
    entries: Vec<(String, String)>,
}

#[derive(Component, Clone, Default)]
pub(crate) struct PresentationMenuItem(pub(crate) String);

#[derive(Component, Clone, Default)]
pub(crate) struct PresentationMenuCheck(pub(crate) String);

/// A "View" menu listing the registered presentations, with a check mark on the current one.
///
/// Each entry runs [`SetPresentation`]. The menu button takes `variant`. The menu is hidden while
/// fewer than two presentations are registered.
pub fn presentation_menu(variant: ButtonVariant) -> impl Scene {
    bsn! {
        @FeathersMenu
        Children [
            @FeathersMenuButton {
                @caption: bsn! { @caption("View") },
            }
            variant
            --
            @FeathersMenuPopup
            PresentationMenu
        ]
    }
}

#[derive(Component, Clone, Default)]
pub(crate) struct PresentationCaption;

/// A dropdown that shows the current presentation's label and opens the list of presentations.
///
/// The list is the one of [`presentation_menu`], and each entry runs [`SetPresentation`].
pub fn presentation_dropdown() -> impl Scene {
    bsn! {
        @FeathersMenu
        Children [
            @FeathersMenuButton {
                @caption: bsn! { @caption("") PresentationCaption },
            }
            Node {
                flex_grow: 1.0,
            }
            --
            @FeathersMenuPopup
            PresentationMenu
        ]
    }
}

pub(crate) fn sync_presentation_captions(
    current: Res<CurrentPresentation>,
    presentations: Res<InspectorPresentations>,
    mut captions: Query<(&mut Text, Ref<PresentationCaption>)>,
) {
    let refresh = current.is_changed() || presentations.is_changed();
    let label = presentations
        .get(current.key())
        .map_or(current.key(), InspectorPresentation::label);
    for (mut text, caption) in &mut captions {
        if (refresh || caption.is_added()) && text.0 != label {
            text.0 = label.to_string();
        }
    }
}

pub(crate) fn build_presentation_menu(
    presentations: Res<InspectorPresentations>,
    mut menus: Query<(Entity, &mut PresentationMenu, &ChildOf)>,
    mut nodes: Query<&mut Node>,
    mut commands: Commands,
) {
    for (menu, mut built, parent) in &mut menus {
        if !(presentations.is_changed() || built.is_added()) {
            continue;
        }
        let entries: Vec<(String, String)> = presentations
            .iter()
            .map(|(key, presentation)| (key.to_string(), presentation.label().to_string()))
            .collect();
        let display = if entries.len() > 1 {
            Display::Flex
        } else {
            Display::None
        };
        if let Ok(mut node) = nodes.get_mut(parent.parent())
            && node.display != display
        {
            node.display = display;
        }
        if built.entries == entries {
            continue;
        }
        let items: Vec<_> = entries
            .iter()
            .map(|(key, label)| {
                check_menu_item(
                    label.clone(),
                    menu_icon(None, false),
                    PresentationMenuItem(key.clone()),
                    PresentationMenuCheck(key.clone()),
                    RunAction::new::<SetPresentation>().with_args(SetPresentation::args(key)),
                )
            })
            .collect();
        built.entries = entries;
        commands
            .entity(menu)
            .despawn_related::<Children>()
            .apply_scene(bsn! { Children [ {items} ] });
    }
}

pub(crate) fn sync_presentation_menu(
    current: Res<CurrentPresentation>,
    added: Query<(), Added<PresentationMenuItem>>,
    items: Query<(Entity, &PresentationMenuItem, Has<Checked>)>,
    mut checks: Query<(&PresentationMenuCheck, &mut Visibility)>,
    mut commands: Commands,
) {
    if !current.is_changed() && added.is_empty() {
        return;
    }
    for (item, PresentationMenuItem(key), checked) in &items {
        set_checked(&mut commands, item, checked, key == current.key());
    }
    for (PresentationMenuCheck(key), mut visibility) in &mut checks {
        visibility.set_if_neq(check_visibility(key == current.key()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        dock::inspector_dock,
        overlay::tests::{
            choose_item, close_panel, dock_tree, group_tabs, move_tab, open_popup, overlays,
            popup_is_open, press, row_count, shows, single, test_app, DETAILS, ENTITIES, RESOURCES,
        },
    };
    use bevy_ecs::name::Name;
    use bevy_editor_actions::{ActionError, EditorAction, EditorActions, EditorActionsWorldExt};
    use bevy_picking::Pickable;
    use bevy_ui::{percent, PositionType};

    const TEST_PRESENTATION: &str = "test";

    fn test_presentation() -> impl Scene {
        bsn! {
            Node {
                position_type: PositionType::Absolute,
                width: percent(100),
                height: percent(100),
            }
            Pickable::IGNORE
            Children [
                @inspector_dock()
                --
                @presentation_menu(ButtonVariant::Normal)
            ]
        }
    }

    fn with_test_presentation() -> App {
        let mut app = test_app();
        app.register_inspector_presentation(
            TEST_PRESENTATION,
            InspectorPresentation::new("Test", test_presentation),
        );
        app
    }

    fn roots(app: &mut App) -> Vec<(Entity, String, bool)> {
        let world = app.world_mut();
        world
            .query::<(Entity, &InspectorPresentationRoot, &Visibility)>()
            .iter(world)
            .map(|(entity, root, visibility)| {
                (
                    entity,
                    root.key().to_string(),
                    *visibility != Visibility::Hidden,
                )
            })
            .collect()
    }

    fn only_root(app: &mut App) -> (Entity, String, bool) {
        let roots = roots(app);
        assert_eq!(roots.len(), 1, "{roots:?}");
        roots[0].clone()
    }

    fn presentation_dock(app: &mut App) -> DockTree {
        let dock = single::<With<InspectorDock>>(app);
        app.world().get::<DockTree>(dock).unwrap().clone()
    }

    fn set_presentation(app: &mut App, key: &str) -> ActionResult {
        app.world_mut()
            .run_editor_action_by_id_with(SetPresentation::ID, SetPresentation::args(key))
            .unwrap()
    }

    fn current_presentation(app: &App) -> String {
        app.world()
            .resource::<CurrentPresentation>()
            .key()
            .to_string()
    }

    fn tabs_with(tree: &DockTree, panel: &str) -> Vec<String> {
        let (leaf, _) = tree.find_panel(panel).unwrap();
        tree.leaf(leaf)
            .unwrap()
            .tabs()
            .iter()
            .map(|tab| tab.panel.as_str().into())
            .collect()
    }

    #[test]
    fn the_overlay_is_the_registered_default_presentation() {
        let mut app = with_test_presentation();
        let presentations: Vec<(String, String)> = app
            .world()
            .resource::<InspectorPresentations>()
            .iter()
            .map(|(key, presentation)| (key.into(), presentation.label().into()))
            .collect();
        assert_eq!(
            presentations,
            [
                ("overlay".to_string(), "Overlay".to_string()),
                (TEST_PRESENTATION.to_string(), "Test".to_string()),
            ]
        );
        assert_eq!(current_presentation(&app), InspectorPresentations::OVERLAY);
        assert!(app
            .world()
            .resource::<EditorActions>()
            .contains(SetPresentation::ID));
        press(&mut app);
        let (root, key, shown) = only_root(&mut app);
        assert_eq!(key, InspectorPresentations::OVERLAY);
        assert!(shown);
        assert_eq!(overlays(&mut app), [root]);
    }

    #[test]
    fn setting_an_unknown_presentation_is_canceled() {
        let mut app = with_test_presentation();
        press(&mut app);
        assert_eq!(
            set_presentation(&mut app, "missing"),
            ActionResult::Canceled
        );
        assert_eq!(current_presentation(&app), InspectorPresentations::OVERLAY);
        assert_eq!(only_root(&mut app).1, InspectorPresentations::OVERLAY);
        let result = app.world_mut().run_editor_action::<SetPresentation>();
        assert!(matches!(result, Err(ActionError::Argument { .. })));
    }

    #[test]
    fn switching_while_shown_replaces_the_root_in_the_same_frame() {
        let mut app = with_test_presentation();
        press(&mut app);
        let overlay = overlays(&mut app)[0];
        assert_eq!(
            set_presentation(&mut app, TEST_PRESENTATION),
            ActionResult::Finished
        );
        let (root, key, shown) = only_root(&mut app);
        assert_eq!(key, TEST_PRESENTATION);
        assert!(shown);
        assert!(app.world().get_entity(overlay).is_err());
        assert!(app.world().get::<InspectorUi>(root).is_some());
        assert_eq!(current_presentation(&app), TEST_PRESENTATION);
        app.update();
        assert!(shows(&mut app, ENTITIES));

        set_presentation(&mut app, InspectorPresentations::OVERLAY);
        assert_eq!(only_root(&mut app).1, InspectorPresentations::OVERLAY);
        assert_eq!(
            set_presentation(&mut app, InspectorPresentations::OVERLAY),
            ActionResult::Canceled
        );

        press(&mut app);
        let (_, key, shown) = only_root(&mut app);
        assert_eq!(key, InspectorPresentations::OVERLAY);
        assert!(!shown);
        assert!(!shows(&mut app, ENTITIES));
    }

    #[test]
    fn switching_while_hidden_changes_what_the_toggle_shows() {
        let mut app = with_test_presentation();
        press(&mut app);
        press(&mut app);
        assert_eq!(
            set_presentation(&mut app, TEST_PRESENTATION),
            ActionResult::Finished
        );
        app.update();
        assert!(roots(&mut app).is_empty());

        press(&mut app);
        let (_, key, shown) = only_root(&mut app);
        assert_eq!(key, TEST_PRESENTATION);
        assert!(shown);
        assert!(shows(&mut app, ENTITIES));
    }

    #[test]
    fn the_current_presentation_can_be_shown_at_startup() {
        let mut app = with_test_presentation();
        app.insert_resource(CurrentPresentation::new(TEST_PRESENTATION));
        app.add_systems(PostStartup, show_current_presentation);
        app.update();
        assert_eq!(only_root(&mut app).1, TEST_PRESENTATION);
        press(&mut app);
        assert!(!only_root(&mut app).2);
    }

    #[test]
    fn the_visible_presentation_has_entity_rows_after_a_switch() {
        let mut app = with_test_presentation();
        let subject = app.world_mut().spawn(Name::new("Subject")).id();
        press(&mut app);
        assert_eq!(row_count(&mut app, subject), 1);

        set_presentation(&mut app, TEST_PRESENTATION);
        app.update();
        assert_eq!(row_count(&mut app, subject), 1);

        set_presentation(&mut app, InspectorPresentations::OVERLAY);
        app.update();
        assert_eq!(row_count(&mut app, subject), 1);
        assert!(shows(&mut app, ENTITIES));
    }

    #[test]
    fn a_moved_tab_stays_where_it_was_after_switching_away_and_back() {
        let mut app = with_test_presentation();
        press(&mut app);
        let (left, _) = dock_tree(&mut app).find_panel(ENTITIES).unwrap();
        move_tab(&mut app, DETAILS, left);
        let (tabs, active) = group_tabs(&mut app, ENTITIES);
        assert_eq!(tabs, [ENTITIES, RESOURCES, DETAILS]);

        set_presentation(&mut app, TEST_PRESENTATION);
        app.update();
        let tree = presentation_dock(&mut app);
        assert_eq!(tabs_with(&tree, ENTITIES), [ENTITIES, RESOURCES]);
        assert_eq!(tabs_with(&tree, DETAILS), [DETAILS]);
        close_panel(&mut app, RESOURCES);

        set_presentation(&mut app, InspectorPresentations::OVERLAY);
        app.update();
        assert_eq!(
            group_tabs(&mut app, ENTITIES),
            (vec![ENTITIES.to_string(), DETAILS.to_string()], active)
        );
        assert_eq!(dock_tree(&mut app).leaves().count(), 2);
        assert!(shows(&mut app, DETAILS));

        set_presentation(&mut app, TEST_PRESENTATION);
        app.update();
        let tree = presentation_dock(&mut app);
        assert_eq!(tabs_with(&tree, ENTITIES), [ENTITIES]);
        assert_eq!(tabs_with(&tree, DETAILS), [DETAILS]);
    }

    #[test]
    fn a_presentation_first_shown_after_a_panel_closed_is_built_without_it() {
        let mut app = with_test_presentation();
        press(&mut app);
        close_panel(&mut app, DETAILS);
        set_presentation(&mut app, TEST_PRESENTATION);
        app.update();
        let tree = presentation_dock(&mut app);
        assert!(tree.find_panel(DETAILS).is_none());
        assert!(tree.find_panel(ENTITIES).is_some());
    }

    fn view_entries(app: &mut App) -> Vec<(String, String, bool)> {
        let menu = single::<With<PresentationMenu>>(app);
        let world = app.world_mut();
        let items: Vec<Entity> = world.get::<Children>(menu).unwrap().to_vec();
        items
            .into_iter()
            .map(|item| {
                let PresentationMenuItem(key) = world.get::<PresentationMenuItem>(item).unwrap();
                let checked = world.get::<Checked>(item).is_some();
                let mut label = None;
                let mut stack = vec![item];
                while let Some(entity) = stack.pop() {
                    if let Some(check) = world.get::<PresentationMenuCheck>(entity) {
                        assert_eq!(&check.0, key);
                        assert_eq!(
                            world.get::<Visibility>(entity) == Some(&Visibility::Inherited),
                            checked
                        );
                    }
                    if let Some(text) = world.get::<Text>(entity) {
                        label = Some(text.0.clone());
                    }
                    stack.extend(world.get::<Children>(entity).into_iter().flatten());
                }
                (key.clone(), label.unwrap(), checked)
            })
            .collect()
    }

    fn view_item(app: &mut App, key: &str) -> Entity {
        let world = app.world_mut();
        world
            .query::<(Entity, &PresentationMenuItem)>()
            .iter(world)
            .find(|(_, item)| item.0 == key)
            .unwrap()
            .0
    }

    fn view_menu_display(app: &mut App) -> Display {
        let menu = single::<With<PresentationMenu>>(app);
        let world = app.world();
        let parent = world.get::<ChildOf>(menu).unwrap().parent();
        world.get::<Node>(parent).unwrap().display
    }

    #[test]
    fn the_view_menu_is_hidden_without_the_floating_presentation_until_another_is_registered() {
        let mut app = test_app();
        press(&mut app);
        app.update();
        assert_eq!(view_menu_display(&mut app), Display::None);

        app.register_inspector_presentation(
            TEST_PRESENTATION,
            InspectorPresentation::new("Test", test_presentation),
        );
        app.update();
        assert_eq!(view_menu_display(&mut app), Display::Flex);
    }

    #[test]
    fn the_view_menu_lists_the_overlay_and_floating_when_both_are_added() {
        let mut app = test_app();
        crate::floating::tests::add_floating(&mut app);
        press(&mut app);
        app.update();
        assert_eq!(view_menu_display(&mut app), Display::Flex);
        assert_eq!(
            view_entries(&mut app),
            [
                ("overlay".to_string(), "Overlay".to_string(), true),
                ("floating".to_string(), "Floating".to_string(), false),
            ]
        );

        set_presentation(&mut app, InspectorPresentations::FLOATING);
        app.update();
        assert_eq!(view_menu_display(&mut app), Display::Flex);
        assert_eq!(
            view_entries(&mut app),
            [
                ("overlay".to_string(), "Overlay".to_string(), false),
                ("floating".to_string(), "Floating".to_string(), true),
            ]
        );
    }

    #[test]
    fn choosing_from_the_view_menu_switches_and_leaves_no_stale_focus_or_popup() {
        let mut app = with_test_presentation();
        press(&mut app);
        assert_eq!(
            view_entries(&mut app),
            [
                ("overlay".to_string(), "Overlay".to_string(), true),
                (TEST_PRESENTATION.to_string(), "Test".to_string(), false),
            ]
        );
        let item = view_item(&mut app, TEST_PRESENTATION);
        assert_eq!(
            app.world().get::<RunAction>(item),
            Some(
                &RunAction::new::<SetPresentation>()
                    .with_args(SetPresentation::args(TEST_PRESENTATION))
            )
        );

        open_popup::<PresentationMenu>(&mut app);
        choose_item(&mut app, item);
        app.update();
        assert_eq!(current_presentation(&app), TEST_PRESENTATION);
        let (root, key, shown) = only_root(&mut app);
        assert_eq!(key, TEST_PRESENTATION);
        assert!(shown);
        assert!(!popup_is_open::<PresentationMenu>(&mut app));
        let menu = single::<With<PresentationMenu>>(&mut app);
        assert!(app.world().get::<ChildOf>(menu).is_some_and(|parent| app
            .world()
            .get::<ChildOf>(parent.parent())
            .map(ChildOf::parent)
            == Some(root)));
        if let Some(focused) = app.world().resource::<InputFocus>().get() {
            assert!(app.world().get_entity(focused).is_ok());
            let world = app.world();
            let under_root = core::iter::successors(Some(focused), |&entity| {
                world.get::<ChildOf>(entity).map(ChildOf::parent)
            })
            .any(|ancestor| ancestor == root);
            assert!(under_root);
        }
        assert_eq!(
            view_entries(&mut app),
            [
                ("overlay".to_string(), "Overlay".to_string(), false),
                (TEST_PRESENTATION.to_string(), "Test".to_string(), true),
            ]
        );
    }
}
