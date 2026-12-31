//! Shows in the status bar why something did not happen.

use alloc::string::String;
use core::time::Duration;

use bevy_app::{App, Update};
use bevy_ecs::prelude::*;
use bevy_feathers::{display::caption, theme::ThemedText};
use bevy_inspector::operation_tooltip::{described_tooltip, TooltipParts};
use bevy_platform::time::Instant;
use bevy_scene::prelude::*;
use bevy_text::{LineBreak, TextLayout};
use bevy_ui::{px, widget::Text, Display, Node, Overflow};
use bevy_ui_widgets::popover::PopoverSide;

use crate::{EditorShellAppExt, EditorStatusItem};

const SHOWN_FOR: Duration = Duration::from_secs(8);

#[derive(Resource)]
struct Notice {
    text: String,
    since: Instant,
}

#[derive(Component, Clone, Copy, Debug, Default)]
struct NoticeBox;

#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct NoticeText;

pub(super) fn add_notice(app: &mut App) {
    app.add_editor_status_item("scene.notice", EditorStatusItem::left(20, notice_item))
        .add_systems(Update, show_notice);
}

/// Shows `text` in the status bar for a while.
pub(super) fn notify(world: &mut World, text: impl Into<String>) {
    world.insert_resource(Notice {
        text: text.into(),
        since: Instant::now(),
    });
}

pub(super) fn clear_notice(world: &mut World) {
    world.remove_resource::<Notice>();
}

/// Takes the space that is left in the status bar. A longer text is cut off, and the tooltip has all
/// of it.
fn notice_item() -> impl Scene {
    let tooltip = |_, world: &World| TooltipParts {
        description: world
            .get_resource::<Notice>()
            .map(|notice| notice.text.clone()),
        ..Default::default()
    };
    bsn! {
        NoticeBox
        ThemedText
        Node {
            display: Display::None,
            width: px(0),
            flex_grow: 1.0,
            min_width: px(80),
            overflow: Overflow::clip(),
        }
        @described_tooltip(PopoverSide::Top, tooltip)
        Children [
            @caption("")
            NoticeText
            TextLayout { linebreak: LineBreak::NoWrap }
            Node { flex_shrink: 0.0 }
        ]
    }
}

fn show_notice(
    notice: Option<Res<Notice>>,
    mut boxes: Query<&mut Node, With<NoticeBox>>,
    mut texts: Query<&mut Text, With<NoticeText>>,
    mut commands: Commands,
) {
    let is_over = notice
        .as_ref()
        .is_some_and(|notice| notice.since.elapsed() > SHOWN_FOR);
    if is_over {
        commands.remove_resource::<Notice>();
    }
    let notice = notice.filter(|_| !is_over);
    for mut text in &mut texts {
        let shown = notice.as_ref().map_or("", |notice| &notice.text);
        if text.0 != shown {
            text.0 = shown.into();
        }
    }
    for mut node in &mut boxes {
        let display = match notice {
            Some(_) => Display::Flex,
            None => Display::None,
        };
        if node.display != display {
            node.display = display;
        }
    }
}
