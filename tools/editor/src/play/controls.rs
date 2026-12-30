//! The buttons in the title bar, the entries in the Project menu and the state in the status bar.

use bevy::{
    editor::{
        EditorMenuEntry, EditorMenus, EditorShellAppExt, EditorStatusItem, EditorTitleItem,
        EditorTitleItems, HeaderBreakpoint,
    },
    feathers::{
        controls::{
            FeathersButton, FeathersMenu, FeathersMenuButton, FeathersMenuDivider,
            FeathersMenuItem, FeathersMenuItemCheckbox, FeathersMenuPopup,
        },
        display::{caption, label_dim},
    },
    inspector::{
        operation_tooltip::{
            described_tooltip, menu_item_tooltip, operation_tooltip, TooltipParts,
        },
        operations::{PauseTime, PlayTime, StepTime},
    },
    operations::{prelude::*, registry::Operations},
    prelude::*,
    ui::Checked,
    ui_widgets::popover::PopoverSide,
};

use super::{
    settings::{PlayOfProject, PlaySettings, PlayStart},
    Play, PlayGame, PlayState, SetPlayStart, SetStartScene, StopGame,
};
use crate::{
    project::Project,
    types::{Activity, ProjectTypes},
};

pub fn build(app: &mut App) {
    app.remove_editor_title_item(EditorTitleItems::TIME_CONTROLS)
        .add_editor_title_item("game.play", EditorTitleItem::new(20, play_controls))
        .add_editor_status_item("game.state", EditorStatusItem::right(-20, state_item))
        .add_systems(Update, (show_state, show_choice));
    let world = app.world_mut();
    let mut menus = world.get_resource_or_init::<EditorMenus>();
    let debug = menus.menu_mut(EditorMenus::DEBUG);
    for id in [PlayTime::ID, PauseTime::ID, StepTime::ID] {
        debug.remove_operation(id);
    }
    let start = |start| {
        EditorMenuEntry::operation::<SetPlayStart>()
            .with_args(SetPlayStart::args(start))
            .with_label(label(start))
    };
    let choices = [
        start(PlayStart::OpenScene),
        start(PlayStart::StartScene),
        start(PlayStart::Game),
        EditorMenuEntry::Separator,
        EditorMenuEntry::operation::<SetStartScene>(),
    ];
    menus
        .menu_mut(EditorMenus::PROJECT)
        .insert(0, EditorMenuEntry::operation::<PlayGame>())
        .insert(1, EditorMenuEntry::operation::<StopGame>())
        .insert(2, EditorMenuEntry::submenu("What to Play", choices))
        .insert(3, EditorMenuEntry::Separator);
    let mut operations = world.get_resource_or_init::<Operations>();
    for (id, label) in [
        (PlayTime::ID, "Resume Time of the Editor"),
        (PauseTime::ID, "Pause Time of the Editor"),
        (StepTime::ID, "Step Time of the Editor"),
    ] {
        operations.set_label(id, label);
    }
}

fn label(start: PlayStart) -> &'static str {
    match start {
        PlayStart::OpenScene => "Open Scene",
        PlayStart::StartScene => "Start Scene",
        PlayStart::Game => "Game by Itself",
    }
}

/// A text with the state of the game, after the text it holds.
#[derive(Component, Default, Clone)]
struct StateText(&'static str);

/// The text on the button that opens the choices.
#[derive(Component, Default, Clone)]
struct ChoiceCaption;

/// The entry that chooses the start.
#[derive(Component, Default, Clone)]
struct ChoiceItem(PlayStart);

/// The text of the entry for the start scene.
#[derive(Component, Default, Clone)]
struct StartSceneCaption;

fn play_controls() -> impl Scene {
    let play = RunOperation::new::<PlayGame>();
    let stop = RunOperation::new::<StopGame>();
    let use_open = RunOperation::new::<SetStartScene>();
    bsn! {
        Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: px(4),
            flex_shrink: 0.0,
        }
        Children [
            @FeathersButton {
                @caption: bsn! { @caption("Play") },
            }
            play
            @operation_tooltip(PopoverSide::Bottom)
            --
            @FeathersMenu
            Children [
                @FeathersMenuButton {
                    @caption: bsn! {
                        ChoiceCaption
                        @caption("")
                        Node {
                            min_width: px(90),
                        }
                        HeaderBreakpoint {
                            min: EditorTitleItems::WIDE,
                        }
                    },
                }
                @described_tooltip(PopoverSide::Bottom, |_, world| TooltipParts {
                    label: Some("What to Play".into()),
                    description: Some(label(current_start(world)).into()),
                    ..Default::default()
                })
                --
                @FeathersMenuPopup
                Children [
                    @choice(PlayStart::OpenScene)
                    --
                    @choice(PlayStart::StartScene)
                    --
                    @choice(PlayStart::Game)
                    --
                    @FeathersMenuDivider
                    --
                    @FeathersMenuItem {
                        @caption: bsn! { @caption(SetStartScene::LABEL) },
                    }
                    use_open
                    @menu_item_tooltip()
                ]
            ]
            --
            @FeathersButton {
                @caption: bsn! { @caption("Stop") },
            }
            stop
            @operation_tooltip(PopoverSide::Bottom)
            --
            StateText("")
            @label_dim("")
            Node {
                min_width: px(64),
                margin: UiRect::left(px(4)),
            }
            HeaderBreakpoint {
                min: EditorTitleItems::WIDE,
            }
        ]
    }
}

fn current_start(world: &World) -> PlayStart {
    let folder = &world.resource::<Project>().folder;
    world.resource::<PlaySettings>().of(folder).start
}

fn choice(start: PlayStart) -> impl Scene {
    let item = ChoiceItem(start);
    let run = RunOperation::new::<SetPlayStart>().with_args(SetPlayStart::args(start));
    let text = label(start);
    let marker = (start == PlayStart::StartScene).then_some(bsn! { StartSceneCaption });
    bsn! {
        @FeathersMenuItemCheckbox {
            @caption: bsn! { @{marker} @caption(text) },
        }
        item
        run
        @menu_item_tooltip()
    }
}

fn state_item() -> impl Scene {
    bsn! {
        @caption("")
        StateText("Game: ")
    }
}

fn show_state(
    play: Res<Play>,
    types: Option<Res<ProjectTypes>>,
    mut texts: Query<(&mut Text, &StateText)>,
) {
    let activity = types.as_ref().map(|types| &types.activity);
    let state = match (play.state, activity) {
        (PlayState::Stopped, _) => "Stopped".to_owned(),
        (PlayState::Building, Some(Activity::Building(Some((finished, total))))) => {
            format!("Building {finished}/{total}")
        }
        (PlayState::Building, _) => "Building".to_owned(),
        (PlayState::Playing, _) => "Playing".to_owned(),
        (PlayState::Stopping, _) => "Stopping".to_owned(),
        (PlayState::Crashed, _) => "Crashed".to_owned(),
    };
    for (mut text, StateText(before)) in &mut texts {
        let state = match before.is_empty() {
            true => state.clone(),
            false => format!("{before}{}", state.to_lowercase()),
        };
        text.set_if_neq(Text(state));
    }
}

fn show_choice(
    project: Res<Project>,
    settings: Res<PlaySettings>,
    items: Query<(Entity, &ChoiceItem, Has<Checked>)>,
    mut captions: Query<&mut Text, (With<ChoiceCaption>, Without<StartSceneCaption>)>,
    mut scenes: Query<&mut Text, With<StartSceneCaption>>,
    mut commands: Commands,
) {
    let PlayOfProject { start, scene, .. } = settings.of(&project.folder);
    for (entity, item, is_checked) in &items {
        match (item.0 == start, is_checked) {
            (true, false) => {
                commands.entity(entity).insert(Checked);
            }
            (false, true) => {
                commands.entity(entity).remove::<Checked>();
            }
            _ => {}
        }
    }
    for mut text in &mut captions {
        text.set_if_neq(Text::new(label(start)));
    }
    let start_scene = match scene.is_empty() {
        true => label(PlayStart::StartScene).to_owned(),
        false => format!("{}: {scene}", label(PlayStart::StartScene)),
    };
    for mut text in &mut scenes {
        text.set_if_neq(Text::new(start_scene.clone()));
    }
}
