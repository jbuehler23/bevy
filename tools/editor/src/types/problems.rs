//! The panel that shows why the project does not build, and what is wrong with the open scene.

use bevy::{
    app::PropagateOver,
    editor::{show_panel, EditorShellAppExt, EditorStatusItem},
    feathers::{
        constants::{fonts, size},
        containers::subpane_body,
        controls::{ButtonVariant, FeathersButton, FeathersScrollbar},
        display::{caption, label, label_dim},
        font_styles::InheritableFont,
        theme::ThemeTextColor,
        tokens,
    },
    inspector::{
        icons::{self, panel_icon},
        operation_tooltip::{described_tooltip, TooltipParts},
        overlay::{InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement, InspectorPanels},
    },
    pbr::ShaderMaterialShaders,
    prelude::*,
    text::FontSourceTemplate,
    ui_widgets::{popover::PopoverSide, Activate, ControlOrientation, DockEdge, ScrollArea},
};

use super::{
    build::{Place, Problem},
    Activity, ProjectTypes,
};
use crate::scene::SceneFileProblems;

/// The key of the Problems panel.
pub const PROBLEMS_PANEL: &str = "project.problems";

/// How the game that was played last failed, for the Problems panel.
#[derive(Resource, Default)]
pub struct GameProblem(pub Option<Problem>);

/// What is wrong with the shaders of materials, for the Problems panel.
#[derive(Resource, Default, PartialEq)]
pub struct ShaderProblems(pub Vec<Problem>);

/// Lists the shaders of materials that do not compile.
fn find_shader_problems(
    used: Option<Res<ShaderMaterialShaders>>,
    assets: Option<Res<AssetServer>>,
    mut problems: ResMut<ShaderProblems>,
) {
    let (Some(used), Some(assets)) = (used, assets) else {
        return;
    };
    if !used.is_changed() {
        return;
    }
    let found = used.errors().filter_map(|(id, error)| {
        let path = assets.get_path(id)?.to_string();
        Some(Problem {
            message: format!("The shader {path} cannot be used"),
            place: error.line.map(|line| Place {
                file: format!("assets/{path}"),
                line,
                column: 1,
            }),
            details: error.message.clone(),
        })
    });
    let mut found = found.collect::<Vec<_>>();
    found.sort_by(|a, b| a.message.cmp(&b.message));
    problems.set_if_neq(ShaderProblems(found));
}

pub fn build(app: &mut App) {
    app.register_inspector_panel(
        PROBLEMS_PANEL,
        InspectorPanel::new(
            "Problems",
            InspectorPanelPlacement::edge(DockEdge::Bottom),
            problems_panel,
        )
        .with_icon(icons::TRIANGLE_ALERT),
    )
    .add_editor_status_item(PROBLEMS_PANEL, EditorStatusItem::right(0, problem_counts))
    .init_resource::<SceneFileProblems>()
    .init_resource::<GameProblem>()
    .init_resource::<ShaderProblems>()
    .add_systems(
        Update,
        (find_shader_problems, open_panel, show_problems, show_counts).chain(),
    );
}

/// The number of errors or of warnings in the status bar.
#[derive(Component, Clone, Copy, Default, PartialEq)]
enum ProblemCount {
    #[default]
    Errors,
    Warnings,
}

fn problem_counts() -> impl Scene {
    bsn! {
        @FeathersButton {
            @variant: ButtonVariant::Plain,
            @caption: bsn_list! {
                @panel_icon(icons::CIRCLE_X)
                --
                @caption("0")
                ProblemCount::Errors
                Node {
                    margin: UiRect::right(px(6)),
                }
                --
                @panel_icon(icons::TRIANGLE_ALERT)
                --
                @caption("0")
                ProblemCount::Warnings
            },
        }
        Node {
            height: size::ICON_BUTTON,
            padding: UiRect::horizontal(px(4)),
            column_gap: px(4),
        }
        InheritableFont {
            font_size: size::SMALL_FONT,
        }
        @described_tooltip(PopoverSide::Top, |_, world| {
            let [errors, warnings] = count_problems(
                world.resource::<ProjectTypes>(),
                world.resource::<SceneFileProblems>(),
                world.resource::<GameProblem>(),
                world.resource::<ShaderProblems>(),
            );
            TooltipParts {
                label: Some("Show Problems".into()),
                description: Some(format!("Errors: {errors}, warnings: {warnings}")),
                ..Default::default()
            }
        })
        on(|_: On<Activate>, mut commands: Commands| {
            commands.queue(|world: &mut World| show_panel(world, PROBLEMS_PANEL));
        })
    }
}

/// How many errors and warnings there are. A wrong entry of a scene that is open is a warning.
fn count_problems(
    types: &ProjectTypes,
    scene: &SceneFileProblems,
    game: &GameProblem,
    shaders: &ShaderProblems,
) -> [usize; 2] {
    let errors = scene.files.len() + usize::from(game.0.is_some()) + types.problems.len();
    let errors = errors + shaders.0.len();
    [errors, scene.entries.len()]
}

fn show_counts(
    types: Res<ProjectTypes>,
    scene: Res<SceneFileProblems>,
    game: Res<GameProblem>,
    shaders: Res<ShaderProblems>,
    mut texts: Query<(&mut Text, &ProblemCount)>,
) {
    let [errors, warnings] = count_problems(&types, &scene, &game, &shaders);
    for (mut text, count) in &mut texts {
        let shown = match count {
            ProblemCount::Errors => errors,
            ProblemCount::Warnings => warnings,
        };
        text.set_if_neq(Text(shown.to_string()));
    }
}

/// The list in the panel, with the problems it shows.
#[derive(Component, Default, Clone)]
struct ProblemList {
    shown: Option<Vec<Problem>>,
}

pub(super) fn problems_panel() -> impl Scene {
    bsn! {
        @subpane_body()
        Node {
            min_height: px(0),
        }
        Children [
            #list
            ProblemList
            Node {
                flex_direction: FlexDirection::Column,
                flex_grow: 1.0,
                min_height: px(0),
                row_gap: px(10),
                padding: UiRect::right(px(14)),
                overflow: Overflow::scroll_y(),
            }
            ScrollArea
            --
            @FeathersScrollbar {
                @target: #list,
                @orientation: {ControlOrientation::Vertical}
            }
            Node {
                position_type: PositionType::Absolute,
                right: px(4),
                top: px(6),
                bottom: px(6),
                width: px(6),
            }
        ]
    }
}

/// Opens the panel when a build fails and closes it after a good one.
fn open_panel(
    types: Res<ProjectTypes>,
    scene: Res<SceneFileProblems>,
    game: Res<GameProblem>,
    mut panels: ResMut<InspectorPanels>,
    mut last: Local<Option<bool>>,
) {
    let failed = match types.activity {
        Activity::Failed => true,
        Activity::Building(_) | Activity::Asking if last.is_some() => return,
        _ => false,
    };
    if *last != Some(failed) {
        *last = Some(failed);
        if !failed && (!scene.files.is_empty() || game.0.is_some()) {
            return;
        }
        if panels.is_open(PROBLEMS_PANEL) != failed {
            panels.set_open(PROBLEMS_PANEL, failed);
        }
    }
}

fn show_problems(
    types: Res<ProjectTypes>,
    scene: Res<SceneFileProblems>,
    game: Res<GameProblem>,
    shaders: Res<ShaderProblems>,
    mut lists: Query<(Entity, &mut ProblemList)>,
    mut commands: Commands,
) {
    for (entity, mut list) in &mut lists {
        let files = scene.files.iter().map(|(_, problem)| problem);
        let problems = files.chain(&game.0).chain(&types.problems);
        let problems = problems.chain(&shaders.0);
        let problems = problems.chain(&scene.entries);
        if list
            .shown
            .as_ref()
            .is_some_and(|shown| problems.clone().eq(shown))
        {
            continue;
        }
        list.shown = Some(problems.clone().cloned().collect());
        let rows: Vec<_> = problems.map(problem_row).collect();
        commands
            .entity(entity)
            .despawn_children()
            .spawn_related_scenes::<Children>(rows);
    }
}

fn problem_row(problem: &Problem) -> impl Scene + use<> {
    let place = match &problem.place {
        Some(place) => format!("{}:{}:{}", place.file, place.line, place.column),
        None => String::new(),
    };
    let place_display = match problem.place {
        Some(_) => Display::Flex,
        None => Display::None,
    };
    let message = problem.message.clone();
    let details = problem.details.trim_end().to_owned();
    bsn! {
        Node {
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
            row_gap: px(2),
        }
        Children [
            @label(message)
            --
            @label_dim(place)
            Node {
                display: {place_display},
            }
            --
            Text(details)
            TextFont {
                font: FontSourceTemplate::Handle(fonts::MONO),
                font_size: size::SMALL_FONT,
            }
            PropagateOver<TextFont>
            ThemeTextColor(tokens::LISTROW_TEXT)
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn problems_that_change_twice_are_listed_once() {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            AssetPlugin::default(),
            bevy::scene::ScenePlugin,
        ))
        .init_asset::<Font>()
        .init_resource::<ProjectTypes>()
        .init_resource::<SceneFileProblems>()
        .init_resource::<GameProblem>()
        .init_resource::<ShaderProblems>()
        .add_systems(Update, show_problems);
        app.finish();
        app.cleanup();
        let list = app.world_mut().spawn(ProblemList::default()).id();
        for message in ["first", "second"] {
            app.world_mut().resource_mut::<SceneFileProblems>().files =
                vec![(String::new(), Problem::new(message, ""))];
            app.update();
        }
        for _ in 0..5 {
            app.update();
        }
        assert_eq!(app.world().get::<Children>(list).unwrap().len(), 1);
    }

    #[test]
    fn the_counts_in_the_status_bar_open_the_panel() {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            AssetPlugin::default(),
            bevy::scene::ScenePlugin,
        ))
        .init_asset::<Font>()
        .init_asset::<Image>()
        .init_asset::<bevy::image::Svg>()
        .init_resource::<InspectorPanels>();
        build(&mut app);
        app.init_resource::<ProjectTypes>();
        let counts = app.world_mut().spawn_scene(problem_counts()).unwrap().id();
        app.update();
        let is_open = |app: &App| {
            app.world()
                .resource::<InspectorPanels>()
                .is_open(PROBLEMS_PANEL)
        };
        assert!(!is_open(&app));
        app.world_mut().trigger(Activate { entity: counts });
        app.world_mut().flush();
        assert!(is_open(&app));
    }

    #[test]
    fn entries_of_a_scene_count_as_warnings_and_all_else_as_errors() {
        let problem = || Problem::new("wrong", "");
        let types = ProjectTypes {
            problems: vec![problem()],
            ..Default::default()
        };
        let scene = SceneFileProblems {
            files: vec![(String::new(), problem())],
            entries: vec![problem()],
        };
        let game = GameProblem(Some(problem()));
        let shaders = ShaderProblems(vec![problem()]);
        assert_eq!(count_problems(&types, &scene, &game, &shaders), [4, 1]);
    }
}
