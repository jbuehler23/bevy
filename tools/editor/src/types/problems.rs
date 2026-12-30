//! The panel that shows why the project does not build, and what is wrong with the open scene.

use bevy::{
    app::PropagateOver,
    feathers::{
        constants::{fonts, size},
        containers::subpane_body,
        controls::FeathersScrollbar,
        display::{label, label_dim},
        theme::ThemeTextColor,
        tokens,
    },
    inspector::{
        icons,
        overlay::{InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement, InspectorPanels},
    },
    prelude::*,
    text::FontSourceTemplate,
    ui_widgets::{ControlOrientation, DockEdge, ScrollArea},
};

use super::{build::Problem, Activity, ProjectTypes};
use crate::scene::SceneFileProblems;

/// The key of the Problems panel.
pub const PROBLEMS_PANEL: &str = "project.problems";

/// How the game that was played last failed, for the Problems panel.
#[derive(Resource, Default)]
pub struct GameProblem(pub Option<Problem>);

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
    .init_resource::<SceneFileProblems>()
    .init_resource::<GameProblem>()
    .add_systems(Update, (open_panel, show_problems).chain());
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
    mut lists: Query<(Entity, &mut ProblemList)>,
    mut commands: Commands,
) {
    for (entity, mut list) in &mut lists {
        let files = scene.files.iter().map(|(_, problem)| problem);
        let problems = files.chain(&game.0).chain(&types.problems);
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
}
