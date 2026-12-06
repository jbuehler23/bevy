#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(
    html_logo_url = "https://bevy.org/assets/icon.png",
    html_favicon_url = "https://bevy.org/assets/icon.png"
)]

//! An editor presentation of the inspector: rows such as a menu bar above the inspector's panels
//! in a dock, and rows such as a status bar below it.
//!
//! [`EditorPlugin`] registers the presentation [`EditorPlugin::KEY`] with the inspector. The
//! inspector's presentation list or the `inspector.presentation.set` operation switches to it, and the
//! inspector's toggle key shows and hides it. To start with it, set the `presentation` of
//! [`InspectorPresentationPlugin`] to [`EditorPlugin::KEY`]. Its dock shows the same panels as the
//! overlay in a layout of its own, and the group in the middle shows the app.
//!
//! The rows come from [`EditorRows`], where the plugin registers the menu bar and the status bar
//! like an app registers a row of its own. The menu bar holds, from left to right, the Bevy logo,
//! the menus of [`EditorMenus`], the Edit and Preview toggle, a dropdown with the current
//! presentation, and the time controls. Each menu entry runs an operation, is disabled while
//! the operation is unavailable and shows the chord bound to it. Its tooltip shows the operation's
//! description and why it is unavailable. While the editor is shown, the key
//! bindings of [`EditorPlugin::KEY_CONTEXT`] are active. The status bar shows the items of
//! [`EditorStatusItems`]: the [`InspectorMode`], and the frame rate and frame time when
//! `FrameTimeDiagnosticsPlugin` is added.
//!
//! [`InspectorMode`]: bevy_inspector::InspectorMode

extern crate alloc;

use alloc::string::String;

mod menu;
mod rows;
mod status;

#[cfg(test)]
mod tests;

pub use bevy_operations as operations;
pub use menu::*;
pub use rows::{
    EditorRow, EditorRowPosition, EditorRows, EditorShellAppExt, EditorStatusItem,
    EditorStatusItems, EditorStatusSide,
};
pub use status::EditorStatusBar;

use menu::{build_menu_row, EditorMenuBar, ScenePaneMenuBar};
use rows::{build_rows, build_status_items, BuiltSlots, EditorRowSlot};

use bevy_app::{App, AppExit, Plugin, PostUpdate, PreUpdate, Update};
use bevy_asset::embedded_asset;
use bevy_camera::visibility::Visibility;
use bevy_ecs::{
    component::Component,
    hierarchy::Children,
    message::MessageWriter,
    name::Name,
    schedule::{common_conditions::any_with_component, IntoScheduleConfigs},
    system::{In, Query, ResMut},
    template::template,
};
use bevy_feathers::{
    constants::{fonts, size},
    containers::flex_spacer,
    controls::{FeathersMenu, FeathersMenuButton, FeathersMenuPopup},
    display::{caption, ThemedIcon},
    font_styles::InheritableFont,
    theme::{InheritableThemeTextColor, ThemeBackgroundColor, ThemeBorderColor},
    tokens,
};
use bevy_inspector::{
    entity_tree::InspectorUi,
    icons, inspector_dock, mode_toggle,
    operation_tooltip::described_tooltip,
    pane_header::{PANE_ICON_SIZE, PANE_SELECTOR_HEIGHT},
    presentation_dropdown,
    time_controls::time_controls,
    InspectorCenterHeader, InspectorMode, InspectorPresentation, InspectorPresentationAppExt,
    InspectorPresentationPlugin, InspectorPresentationRoot, PauseTime, PlayTime, SetInspectorMode,
    StepTime, ToggleCommandPalette,
};
use bevy_operations::{
    operation_system, ActiveOperationContexts, KeyBinding, KeyChord, Operation, OperationArgs,
    OperationContextSystems, OperationKeymapAppExt, OperationResult, OperationSystem,
    OperationTooltip, OperationUndo, OperationsAppExt,
};
use bevy_picking::Pickable;
use bevy_scene::prelude::*;
use bevy_text::{FontSourceTemplate, FontWeight};
use bevy_ui::{
    percent, px, widget::ImageNode, AlignItems, FlexDirection, GlobalZIndex, InteractionDisabled,
    JustifyContent, Node, PositionType, UiRect, UiSystems,
};
use bevy_ui_widgets::{popover::PopoverSide, DragOverlayRoot};

/// Registers the editor presentation with the inspector.
///
/// It adds [`InspectorPresentationPlugin`] if needed, registers [`Quit`] and binds it to `Ctrl+Q`
/// in [`KEY_CONTEXT`](Self::KEY_CONTEXT), and fills the standard menus: File with Quit, Debug with
/// the inspector's play, pause and step operations and the Edit and Preview modes, and Help with the
/// command palette. It registers the menu bar and the status bar in [`EditorRows`] and the mode
/// and frame time items in [`EditorStatusItems`]. The presentation renders with
/// `bevy_feathers`, so the app also needs `FeathersPlugins`, which the inspector overlay in
/// `DefaultPlugins` adds.
#[derive(Default)]
pub struct EditorPlugin {
    /// When set, the plugin adds `InspectorSettingsPlugin` and `bevy_settings::SettingsPlugin`
    /// with this app name, each unless it has been added, so the inspector's presentation and
    /// layout and the changed key bindings are kept between runs. Saving needs the `settings`
    /// cargo feature, and without it this only logs a warning.
    pub settings_app_name: Option<String>,
}

impl EditorPlugin {
    /// The key the editor presentation is registered under.
    pub const KEY: &'static str = "editor";

    /// The key binding context that is active while the editor presentation is shown.
    pub const KEY_CONTEXT: &'static str = "editor";
}

impl Plugin for EditorPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<InspectorPresentationPlugin>() {
            app.add_plugins(InspectorPresentationPlugin::default());
        }
        embedded_asset!(app, "assets/bevy_bird.png");
        app.init_resource::<EditorMenus>()
            .init_resource::<ScenePaneMenus>()
            .init_resource::<EditorRows>()
            .init_resource::<EditorStatusItems>()
            .add_editor_row(EditorRows::MENU_BAR, EditorRow::above(0, menu_bar))
            .add_editor_row(
                EditorRows::STATUS_BAR,
                EditorRow::below(0, status::status_bar),
            )
            .add_editor_status_item(
                EditorStatusItems::MODE,
                EditorStatusItem::left(0, status::mode_item),
            )
            .add_editor_status_item(
                EditorStatusItems::FRAME_TIME,
                EditorStatusItem::left(10, status::frame_time_item),
            )
            .register_inspector_presentation(
                Self::KEY,
                InspectorPresentation::new("Editor", editor_scene),
            )
            .register_operation::<Quit>()
            .add_key_binding(
                KeyBinding::of::<Quit>(KeyChord::character('q').with_ctrl())
                    .in_context(Self::KEY_CONTEXT),
            )
            .add_editor_menu_entry(EditorMenus::FILE, EditorMenuEntry::operation::<Quit>())
            .add_editor_menu_entry(EditorMenus::DEBUG, EditorMenuEntry::operation::<PlayTime>())
            .add_editor_menu_entry(
                EditorMenus::DEBUG,
                EditorMenuEntry::operation::<PauseTime>(),
            )
            .add_editor_menu_entry(EditorMenus::DEBUG, EditorMenuEntry::operation::<StepTime>())
            .add_editor_menu_entry(EditorMenus::DEBUG, EditorMenuEntry::Separator)
            .add_editor_menu_entry(
                EditorMenus::DEBUG,
                EditorMenuEntry::operation::<SetInspectorMode>()
                    .with_args(SetInspectorMode::args(InspectorMode::Edit))
                    .with_label("Edit Mode"),
            )
            .add_editor_menu_entry(
                EditorMenus::DEBUG,
                EditorMenuEntry::operation::<SetInspectorMode>()
                    .with_args(SetInspectorMode::args(InspectorMode::Preview))
                    .with_label("Preview Mode"),
            )
            .add_editor_menu_entry(
                EditorMenus::HELP,
                EditorMenuEntry::operation::<ToggleCommandPalette>(),
            )
            .add_systems(
                PreUpdate,
                activate_key_context.in_set(OperationContextSystems),
            )
            .add_systems(
                PostUpdate,
                (
                    build_rows.run_if(any_with_component::<EditorRowSlot>),
                    build_status_items.run_if(any_with_component::<rows::EditorStatusSlot>),
                    build_menu_row::<EditorMenuBar>,
                    build_menu_row::<ScenePaneMenuBar>,
                )
                    .chain()
                    .before(UiSystems::Prepare),
            )
            .add_systems(
                Update,
                (
                    status::show_mode.run_if(any_with_component::<status::StatusMode>),
                    status::show_frame_rate.run_if(any_with_component::<status::StatusFrameRate>),
                )
                    .ambiguous_with_all(),
            );
        self.add_settings(app);
    }
}

impl EditorPlugin {
    #[cfg(feature = "settings")]
    fn add_settings(&self, app: &mut App) {
        let Some(name) = &self.settings_app_name else {
            return;
        };
        if !app.is_plugin_added::<bevy_inspector::InspectorSettingsPlugin>() {
            app.add_plugins(bevy_inspector::InspectorSettingsPlugin);
        }
        if !app.is_plugin_added::<bevy_settings::SettingsPlugin>() {
            app.add_plugins(bevy_settings::SettingsPlugin::new(name));
        }
    }

    #[cfg(not(feature = "settings"))]
    fn add_settings(&self, _app: &mut App) {
        if self.settings_app_name.is_some() {
            bevy_log::warn!(
                "EditorPlugin::settings_app_name is set, but bevy_editor was built without its \
                 settings feature, so nothing is saved"
            );
        }
    }
}

fn activate_key_context(
    roots: Query<(&InspectorPresentationRoot, &Visibility)>,
    mut contexts: ResMut<ActiveOperationContexts>,
) {
    let shown = roots.iter().any(|(root, visibility)| {
        root.key() == EditorPlugin::KEY && *visibility != Visibility::Hidden
    });
    if contexts.is_active(EditorPlugin::KEY_CONTEXT) != shown {
        contexts.set(EditorPlugin::KEY_CONTEXT, shown);
    }
}

/// Quits the app by writing [`AppExit::Success`].
pub struct Quit;

impl Operation for Quit {
    const ID: &'static str = "editor.quit";
    const LABEL: &'static str = "Quit";
    const DESCRIPTION: &'static str = "Quits the app";
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(
            |In(_): In<OperationArgs>, mut exit: MessageWriter<AppExit>| {
                exit.write(AppExit::Success);
                OperationResult::Finished
            },
        )
    }
}

/// Marker for the root entity of the editor presentation.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct EditorRoot;

/// Marker for the menu bar row.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct EditorMenuBarRow;

/// Marker for the button at the start of the scene pane header that shows the scene view icon.
/// It is disabled, since the scene pane has no other view to choose yet.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct ScenePaneSelector;

/// Marker for the Bevy logo at the start of the menu bar.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct EditorLogo;

const EDITOR_Z: i32 = 40;
const MENU_BAR_HEIGHT: f32 = 26.0;
const LOGO: &str = "embedded://bevy_editor/assets/bevy_bird.png";

fn editor_scene() -> impl Scene {
    bsn! {
        EditorRoot
        InspectorUi
        Name::new("Editor")
        GlobalZIndex(EDITOR_Z)
        Node {
            position_type: PositionType::Absolute,
            width: percent(100),
            height: percent(100),
            flex_direction: FlexDirection::Column,
        }
        DragOverlayRoot
        Pickable::IGNORE
        Children [
            EditorRowSlot(EditorRowPosition::Above)
            BuiltSlots
            Node {
                flex_direction: FlexDirection::Column,
                flex_shrink: 0.0,
            }
            Pickable::IGNORE
            --
            @inspector_dock()
            template(|_| Ok(InspectorCenterHeader::new(scene_pane_header)))
            --
            EditorRowSlot(EditorRowPosition::Below)
            BuiltSlots
            Node {
                flex_direction: FlexDirection::Column,
                flex_shrink: 0.0,
            }
            Pickable::IGNORE
        ]
    }
}

fn menu_bar() -> impl Scene {
    bsn! {
        EditorMenuBarRow
        Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            flex_shrink: 0.0,
            height: px(MENU_BAR_HEIGHT),
            padding: UiRect::horizontal(px(12)),
            column_gap: px(2),
            border: UiRect::bottom(px(1)),
        }
        ThemeBackgroundColor(tokens::PANE_HEADER_BG)
        ThemeBorderColor(tokens::PANE_HEADER_BORDER)
        InheritableThemeTextColor(tokens::PANE_HEADER_TEXT)
        InheritableFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: size::SMALL_FONT,
            weight: FontWeight::NORMAL,
        }
        Children [
            Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(7),
                margin: UiRect::right(px(7)),
            }
            InheritableThemeTextColor(tokens::BUTTON_TEXT)
            InheritableFont {
                font: FontSourceTemplate::Families(fonts::SANS),
                font_size: size::COMPACT_FONT,
                weight: FontWeight::BOLD,
            }
            Children [
                EditorLogo
                Node {
                    width: px(18),
                    height: px(18),
                }
                ImageNode {
                    image: LOGO
                }
                --
                @caption("Bevy")
            ]
            --
            EditorMenuBar
            Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(2),
            }
            --
            @flex_spacer()
            --
            @mode_toggle()
            --
            @presentation_dropdown()
            Node {
                min_width: px(130),
                margin: UiRect::horizontal(px(6)),
            }
            --
            @time_controls()
        ]
    }
}

fn scene_pane_header() -> impl Scene {
    let (tooltip, parts) = described_tooltip(
        OperationTooltip {
            label: Some("Choose View".into()),
            reason: Some("The scene view is the only view".into()),
            ..Default::default()
        },
        PopoverSide::Bottom,
    );
    bsn! {
        Node {
            flex_grow: 1.0,
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
        }
        InheritableThemeTextColor(tokens::PANE_HEADER_TEXT)
        InheritableFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: size::COMPACT_FONT,
            weight: FontWeight::NORMAL,
        }
        Children [
            @FeathersMenu
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                height: px(PANE_SELECTOR_HEIGHT),
            }
            Children [
                @FeathersMenuButton {
                    @caption: bsn! {
                        Node {
                            width: px(PANE_ICON_SIZE),
                            height: px(PANE_ICON_SIZE),
                            flex_shrink: 0.0,
                            margin: UiRect::right(px(2)),
                        }
                        ImageNode { image: icons::SCENE_VIEW }
                        ThemedIcon
                        Pickable::IGNORE
                    },
                }
                ScenePaneSelector
                InteractionDisabled
                tooltip
                parts
                Node {
                    height: px(PANE_SELECTOR_HEIGHT),
                    padding: UiRect::horizontal(px(5)),
                }
                --
                @FeathersMenuPopup
            ]
            --
            ScenePaneMenuBar
            Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(2),
            }
        ]
    }
}
