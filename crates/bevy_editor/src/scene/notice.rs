//! Shows in the status bar why something did not happen.

use alloc::string::String;
use core::time::Duration;

use bevy_app::{App, Update};
use bevy_ecs::prelude::*;
use bevy_feathers::display::caption;
use bevy_platform::time::Instant;
use bevy_scene::prelude::*;
use bevy_ui::{widget::Text, Display, Node};

use crate::{EditorShellAppExt, EditorStatusItem};

const SHOWN_FOR: Duration = Duration::from_secs(8);

#[derive(Resource)]
struct Notice {
    text: String,
    since: Instant,
}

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

fn notice_item() -> impl Scene {
    bsn! {
        @caption("")
        NoticeText
        Node {
            display: Display::None,
            flex_shrink: 100.0,
        }
    }
}

fn show_notice(
    notice: Option<Res<Notice>>,
    mut items: Query<(&mut Text, &mut Node), With<NoticeText>>,
    mut commands: Commands,
) {
    let is_over = notice
        .as_ref()
        .is_some_and(|notice| notice.since.elapsed() > SHOWN_FOR);
    if is_over {
        commands.remove_resource::<Notice>();
    }
    let notice = notice.filter(|_| !is_over);
    for (mut text, mut node) in &mut items {
        let shown = notice.as_ref().map_or("", |notice| &notice.text);
        if text.0 != shown {
            text.0 = shown.into();
        }
        let display = match notice {
            Some(_) => Display::Flex,
            None => Display::None,
        };
        if node.display != display {
            node.display = display;
        }
    }
}
