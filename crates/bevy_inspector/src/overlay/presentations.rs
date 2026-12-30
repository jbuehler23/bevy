use alloc::{boxed::Box, string::String, sync::Arc, vec::Vec};

use bevy_app::{App, PostUpdate, Update};
use bevy_ecs::{
    change_detection::{DetectChanges, Ref},
    component::Component,
    entity::Entity,
    hierarchy::Children,
    query::{Added, Has, With},
    reflect::ReflectResource,
    resource::Resource,
    schedule::IntoScheduleConfigs,
    system::{Commands, Query, Res},
};
use bevy_feathers::{
    controls::{FeathersMenu, FeathersMenuButton, FeathersMenuPopup},
    display::caption,
    font_styles::InheritableFont,
};
use bevy_log::warn;
use bevy_operations::ui::RunOperation;
use bevy_picking::Pickable;
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_scene::prelude::*;
use bevy_text::FontSize;
use bevy_ui::{widget::Text, Checked, FlexDirection, Node, UiSystems, Val};
use bevy_ui_widgets::DockSystems;

use super::OverlayDock;
use crate::{
    operations::SetPresentation,
    pane_header::{InspectorCenterBody, InspectorCenterHeader},
    panel_menu::{check_menu_item, menu_icon, set_checked},
};

/// How the inspector overlay presents its panels, switched from the View menu of the overlay's
/// toolbar. Panels keep their state when it changes.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq, Reflect)]
#[reflect(Resource, Debug, Default, Clone, PartialEq)]
pub enum InspectorPresentation {
    /// Tabs of a dock that fills the window, with the app showing through the middle group.
    #[default]
    Docked,
    /// A box for each panel over the app, moved by its title bar and resized from its edges.
    Floating,
    /// The dock, without the overlay's toolbar, between the rows of the presentation registered
    /// under this key in [`InspectorPresentations`]. While none is, it shows the dock alone.
    Registered(&'static str),
}

impl InspectorPresentation {
    /// The key that names the presentation in [`SetPresentation`]: `"docked"`, `"floating"` or
    /// the key it is registered under.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Docked => "docked",
            Self::Floating => "floating",
            Self::Registered(key) => key,
        }
    }
}

type SceneFn = Arc<dyn Fn() -> Box<dyn Scene> + Send + Sync>;

/// A presentation of the inspector overlay made of rows above and below its dock, such as the menu
/// bar and status bar of an editor.
#[derive(Clone)]
pub struct RegisteredPresentation {
    label: String,
    above: Option<SceneFn>,
    below: Option<SceneFn>,
    center_header: Option<InspectorCenterHeader>,
    center_body: Option<InspectorCenterBody>,
}

impl RegisteredPresentation {
    /// Creates a presentation listed as `label` that shows only the dock.
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            above: None,
            below: None,
            center_header: None,
            center_body: None,
        }
    }

    /// Shows `scene` above the dock, across the width of the overlay.
    pub fn with_above<S: Scene>(mut self, scene: impl Fn() -> S + Send + Sync + 'static) -> Self {
        self.above = Some(Arc::new(move || Box::new(scene())));
        self
    }

    /// Shows `scene` below the dock, across the width of the overlay.
    pub fn with_below<S: Scene>(mut self, scene: impl Fn() -> S + Send + Sync + 'static) -> Self {
        self.below = Some(Arc::new(move || Box::new(scene())));
        self
    }

    /// Shows `header` at the top of the group that shows the app.
    pub fn with_center_header(mut self, header: InspectorCenterHeader) -> Self {
        self.center_header = Some(header);
        self
    }

    /// Shows `body` in the group that shows the app, below its header.
    pub fn with_center_body(mut self, body: InspectorCenterBody) -> Self {
        self.center_body = Some(body);
        self
    }

    /// The name shown in the View menu.
    pub fn label(&self) -> &str {
        &self.label
    }
}

/// The presentations registered next to the overlay's own [`Docked`](InspectorPresentation::Docked)
/// and [`Floating`](InspectorPresentation::Floating), in registration order.
#[derive(Resource, Default)]
pub struct InspectorPresentations {
    registered: Vec<(&'static str, RegisteredPresentation)>,
}

impl InspectorPresentations {
    /// Registers `presentation` under `key`, replacing the one registered there. The keys of the
    /// overlay's own presentations are taken.
    pub fn register(
        &mut self,
        key: &'static str,
        presentation: RegisteredPresentation,
    ) -> &mut Self {
        if [
            InspectorPresentation::Docked,
            InspectorPresentation::Floating,
        ]
        .iter()
        .any(|own| own.key() == key)
        {
            warn!("No inspector presentation can be registered under `{key}`.");
            return self;
        }
        match self.registered.iter_mut().find(|(known, _)| *known == key) {
            Some((_, registered)) => *registered = presentation,
            None => self.registered.push((key, presentation)),
        }
        self
    }

    /// The presentation registered under `key`.
    pub fn get(&self, key: &str) -> Option<&RegisteredPresentation> {
        self.registered
            .iter()
            .find(|(known, _)| *known == key)
            .map(|(_, presentation)| presentation)
    }

    /// Replaces the presentation registered under `key` with the one `change` makes of it. Does
    /// nothing if there is none.
    pub fn update(
        &mut self,
        key: &str,
        change: impl FnOnce(RegisteredPresentation) -> RegisteredPresentation,
    ) -> &mut Self {
        if let Some((_, registered)) = self.registered.iter_mut().find(|(known, _)| *known == key) {
            *registered = change(registered.clone());
        }
        self
    }

    /// Every presentation with its label, starting with the overlay's own.
    pub fn iter(&self) -> impl Iterator<Item = (InspectorPresentation, &str)> {
        [
            (InspectorPresentation::Docked, "Docked"),
            (InspectorPresentation::Floating, "Floating"),
        ]
        .into_iter()
        .chain(self.registered.iter().map(|(key, presentation)| {
            (
                InspectorPresentation::Registered(key),
                presentation.label.as_str(),
            )
        }))
    }

    /// The presentation with this [`key`](InspectorPresentation::key), if there is one.
    pub fn find(&self, key: &str) -> Option<InspectorPresentation> {
        self.iter()
            .map(|(presentation, _)| presentation)
            .find(|presentation| presentation.key() == key)
    }
}

/// Registers presentations of the inspector overlay on an [`App`].
pub trait InspectorPresentationAppExt {
    /// Registers `presentation` in [`InspectorPresentations`] under `key`.
    fn register_inspector_presentation(
        &mut self,
        key: &'static str,
        presentation: RegisteredPresentation,
    ) -> &mut Self;
}

impl InspectorPresentationAppExt for App {
    fn register_inspector_presentation(
        &mut self,
        key: &'static str,
        presentation: RegisteredPresentation,
    ) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<InspectorPresentations>()
            .register(key, presentation);
        self
    }
}

pub(super) fn add_presentations(app: &mut App) {
    app.init_resource::<InspectorPresentation>()
        .init_resource::<InspectorPresentations>()
        .add_systems(
            Update,
            (build_presentation_menus, sync_presentation_menus).chain(),
        )
        .add_systems(
            PostUpdate,
            (
                build_presentation_rows.before(DockSystems::Structure),
                sync_presentation_captions.before(UiSystems::Prepare),
            ),
        );
}

#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum PresentationRows {
    #[default]
    Above,
    Below,
}

pub(super) fn presentation_rows(rows: PresentationRows) -> impl Scene {
    bsn! {
        rows
        Node {
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
        }
        Pickable::IGNORE
    }
}

fn build_presentation_rows(
    presentation: Res<InspectorPresentation>,
    presentations: Res<InspectorPresentations>,
    rows: Query<(Entity, Ref<PresentationRows>)>,
    docks: Query<(Entity, Has<InspectorCenterHeader>, Has<InspectorCenterBody>), With<OverlayDock>>,
    mut commands: Commands,
) {
    let refresh = presentation.is_changed() || presentations.is_changed();
    if !(refresh || rows.iter().any(|(_, rows)| rows.is_added())) {
        return;
    }
    let shown = match *presentation {
        InspectorPresentation::Registered(key) => presentations.get(key),
        _ => None,
    };
    for (container, rows) in &rows {
        let scene = shown.and_then(|shown| match *rows {
            PresentationRows::Above => shown.above.as_ref(),
            PresentationRows::Below => shown.below.as_ref(),
        });
        let mut container = commands.entity(container);
        container.despawn_related::<Children>();
        if let Some(scene) = scene {
            let scene = scene();
            container.apply_scene(bsn! { Children [ @{scene} ] });
        }
    }
    let header = shown.and_then(|shown| shown.center_header.as_ref());
    let body = shown.and_then(|shown| shown.center_body.as_ref());
    for (dock, has_header, has_body) in &docks {
        match header {
            Some(header) => {
                commands.entity(dock).insert(header.clone());
            }
            None if has_header => {
                commands.entity(dock).remove::<InspectorCenterHeader>();
            }
            None => {}
        }
        match body {
            Some(body) => {
                commands.entity(dock).insert(body.clone());
            }
            None if has_body => {
                commands.entity(dock).remove::<InspectorCenterBody>();
            }
            None => {}
        }
    }
}

#[derive(Component, Clone, Default)]
pub(super) struct PresentationMenu {
    entries: Vec<(InspectorPresentation, String)>,
}

#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct PresentationMenuItem(pub(super) InspectorPresentation);

#[derive(Component, Clone, Default)]
struct PresentationCaption;

pub(super) fn presentation_menu() -> impl Scene {
    bsn! {
        @FeathersMenu
        Children [
            @FeathersMenuButton {
                @caption: bsn! { @caption("View") },
            }
            --
            @FeathersMenuPopup
            PresentationMenu
        ]
    }
}

/// A dropdown that shows the label of the current [`InspectorPresentation`] and lists them all.
///
/// Each entry runs [`SetPresentation`]. The button has the given `height` and `font_size`.
pub fn presentation_dropdown(height: Val, font_size: FontSize) -> impl Scene {
    bsn! {
        @FeathersMenu
        Node { height: {height} }
        Children [
            @FeathersMenuButton {
                @caption: bsn! { @caption("") PresentationCaption },
            }
            Node {
                flex_grow: 1.0,
                height: {height},
            }
            InheritableFont {
                font_size: {font_size},
            }
            --
            @FeathersMenuPopup
            PresentationMenu
        ]
    }
}

fn sync_presentation_captions(
    current: Res<InspectorPresentation>,
    presentations: Res<InspectorPresentations>,
    mut captions: Query<(&mut Text, Ref<PresentationCaption>)>,
) {
    let refresh = current.is_changed() || presentations.is_changed();
    for (mut text, caption) in &mut captions {
        if !(refresh || caption.is_added()) {
            continue;
        }
        let label = presentations
            .iter()
            .find(|(presentation, _)| presentation == &*current)
            .map_or(current.key(), |(_, label)| label);
        if text.0 != label {
            text.0 = label.into();
        }
    }
}

fn build_presentation_menus(
    presentations: Res<InspectorPresentations>,
    mut menus: Query<(Entity, &mut PresentationMenu)>,
    mut commands: Commands,
) {
    for (menu, mut built) in &mut menus {
        if !(presentations.is_changed() || built.is_added()) {
            continue;
        }
        let entries: Vec<(InspectorPresentation, String)> = presentations
            .iter()
            .map(|(presentation, label)| (presentation, label.into()))
            .collect();
        if built.entries == entries {
            continue;
        }
        let items: Vec<_> = entries
            .iter()
            .map(|(presentation, label)| {
                check_menu_item(
                    label.clone(),
                    menu_icon(None, false),
                    PresentationMenuItem(*presentation),
                    RunOperation::new::<SetPresentation>()
                        .with_args(SetPresentation::args(*presentation)),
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

fn sync_presentation_menus(
    current: Res<InspectorPresentation>,
    added: Query<(), Added<PresentationMenuItem>>,
    items: Query<(Entity, &PresentationMenuItem, Has<Checked>)>,
    mut commands: Commands,
) {
    if !current.is_changed() && added.is_empty() {
        return;
    }
    for (item, PresentationMenuItem(shows), checked) in &items {
        set_checked(&mut commands, item, checked, shows == &*current);
    }
}

#[cfg(test)]
mod tests {
    use alloc::{string::ToString, vec::Vec};

    use bevy_ecs::hierarchy::ChildOf;
    use bevy_ui::Display;

    use super::*;
    use crate::{
        overlay::{
            tests::{press, run, single, test_app},
            InspectorOverlay, OverlayToolbar,
        },
        pane_header::CenterHeaderRow,
    };

    #[derive(Component, Clone, Default)]
    struct Row(&'static str);

    fn register(app: &mut App) {
        app.register_inspector_presentation(
            "custom",
            RegisteredPresentation::new("Custom")
                .with_above(|| bsn! { Node Row("above") })
                .with_below(|| bsn! { Node Row("below") })
                .with_center_header(InspectorCenterHeader::new(|| bsn! { Node Row("center") })),
        );
    }

    fn rows(app: &mut App) -> Vec<&'static str> {
        let world = app.world_mut();
        let mut rows: Vec<_> = world.query::<&Row>().iter(world).map(|row| row.0).collect();
        rows.sort();
        rows
    }

    fn display<F: bevy_ecs::query::QueryFilter>(app: &mut App) -> Display {
        let entity = single::<F>(app);
        app.world().get::<Node>(entity).unwrap().display
    }

    #[test]
    fn a_registered_presentation_puts_its_rows_around_the_shared_dock() {
        let mut app = test_app();
        register(&mut app);
        press(&mut app);
        let dock = single::<With<OverlayDock>>(&mut app);
        assert!(rows(&mut app).is_empty());

        let custom = InspectorPresentation::Registered("custom");
        run::<SetPresentation>(&mut app, SetPresentation::args(custom));
        assert_eq!(rows(&mut app), ["above", "below", "center"]);
        assert_eq!(single::<With<OverlayDock>>(&mut app), dock);
        assert_eq!(display::<With<OverlayDock>>(&mut app), Display::Flex);
        assert_eq!(display::<With<OverlayToolbar>>(&mut app), Display::None);

        let root = single::<With<InspectorOverlay>>(&mut app);
        let world = app.world();
        let children = world.get::<Children>(root).unwrap();
        let holds = |index: usize, row: &str| {
            world
                .get::<Children>(children[index])
                .is_some_and(|rows| world.get::<Row>(rows[0]).unwrap().0 == row)
        };
        assert!(holds(0, "above"));
        assert_eq!(children[1], dock);
        assert!(holds(2, "below"));

        run::<SetPresentation>(
            &mut app,
            SetPresentation::args(InspectorPresentation::Docked),
        );
        assert!(rows(&mut app).is_empty());
        assert_eq!(display::<With<OverlayToolbar>>(&mut app), Display::Flex);
        let world = app.world_mut();
        assert!(world
            .query::<&CenterHeaderRow>()
            .iter(world)
            .next()
            .is_none());
        assert_eq!(world.get::<ChildOf>(dock).unwrap().parent(), root);
    }

    #[test]
    fn the_view_menu_lists_presentations_registered_later() {
        let mut app = test_app();
        press(&mut app);
        app.update();
        register(&mut app);
        app.update();
        let world = app.world_mut();
        let mut keys: Vec<_> = world
            .query::<&PresentationMenuItem>()
            .iter(world)
            .map(|item| item.0.key())
            .collect();
        keys.sort();
        assert_eq!(keys, ["custom", "docked", "floating"]);
    }

    #[test]
    fn the_keys_of_the_own_presentations_cannot_be_registered() {
        let mut presentations = InspectorPresentations::default();
        presentations.register("docked", RegisteredPresentation::new("Other"));
        let listed: Vec<_> = presentations
            .iter()
            .map(|(_, label)| label.to_string())
            .collect();
        assert_eq!(listed, ["Docked", "Floating"]);
    }
}
