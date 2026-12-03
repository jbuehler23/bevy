use alloc::format;

use bevy_diagnostic::{Diagnostic, DiagnosticPath, DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy_ecs::{
    component::Component,
    hierarchy::Children,
    query::With,
    system::{Local, Query, Res},
};
use bevy_feathers::{
    constants::{fonts, size},
    display::caption,
    font_styles::InheritableFont,
    theme::{InheritableThemeTextColor, ThemeBackgroundColor, ThemeBorderColor, ThemedText},
    tokens,
};
use bevy_inspector::InspectorMode;
use bevy_scene::prelude::*;
use bevy_text::{FontSourceTemplate, FontWeight};
use bevy_time::{Real, Time};
use bevy_ui::{px, widget::Text, AlignItems, Display, FlexDirection, Node, UiRect};

use crate::rows::{BuiltSlots, EditorStatusSide, EditorStatusSlot};

/// The status bar item showing the [`InspectorMode`].
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct StatusMode;

/// The status bar item showing the frame rate and frame time.
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct StatusFrameRate;

const FRAME_RATE_INTERVAL: f32 = 0.5;

/// Marker for the editor's status bar row.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct EditorStatusBar;

/// The status bar row: the items of [`EditorStatusItems`](crate::EditorStatusItems) on its left
/// and right.
pub(crate) fn status_bar() -> impl Scene {
    bsn! {
        EditorStatusBar
        Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            flex_shrink: 0.0,
            min_height: size::ROW_HEIGHT,
            padding: UiRect::axes(px(8), px(0)),
            column_gap: px(16),
            border: UiRect::top(px(1)),
        }
        ThemeBackgroundColor(tokens::PANE_HEADER_BG)
        ThemeBorderColor(tokens::PANE_HEADER_BORDER)
        InheritableThemeTextColor(tokens::TEXT_DIM)
        InheritableFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: size::SMALL_FONT,
            weight: FontWeight::NORMAL,
        }
        Children [
            EditorStatusSlot(EditorStatusSide::Left)
            BuiltSlots
            ThemedText
            Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                flex_grow: 1.0,
                column_gap: px(16),
            }
            --
            EditorStatusSlot(EditorStatusSide::Right)
            BuiltSlots
            ThemedText
            Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(16),
            }
        ]
    }
}

pub(crate) fn mode_item() -> impl Scene {
    bsn! {
        @caption("")
        StatusMode
    }
}

pub(crate) fn frame_time_item() -> impl Scene {
    bsn! {
        @caption("")
        StatusFrameRate
        Node { display: Display::None }
    }
}

pub(crate) fn show_mode(mode: Res<InspectorMode>, mut items: Query<&mut Text, With<StatusMode>>) {
    let label = match *mode {
        InspectorMode::Edit => "Edit mode",
        InspectorMode::Preview => "Preview mode",
    };
    for mut text in &mut items {
        if text.0 != label {
            text.0 = label.into();
        }
    }
}

pub(crate) fn show_frame_rate(
    store: Option<Res<DiagnosticsStore>>,
    time: Option<Res<Time<Real>>>,
    mut since_shown: Local<Option<f32>>,
    mut items: Query<(&mut Text, &mut Node), With<StatusFrameRate>>,
) {
    if items.is_empty() {
        return;
    }
    let delta = time.map_or(0.0, |time| time.delta_secs());
    let elapsed = since_shown.map_or(FRAME_RATE_INTERVAL, |since| since + delta);
    *since_shown = Some(elapsed);
    let smoothed = |path: &DiagnosticPath| -> Option<f64> {
        store
            .as_ref()
            .and_then(|store| store.get(path))
            .filter(|diagnostic| diagnostic.is_enabled)
            .and_then(Diagnostic::smoothed)
    };
    let Some(fps) = smoothed(&FrameTimeDiagnosticsPlugin::FPS) else {
        for (_, mut node) in &mut items {
            if node.display != Display::None {
                node.display = Display::None;
            }
        }
        return;
    };
    let shown = items.iter().all(|(_, node)| node.display != Display::None);
    if shown && elapsed < FRAME_RATE_INTERVAL {
        return;
    }
    *since_shown = Some(0.0);
    let label = match smoothed(&FrameTimeDiagnosticsPlugin::FRAME_TIME) {
        Some(ms) => format!("{fps:.0} FPS  {ms:.1} ms"),
        None => format!("{fps:.0} FPS"),
    };
    for (mut text, mut node) in &mut items {
        if node.display == Display::None {
            node.display = Display::Flex;
        }
        if text.0 != label {
            text.0.clone_from(&label);
        }
    }
}
