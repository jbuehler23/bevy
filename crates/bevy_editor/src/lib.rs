#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(
    html_logo_url = "https://bevy.org/assets/icon.png",
    html_favicon_url = "https://bevy.org/assets/icon.png"
)]

//! An editor presentation of the inspector: a menu bar, the inspector's panels in a dock, and a
//! status bar.
//!
//! [`EditorPlugin`] registers the presentation [`EditorPlugin::KEY`] with the inspector. The
//! inspector's presentation list or the `inspector.presentation.set` action switches to it, and the
//! inspector's toggle key shows and hides it. To start with it, set the `presentation` of
//! [`InspectorPresentationPlugin`] to [`EditorPlugin::KEY`]. Its dock shows the same panels as the
//! overlay in a layout of its own, and the group in the middle shows the app.
//!
//! The menu bar holds, from left to right, the Bevy logo, the menus of [`EditorMenus`], the
//! inspector's Panel menu, the Edit and Preview toggle, a dropdown with the current presentation,
//! and the time controls. Each menu entry runs an editor action and is disabled while the action
//! is unavailable. The status bar shows the
//! [`InspectorMode`], and the frame rate and frame time when `FrameTimeDiagnosticsPlugin` is
//! added.
//!
//! [`InspectorMode`]: bevy_inspector::InspectorMode

extern crate alloc;

mod menu;
mod status;

#[cfg(test)]
mod tests;

pub use menu::*;

use menu::{build_menu_bar, EditorMenuBar};

use bevy_app::{App, Plugin, PostUpdate, Update};
use bevy_asset::embedded_asset;
use bevy_ecs::{
    component::Component, hierarchy::Children, name::Name, schedule::IntoScheduleConfigs,
};
use bevy_feathers::{
    constants::{fonts, size},
    containers::flex_spacer,
    controls::ButtonVariant,
    display::caption,
    font_styles::InheritableFont,
    theme::{InheritableThemeTextColor, ThemeBackgroundColor, ThemeBorderColor},
    tokens,
};
use bevy_inspector::{
    entity_tree::InspectorUi, inspector_dock, mode_toggle, panel_menu, presentation_dropdown,
    time_controls::time_controls, InspectorPresentation, InspectorPresentationAppExt,
    InspectorPresentationPlugin, PauseTime, PlayTime, StepTime,
};
use bevy_picking::Pickable;
use bevy_scene::prelude::*;
use bevy_text::{FontSourceTemplate, FontWeight};
use bevy_ui::{
    percent, px, widget::ImageNode, AlignItems, FlexDirection, GlobalZIndex, Node, PositionType,
    UiRect, UiSystems,
};
use bevy_ui_widgets::DragOverlayRoot;

/// Registers the editor presentation with the inspector.
///
/// It adds [`InspectorPresentationPlugin`] if needed, and a "Time" menu with the inspector's play,
/// pause and step actions. The presentation renders with `bevy_feathers`, so the app also needs
/// `FeathersPlugins`, which the inspector overlay in `DefaultPlugins` adds.
pub struct EditorPlugin;

impl EditorPlugin {
    /// The key the editor presentation is registered under.
    pub const KEY: &'static str = "editor";
}

impl Plugin for EditorPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<InspectorPresentationPlugin>() {
            app.add_plugins(InspectorPresentationPlugin::default());
        }
        embedded_asset!(app, "assets/bevy_bird.png");
        app.init_resource::<EditorMenus>()
            .register_inspector_presentation(
                Self::KEY,
                InspectorPresentation::new("Editor", editor_scene),
            )
            .add_editor_menu_entry("Time", EditorMenuEntry::action::<PlayTime>())
            .add_editor_menu_entry("Time", EditorMenuEntry::action::<PauseTime>())
            .add_editor_menu_entry("Time", EditorMenuEntry::action::<StepTime>())
            .add_systems(PostUpdate, build_menu_bar.before(UiSystems::Prepare))
            .add_systems(
                Update,
                (status::show_mode, status::show_frame_rate).ambiguous_with_all(),
            );
    }
}

/// Marker for the root entity of the editor presentation.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct EditorRoot;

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
            @menu_bar()
            --
            @inspector_dock()
            --
            @status::status_bar()
        ]
    }
}

fn menu_bar() -> impl Scene {
    bsn! {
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
                font_size: size::MEDIUM_FONT,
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
            @panel_menu(ButtonVariant::Plain, false)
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
