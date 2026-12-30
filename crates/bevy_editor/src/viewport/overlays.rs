//! What the viewports draw over the scene, and which of it is shown.

use alloc::{format, string::String, vec::Vec};

use bevy_app::App;
use bevy_ecs::{
    change_detection::{DetectChanges, Ref},
    component::Component,
    entity::Entity,
    hierarchy::Children,
    reflect::ReflectResource,
    resource::Resource,
    system::{Commands, InRef, Query, Res, ResMut},
};
use bevy_operations::{
    args::OperationArgs,
    operation::{
        AvailabilitySystem, Operation, OperationOutcome, OperationParam, OperationSystem,
        ReasonSystem,
    },
    palette::{OperationPaletteAppExt, PaletteEntry},
    run::OperationsAppExt,
};
use bevy_reflect::{std_traits::ReflectDefault, Reflect};
use bevy_scene::prelude::*;
#[cfg(feature = "bevy_settings")]
use bevy_settings::{ReflectSettingsGroup, SettingsGroup};

use super::{
    operations::{viewport_not_shown, viewport_shown, NO_VIEWPORT},
    tools::{item, ToolChoice},
    EditorViewportCamera,
};
use crate::{EditorMenuAppExt, EditorMenuEntry, ScenePaneMenus};

/// Which overlays the viewports show. Overlays are drawn over the scene and are not part of it, such
/// as the handles. Add one with [`EditorOverlayAppExt`].
///
/// It is saved between runs with the `bevy_settings` feature and `SettingsPlugin`.
#[derive(Resource, Reflect, Clone, Debug, PartialEq, Eq)]
#[reflect(Resource, Default, Clone, Debug, PartialEq)]
#[cfg_attr(feature = "bevy_settings", derive(SettingsGroup))]
#[cfg_attr(feature = "bevy_settings", reflect(SettingsGroup))]
#[cfg_attr(
    feature = "bevy_settings",
    settings_group(group = "overlays", file = "editor")
)]
pub struct EditorOverlays {
    /// Shows the overlays when `true`, the default, and none of them otherwise.
    pub shown: bool,
    /// The keys of the overlays that are not shown.
    pub hidden: Vec<String>,
}

impl Default for EditorOverlays {
    fn default() -> Self {
        Self {
            shown: true,
            hidden: Vec::new(),
        }
    }
}

impl EditorOverlays {
    /// The key of the shapes for entities that draw nothing, see
    /// [`EditorMarkerAppExt`](super::EditorMarkerAppExt).
    pub const MARKERS: &'static str = "editor.markers";
    /// The key of the boxes around the selected entities.
    pub const OUTLINES: &'static str = "editor.outlines";
    /// The key of the handles on the selected entities.
    pub const HANDLES: &'static str = "editor.handles";

    /// Whether the overlay `key` is shown.
    pub fn is_shown(&self, key: &str) -> bool {
        self.shown && self.is_chosen(key)
    }

    /// Whether the overlay `key` is shown while the overlays are.
    pub(super) fn is_chosen(&self, key: &str) -> bool {
        self.hidden.iter().all(|hidden| hidden != key)
    }
}

struct Overlay {
    key: &'static str,
    label: &'static str,
}

/// The overlays that have an entry in the menu.
#[derive(Resource, Default)]
pub(super) struct RegisteredOverlays(Vec<Overlay>);

impl RegisteredOverlays {
    fn contains(&self, key: &str) -> bool {
        self.0.iter().any(|overlay| overlay.key == key)
    }
}

/// Registers what is drawn over the scene in viewports.
pub trait EditorOverlayAppExt {
    /// Adds `label` to the menu with the overlays. Draw the overlay only while
    /// [`EditorOverlays::is_shown`] says so for `key`. It is shown until somebody hides it.
    fn register_viewport_overlay(&mut self, key: &'static str, label: &'static str) -> &mut Self;
}

impl EditorOverlayAppExt for App {
    fn register_viewport_overlay(&mut self, key: &'static str, label: &'static str) -> &mut Self {
        let world = self.world_mut();
        let mut overlays = world.get_resource_or_init::<RegisteredOverlays>();
        match overlays.0.iter_mut().find(|overlay| overlay.key == key) {
            Some(overlay) => {
                overlay.label = label;
                self
            }
            None => {
                overlays.0.push(Overlay { key, label });
                self.add_palette_entry(
                    PaletteEntry::of::<ToggleOverlay>(format!("Toggle Overlay: {label}"))
                        .with_args(ToggleOverlay::args(key)),
                )
            }
        }
    }
}

/// Shows or hides all overlays, see [`EditorOverlays`].
pub struct ToggleOverlays;

impl Operation for ToggleOverlays {
    const ID: &'static str = "editor.viewport.toggle_overlays";
    const LABEL: &'static str = "Toggle Overlays";
    const DESCRIPTION: &'static str = "Shows or hides what is drawn over the scene";

    fn system() -> OperationSystem {
        OperationSystem::new(
            |_: InRef<OperationArgs>, mut overlays: ResMut<EditorOverlays>| {
                overlays.shown = !overlays.shown;
                OperationOutcome::Finished
            },
        )
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(viewport_shown())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(viewport_not_shown())
    }
}

/// Shows or hides one of the [`EditorOverlays`].
pub struct ToggleOverlay;

impl ToggleOverlay {
    /// The arguments for the overlay `key`.
    pub fn args(key: &str) -> OperationArgs {
        OperationArgs::new().with("overlay", String::from(key))
    }
}

impl Operation for ToggleOverlay {
    const ID: &'static str = "editor.viewport.toggle_overlay";
    const LABEL: &'static str = "Toggle Overlay";
    const DESCRIPTION: &'static str = "Shows or hides one kind of what is drawn over the scene";
    const PARAMETERS: &'static [OperationParam] = &[OperationParam::new::<String>(
        "overlay",
        "The key of the overlay",
    )];

    fn system() -> OperationSystem {
        OperationSystem::new(
            |InRef(args): InRef<OperationArgs>, mut overlays: ResMut<EditorOverlays>| {
                let key = args.required::<String>("overlay");
                if overlays.is_chosen(key) {
                    overlays.hidden.push(key.clone());
                } else {
                    overlays.hidden.retain(|hidden| hidden != key);
                }
                OperationOutcome::Finished
            },
        )
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |InRef(args): InRef<OperationArgs>,
             cameras: Query<&EditorViewportCamera>,
             registered: Res<RegisteredOverlays>,
             overlays: Res<EditorOverlays>| {
                overlay_problem(args, &cameras, &registered, &overlays).is_none()
            },
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |InRef(args): InRef<OperationArgs>,
             cameras: Query<&EditorViewportCamera>,
             registered: Res<RegisteredOverlays>,
             overlays: Res<EditorOverlays>| {
                overlay_problem(args, &cameras, &registered, &overlays)
            },
        ))
    }
}

fn overlay_problem(
    args: &OperationArgs,
    cameras: &Query<&EditorViewportCamera>,
    registered: &RegisteredOverlays,
    overlays: &EditorOverlays,
) -> Option<String> {
    let key = args.get::<String>("overlay");
    if let Some(key) = key.filter(|key| !registered.contains(key)) {
        let known = registered.0.iter().map(|overlay| overlay.key);
        let known = known.collect::<Vec<_>>().join(", ");
        return Some(format!("There is no overlay {key}, only {known}"));
    }
    if cameras.is_empty() {
        return Some(NO_VIEWPORT.into());
    }
    (!overlays.shown).then(|| "The overlays are hidden".into())
}

pub(super) fn add_overlays(app: &mut App) {
    app.init_resource::<EditorOverlays>()
        .register_type::<EditorOverlays>()
        .register_operation::<ToggleOverlays>()
        .register_operation::<ToggleOverlay>()
        .register_viewport_overlay(EditorOverlays::MARKERS, "Lights, Cameras and Empties")
        .register_viewport_overlay(EditorOverlays::OUTLINES, "Selection Outlines")
        .register_viewport_overlay(EditorOverlays::HANDLES, "Handles")
        .add_scene_pane_menu_entry(
            ScenePaneMenus::VIEW,
            EditorMenuEntry::operation::<ToggleOverlays>(),
        );
    #[cfg(feature = "bevy_settings")]
    super::save_on_change::<EditorOverlays>(app);
}

/// The popup with an entry for each overlay.
#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct OverlayMenu;

pub(super) fn fill_overlay_menus(
    registered: Res<RegisteredOverlays>,
    menus: Query<(Entity, Ref<OverlayMenu>)>,
    mut commands: Commands,
) {
    for (menu, marker) in &menus {
        if !registered.is_changed() && !marker.is_added() {
            continue;
        }
        let items = registered.0.iter().map(|overlay| {
            let args = ToggleOverlay::args(overlay.key);
            item::<ToggleOverlay>(overlay.label, ToolChoice::Overlay(overlay.key), args)
        });
        commands
            .entity(menu)
            .despawn_children()
            .queue_spawn_related_scenes::<Children>(items.collect::<Vec<_>>());
    }
}
