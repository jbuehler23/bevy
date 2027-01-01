#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(
    html_logo_url = "https://bevy.org/assets/icon.png",
    html_favicon_url = "https://bevy.org/assets/icon.png"
)]

//! An editor presentation of the inspector: rows such as a menu bar above the inspector's panels
//! in a dock, and rows such as a status bar below it.
//!
//! [`EditorPlugin`] registers the presentation [`EditorPlugin::KEY`] with the inspector overlay. The
//! overlay's View menu or the `inspector.presentation.set` operation switches to it, and the
//! overlay's toggle key shows and hides it. To start with it, set the `presentation` of
//! [`InspectorOverlayPlugin`] to [`EditorPlugin::PRESENTATION`]. It shows the overlay's own dock and
//! panels, and the group in the middle shows the app.
//!
//! The rows come from [`EditorRows`], where the plugin registers the menu bar and the status bar
//! like an app registers a row of its own. The menu bar holds, from left to right, the Bevy logo,
//! the menus of [`EditorMenus`] and the items of [`EditorTitleItems`]: the Edit and Preview toggle, a
//! dropdown with the current presentation, and the time controls. Each menu entry runs an operation, is disabled while
//! the operation is unavailable and shows the chord bound to it. Its tooltip shows the operation's
//! description and why it is unavailable. While the editor is shown, the key
//! bindings of [`EditorPlugin::KEY_CONTEXT`] are active. The status bar shows the items of
//! [`EditorStatusItems`]: the [`InspectorMode`], and the frame rate and frame time when
//! `FrameTimeDiagnosticsPlugin` is added.
//!
//! [`EditorViewportPlugin`] fills the scene pane in the middle with a viewport that shows the scene
//! through a camera of the editor. Without it the pane shows the app.
//!
//! A program that opens files shows each of them as an [`EditorDocument`] with a tab in the title
//! bar. [`EditorDocumentsPlugin`] keeps them, and asks before unsaved changes are lost.
//!
//! [`EditorScenePlugin`] is for a program that edits scene files. The panels then show the scene
//! of [`scene_document`] in the selected tab in place of the entities of the app.
//!
//! [`ProjectFilesPlugin`] adds a panel with the files of a folder. Models and other files are dragged
//! from it into the open scene.
//!
//! [`MaterialsPlugin`] adds a panel with the material of the selected entity or file.
//!
//! [`extension`] loads extensions, which are compiled apart from the program.
//!
//! With the `remote` feature, `EditorRemotePlugin` lets scripts on the same machine use the editor.
//!
//! [`InspectorMode`]: bevy_inspector::InspectorMode

extern crate alloc;

use alloc::vec::Vec;

mod documents;
mod files;
mod materials;
mod menu;
mod panels;
mod pipelines;
#[cfg(feature = "remote")]
pub mod remote;
mod rows;
mod scene;
mod status;
mod unattended;
mod viewport;

#[cfg(test)]
mod tests;

pub use bevy_editor_extension as extension;
pub use bevy_operations as operations;
pub use bevy_scene_document as scene_document;
pub use documents::*;
pub use files::*;
pub use materials::*;
pub use menu::*;
pub use panels::show_panel;
pub use rows::{
    EditorRow, EditorRowPosition, EditorRows, EditorShellAppExt, EditorStatusItem,
    EditorStatusItems, EditorStatusSide, EditorTitleItem, EditorTitleItems, HeaderBreakpoint,
    ScenePaneTool, ScenePaneToolSide, ScenePaneTools,
};
pub use scene::*;
pub use status::EditorStatusBar;
pub use unattended::*;
pub use viewport::*;

use documents::{leave_or_discard, scroll_strip, DISCARD};
use menu::{build_menu_row, EditorMenuBar, ScenePaneMenuBar};
use rows::{
    build_rows, build_scene_pane_tools, build_status_items, build_title_items, fit_headers,
    BuiltSlots, EditorRowSlot, HeaderRow, ScenePaneToolSlot, TitleItemSlot,
};

use bevy_app::{App, AppExit, Plugin, PostUpdate, PreUpdate, Update};
use bevy_asset::embedded_asset;
use bevy_camera::visibility::Visibility;
use bevy_ecs::{
    component::Component,
    hierarchy::Children,
    query::With,
    schedule::{common_conditions::any_with_component, IntoScheduleConfigs},
    system::{InRef, Query, Res, ResMut},
    world::World,
};
use bevy_feathers::{
    constants::{fonts, size},
    containers::flex_spacer,
    controls::{FeathersMenu, FeathersMenuIconButton, FeathersMenuPopup},
    display::caption,
    font_styles::InheritableFont,
    theme::{InheritableThemeTextColor, ThemeBackgroundColor, ThemeBorderColor},
    tokens,
};
use bevy_inspector::{
    icons::{self, panel_icon},
    operation_tooltip::{described_tooltip, TooltipParts},
    operations::{PauseTime, PlayTime, SetInspectorMode, StepTime, ToggleCommandPalette},
    overlay::{
        mode_toggle, presentation_dropdown, InspectorOverlay, InspectorOverlayPlugin,
        InspectorPresentation, InspectorPresentationAppExt, RegisteredPresentation,
    },
    pane_header::InspectorCenterHeader,
    time_controls::time_controls,
    InspectorMode,
};
use bevy_operations::{
    args::OperationArgs,
    keys::{
        ActiveOperationContexts, KeyBinding, KeyChord, OperationContextSystems,
        OperationKeymapAppExt,
    },
    operation::{Operation, OperationParam, OperationSystem},
    run::OperationsAppExt,
};
use bevy_picking::Pickable;
use bevy_scene::prelude::*;
use bevy_text::{FontSourceTemplate, FontWeight};
use bevy_ui::{
    px, widget::ImageNode, AlignItems, FlexDirection, InteractionDisabled, JustifyContent, Node,
    Overflow, ScrollPosition, UiRect, UiSystems,
};
use bevy_ui_widgets::{popover::PopoverSide, DockSystems};

/// Registers the editor presentation with the inspector overlay.
///
/// It adds [`InspectorOverlayPlugin`] if it has not been added, registers [`Quit`] and binds it to
/// `Ctrl+Q` in [`KEY_CONTEXT`](Self::KEY_CONTEXT), and fills the standard menus: File with Quit,
/// Debug with the inspector's play, pause and step operations and the Edit and Preview modes, and
/// Help with the command palette. It registers the menu bar and the status bar in [`EditorRows`]
/// and the mode and frame time items in [`EditorStatusItems`].
#[derive(Default)]
pub struct EditorPlugin;

impl EditorPlugin {
    /// The key the editor presentation is registered under.
    pub const KEY: &'static str = "editor";

    /// The presentation to set to show the editor.
    pub const PRESENTATION: InspectorPresentation = InspectorPresentation::Registered(Self::KEY);

    /// The key binding context that is active while the editor presentation is shown.
    pub const KEY_CONTEXT: &'static str = "editor";
}

impl Plugin for EditorPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<InspectorOverlayPlugin>() {
            app.add_plugins(InspectorOverlayPlugin::default());
        }
        embedded_asset!(app, "assets/bevy_bird.png");
        panels::add_panel_selection(app);
        app.init_resource::<EditorMenus>()
            .init_resource::<ScenePaneMenus>()
            .init_resource::<EditorRows>()
            .init_resource::<EditorStatusItems>()
            .init_resource::<EditorTitleItems>()
            .init_resource::<ScenePaneTools>()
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
            .add_editor_title_item(EditorTitleItems::MODE, EditorTitleItem::new(0, title_mode))
            .add_editor_title_item(
                EditorTitleItems::PRESENTATION,
                EditorTitleItem::new(10, title_presentation),
            )
            .add_editor_title_item(
                EditorTitleItems::TIME_CONTROLS,
                EditorTitleItem::new(20, title_time_controls),
            )
            .register_inspector_presentation(
                Self::KEY,
                RegisteredPresentation::new("Editor")
                    .with_above(|| row_slot(EditorRowPosition::Above))
                    .with_below(|| row_slot(EditorRowPosition::Below))
                    .with_center_header(InspectorCenterHeader::new(scene_pane_header)),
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
                    build_title_items.run_if(any_with_component::<TitleItemSlot>),
                    build_scene_pane_tools.run_if(any_with_component::<ScenePaneToolSlot>),
                    build_menu_row::<EditorMenuBar>,
                    build_menu_row::<ScenePaneMenuBar>,
                    fit_headers,
                )
                    .chain()
                    .after(DockSystems::Panels)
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
    }
}

fn activate_key_context(
    presentation: Res<InspectorPresentation>,
    overlays: Query<&Visibility, With<InspectorOverlay>>,
    moved_cameras: Query<(), With<CameraDrag>>,
    mut contexts: ResMut<ActiveOperationContexts>,
) {
    let shown = *presentation == EditorPlugin::PRESENTATION
        && moved_cameras.is_empty()
        && overlays
            .iter()
            .any(|visibility| *visibility != Visibility::Hidden);
    if contexts.is_active(EditorPlugin::KEY_CONTEXT) != shown {
        contexts.set(EditorPlugin::KEY_CONTEXT, shown);
    }
}

/// Quits the app by writing [`AppExit::Success`]. If there are documents with unsaved changes, the
/// user is asked first.
pub struct Quit;

impl Operation for Quit {
    const ID: &'static str = "editor.quit";
    const LABEL: &'static str = "Quit";
    const DESCRIPTION: &'static str = "Quits the app";
    const PARAMETERS: &'static [OperationParam] = &[DISCARD];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let quit = |world: &mut World| {
                world.write_message(AppExit::Success);
            };
            let documents = world.get_resource::<EditorDocuments>();
            let documents = documents.map_or_else(Vec::new, |open| open.iter().collect());
            leave_or_discard(world, args, documents, quit)
        })
    }
}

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

const MENU_BAR_HEIGHT: f32 = 32.0;
const LOGO_DOCUMENT: &str = "embedded://bevy_editor/assets/bevy_bird.svg";

fn embed_logo_document(app: &mut App) {
    embedded_asset!(app, "assets/bevy_bird.svg");
}

const LOGO: &str = "embedded://bevy_editor/assets/bevy_bird.png";

fn row_slot(position: EditorRowPosition) -> impl Scene {
    bsn! {
        EditorRowSlot(position)
        BuiltSlots
        Node {
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
        }
        Pickable::IGNORE
    }
}

fn menu_bar() -> impl Scene {
    bsn! {
        EditorMenuBarRow
        HeaderRow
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
                font_size: size::SMALL_FONT,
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
                Node
                HeaderBreakpoint {
                    min: EditorTitleItems::NARROW,
                }
            ]
            --
            EditorMenuBar
            ScrollPosition
            Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(2),
                min_width: px(0),
                overflow: Overflow::scroll_x(),
            }
            on(scroll_strip)
            --
            @document_tabs()
            --
            @flex_spacer()
            --
            TitleItemSlot
            BuiltSlots
            Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(6),
                flex_shrink: 0.0,
            }
            Pickable::IGNORE
        ]
    }
}

fn title_mode() -> impl Scene {
    bsn! {
        @mode_toggle(px(EditorTitleItems::CONTROL_HEIGHT), size::SMALL_FONT)
        Node {
            flex_shrink: 0.0,
        }
    }
}

fn title_presentation() -> impl Scene {
    bsn! {
        @presentation_dropdown(px(EditorTitleItems::CONTROL_HEIGHT), size::SMALL_FONT)
        Node {
            min_width: px(130),
            flex_shrink: 0.0,
        }
        HeaderBreakpoint {
            min: EditorTitleItems::WIDE,
        }
    }
}

fn title_time_controls() -> impl Scene {
    bsn! {
        @time_controls(px(EditorTitleItems::CONTROL_HEIGHT))
        Node {
            flex_shrink: 0.0,
        }
    }
}

fn scene_pane_header() -> impl Scene {
    bsn! {
        HeaderRow
        Node {
            flex_grow: 1.0,
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: px(5),
            min_width: px(0),
        }
        InheritableThemeTextColor(tokens::PANE_HEADER_TEXT)
        InheritableFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: size::SMALL_FONT,
            weight: FontWeight::NORMAL,
        }
        Children [
            @FeathersMenu
            Node {
                flex_grow: 1.0,
                flex_basis: px(0),
                height: size::ICON_BUTTON,
            }
            Children [
                @FeathersMenuIconButton {
                    @caption: bsn! {
                        @panel_icon(icons::SCENE_VIEW)
                    },
                }
                ScenePaneSelector
                InteractionDisabled
                @described_tooltip(PopoverSide::Bottom, |_, _| TooltipParts {
                    label: Some("Choose View".into()),
                    reason: Some("The scene view is the only view".into()),
                    ..Default::default()
                })
                --
                @FeathersMenuPopup
            ]
            --
            ScenePaneMenuBar
            Node {
                min_width: px(0),
                overflow: Overflow::clip(),
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(5),
            }
            --
            Node {
                width: px(1),
                height: size::HEADER_HEIGHT,
                flex_shrink: 0.0,
            }
            ThemeBackgroundColor(tokens::PANE_HEADER_DIVIDER)
            --
            ScenePaneToolSlot(ScenePaneToolSide::Middle)
            BuiltSlots
            Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(5),
                flex_shrink: 0.0,
            }
            Pickable::IGNORE
            --
            ScenePaneToolSlot(ScenePaneToolSide::Right)
            BuiltSlots
            Node {
                flex_grow: 1.0,
                flex_basis: px(0),
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::End,
                column_gap: px(5),
            }
            Pickable::IGNORE
        ]
    }
}
