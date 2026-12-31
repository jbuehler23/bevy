//! The buttons in the title bar, the entries in the Project menu and the state in the status bar.

use bevy::{
    editor::{
        EditorMenuEntry, EditorMenus, EditorShellAppExt, EditorStatusItem, EditorTitleItem,
        EditorTitleItems, HeaderBreakpoint,
    },
    feathers::{
        constants::size,
        controls::{
            ButtonVariant, FeathersButton, FeathersButtonGroup, FeathersIconButton, FeathersMenu,
            FeathersMenuButton, FeathersMenuDivider, FeathersMenuItem, FeathersMenuItemCheckbox,
            FeathersMenuPopup,
        },
        display::caption,
        font_styles::InheritableFont,
    },
    inspector::{
        icons::{self, panel_icon},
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
    link::{PauseGame, StepGame},
    live::operations::ShowGame,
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
        .add_systems(Update, (show_state, show_pause, show_choice));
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
        .insert(1, EditorMenuEntry::operation::<PauseGame>())
        .insert(2, EditorMenuEntry::operation::<StepGame>())
        .insert(3, EditorMenuEntry::operation::<StopGame>())
        .insert(
            4,
            EditorMenuEntry::operation::<ShowGame>().with_label("Switch Between Scene and Game"),
        )
        .insert(5, EditorMenuEntry::submenu("What to Play", choices))
        .insert(6, EditorMenuEntry::Separator);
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

/// The text with the state of the game.
#[derive(Component, Default, Clone)]
struct StateText;

/// The button that looks pressed while the game is paused.
#[derive(Component, Default, Clone)]
struct PauseButton;

const CONTROL_HEIGHT: Val = Val::Px(EditorTitleItems::CONTROL_HEIGHT);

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
    let stop = RunOperation::new::<StopGame>();
    let use_open = RunOperation::new::<SetStartScene>();
    bsn! {
        @FeathersButtonGroup
        Children [
            @icon_button::<PlayGame>(icons::PLAY)
            --
            @icon_button::<PauseGame>(icons::PAUSE)
            PauseButton
            --
            @icon_button::<StepGame>(icons::TIME_STEP)
            --
            @FeathersMenu
            Node {
                height: {CONTROL_HEIGHT},
            }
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
                Node {
                    height: {CONTROL_HEIGHT},
                    padding: UiRect::horizontal(px(6)),
                }
                @small_text()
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
            Node {
                height: {CONTROL_HEIGHT},
            }
            @small_text()
            stop
            @operation_tooltip(PopoverSide::Bottom)
        ]
    }
}

fn icon_button<O: Operation>(svg: &'static str) -> impl Scene {
    let run = RunOperation::new::<O>();
    bsn! {
        @FeathersIconButton {
            @caption: bsn! { @panel_icon(svg) },
        }
        Node {
            width: px(24),
            height: {CONTROL_HEIGHT},
        }
        run
        @operation_tooltip(PopoverSide::Bottom)
    }
}

fn small_text() -> impl Scene {
    bsn! {
        InheritableFont {
            font_size: size::SMALL_FONT,
        }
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
        StateText
    }
}

fn show_state(
    play: Res<Play>,
    types: Option<Res<ProjectTypes>>,
    mut texts: Query<&mut Text, With<StateText>>,
) {
    let activity = types.as_ref().map(|types| &types.activity);
    let state = match (play.state, activity) {
        (PlayState::Stopped, _) => "stopped".to_owned(),
        (PlayState::Building, Some(Activity::Building(Some((finished, total))))) => {
            format!("building {finished}/{total}")
        }
        (PlayState::Building, _) => "building".to_owned(),
        (PlayState::Playing, _) if play.is_paused() => "paused".to_owned(),
        (PlayState::Playing, _) => "playing".to_owned(),
        (PlayState::Stopping, _) => "stopping".to_owned(),
        (PlayState::Crashed, _) => "crashed".to_owned(),
    };
    for mut text in &mut texts {
        text.set_if_neq(Text(format!("Game: {state}")));
    }
}

fn show_pause(play: Res<Play>, mut buttons: Query<&mut ButtonVariant, With<PauseButton>>) {
    for mut variant in &mut buttons {
        variant.set_if_neq(ButtonVariant::selected(play.is_paused()));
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
