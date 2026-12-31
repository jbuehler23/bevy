//! The switch between the scene and the running game, and the line that tells which one is shown.

use bevy::{
    editor::{EditorShellAppExt, EditorTitleItem, EditorTitleItems, EditorViewport},
    feathers::{
        constants::{fonts, size},
        controls::{ButtonVariant, FeathersButton, FeathersButtonGroup},
        display::{caption, label},
        font_styles::InheritableFont,
        theme::ThemeTextColor,
        tokens,
    },
    inspector::{details_panel::InspectorDetailsToolbar, operation_tooltip::operation_tooltip},
    operations::prelude::*,
    prelude::*,
    text::FontSourceTemplate,
    ui_widgets::popover::PopoverSide,
};

use super::{operations::ShowGame, GameComparison, GameView};
use crate::play::{Play, PlayState};

pub fn build(app: &mut App) {
    app.add_editor_title_item("game.view", EditorTitleItem::new(21, view_switch))
        .add_observer(add_shown_line)
        .add_observer(add_message)
        .add_systems(Update, (show_switch, show_line, show_message));
}

/// The buttons that choose between the scene and the game, which are there while the game runs.
#[derive(Component, Default, Clone)]
struct ViewSwitch;

/// The button that shows the game, or the scene.
#[derive(Component, Default, Clone)]
struct ViewButton {
    game: bool,
}

/// The line above the components of an entity of the game.
#[derive(Component, Default, Clone)]
struct ShownLine;

/// The text in a viewport while the game is shown.
#[derive(Component, Default, Clone)]
struct ViewportMessage;

fn view_switch() -> impl Scene {
    bsn! {
        @FeathersButtonGroup
        ViewSwitch
        Node {
            display: Display::None,
        }
        Children [
            @view_button("Scene", false)
            --
            @view_button("Game", true)
        ]
    }
}

fn view_button(text: &'static str, game: bool) -> impl Scene {
    let run = RunOperation::new::<ShowGame>().with_args(ShowGame::args(game));
    let button = ViewButton { game };
    bsn! {
        @FeathersButton {
            @caption: bsn! { @caption(text) },
        }
        Node {
            height: Val::Px(EditorTitleItems::CONTROL_HEIGHT),
        }
        InheritableFont {
            font_size: size::SMALL_FONT,
        }
        button
        run
        @operation_tooltip(PopoverSide::Bottom)
    }
}

fn add_shown_line(toolbar: On<Add<InspectorDetailsToolbar>>, mut commands: Commands) {
    let line = bsn! {
        ShownLine
        @label("")
        TextFont {
            font_size: size::SMALL_FONT,
        }
        ThemeTextColor(tokens::TEXT_ACCENT)
        Node {
            display: Display::None,
            margin: UiRect::bottom(px(6)),
        }
    };
    commands
        .entity(toolbar.entity)
        .queue_spawn_related_scenes::<Children>(vec![line]);
}

fn add_message(viewport: On<Add<EditorViewport>>, mut commands: Commands) {
    let run = RunOperation::new::<ShowGame>().with_args(ShowGame::args(false));
    let message = bsn! {
        ViewportMessage
        Pickable::IGNORE
        Node {
            display: Display::None,
            position_type: PositionType::Absolute,
            width: percent(100),
            height: percent(100),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            row_gap: px(12),
            padding: UiRect::all(px(12)),
        }
        InheritableFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: size::MEDIUM_FONT,
        }
        Children [
            @caption("The panels show the running game, which is in its own window")
            TextLayout { justify: Justify::Center }
            Pickable::IGNORE
            --
            @FeathersButton {
                @caption: bsn! { @caption("Show Scene") },
            }
            run
        ]
    };
    commands
        .entity(viewport.entity)
        .queue_spawn_related_scenes::<Children>(vec![message]);
}

fn show_message(view: Res<GameView>, mut messages: Query<&mut Node, With<ViewportMessage>>) {
    let display = match view.is_shown() {
        true => Display::Flex,
        false => Display::None,
    };
    for mut node in &mut messages {
        if node.display != display {
            node.display = display;
        }
    }
}

fn show_switch(
    play: Res<Play>,
    view: Res<GameView>,
    mut switches: Query<&mut Node, With<ViewSwitch>>,
    mut buttons: Query<(&ViewButton, &mut ButtonVariant)>,
) {
    let display = match play.state {
        PlayState::Playing => Display::Flex,
        _ => Display::None,
    };
    for mut node in &mut switches {
        if node.display != display {
            node.display = display;
        }
    }
    for (button, mut variant) in &mut buttons {
        variant.set_if_neq(ButtonVariant::selected(button.game == view.is_shown()));
    }
}

fn show_line(
    view: Res<GameView>,
    comparison: Res<GameComparison>,
    mut lines: Query<(&mut Node, &mut Text), With<ShownLine>>,
) {
    let display = match view.is_shown() {
        true => Display::Flex,
        false => Display::None,
    };
    let reason = comparison
        .0
        .as_ref()
        .and_then(|compared| compared.scene.as_ref().err());
    let text = match reason {
        Some(reason) => {
            format!("Values of the running game. Not compared with the scene: {reason}")
        }
        None => "Values of the running game. The scene does not change with them".to_owned(),
    };
    for (mut node, mut shown) in &mut lines {
        if node.display != display {
            node.display = display;
        }
        if shown.0 != text {
            shown.0.clone_from(&text);
        }
    }
}
