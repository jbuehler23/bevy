//! The form that opens a project, shown as a start screen and as a dialog.

use bevy::{
    editor::{leave_all_documents, EditorMenuAppExt, EditorMenuEntry, EditorMenus},
    feathers::{
        controls::{
            ButtonVariant, FeathersButton, FeathersDialog, FeathersDialogBody, FeathersDialogClose,
            FeathersDialogHeader, FeathersTextInput, FeathersTextInputContainer,
        },
        display::{caption, label, label_dim},
        theme::ThemeBackgroundColor,
        tokens,
    },
    input::keyboard::KeyboardInput,
    input_focus::{AutoFocus, FocusedInput},
    inspector::overlay::InspectorOverlay,
    operations::prelude::*,
    prelude::*,
    text::EditableText,
    ui_widgets::{Activate, RequestClose},
};
use std::{
    env,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use crate::{project::Project, settings::RecentProjects, shell::spawn_dialog, trust::open_project};

static NEXT: Mutex<Option<NextProject>> = Mutex::new(None);

/// The project to open once the running app has ended.
#[derive(Debug, PartialEq)]
pub struct NextProject {
    /// The folder of the project.
    pub folder: PathBuf,
    /// Whether its extensions are loaded even if this editor was told to load none.
    pub with_extensions: bool,
}

/// The project to open once the running app has ended.
pub fn take_next_project() -> Option<NextProject> {
    NEXT.lock().unwrap_or_else(PoisonError::into_inner).take()
}

/// Ends the app and opens `next`, unless the user wants to keep unsaved changes.
pub fn open_next_project(world: &mut World, next: NextProject) {
    leave_all_documents(world, |world| {
        *NEXT.lock().unwrap_or_else(PoisonError::into_inner) = Some(next);
        world.write_message(AppExit::Success);
    });
}

/// Adds the operation, the dialog and the menu entries that open another project.
pub struct OpenProjectPlugin;

impl Plugin for OpenProjectPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<OpenProblem>()
            .register_operation::<OpenProject>()
            .add_editor_menu_entry(
                EditorMenus::PROJECT,
                EditorMenuEntry::operation::<OpenProject>(),
            )
            .add_systems(Update, show_problem);
    }
}

/// Why the last folder could not be opened.
#[derive(Resource, Default)]
struct OpenProblem(String);

/// Opens the project in the `folder` argument in place of the one that is open, or asks for a
/// folder without one.
pub struct OpenProject;

impl OpenProject {
    /// The arguments that open the project in `folder`.
    pub fn args(folder: impl Into<String>) -> OperationArgs {
        OperationArgs::new().with("folder", folder.into())
    }
}

impl Operation for OpenProject {
    const ID: &'static str = "project.open";
    const LABEL: &'static str = "Open Project...";
    const DESCRIPTION: &'static str = "Opens the project in another folder";
    const PARAMETERS: &'static [OperationParam] =
        &[OperationParam::new::<String>("folder", "The folder of the project").optional()];

    fn system() -> OperationSystem {
        OperationSystem::new(
            |InRef(args): InRef<OperationArgs>,
             forms: Query<(), With<OpenForm>>,
             overlays: Query<Entity, With<InspectorOverlay>>,
             project: Option<Res<Project>>,
             recent: Res<RecentProjects>,
             mut problem: ResMut<OpenProblem>,
             mut commands: Commands| {
                problem.0.clear();
                if let Some(folder) = args.get::<String>("folder") {
                    match open_project(&from_home(folder.trim()), false) {
                        Ok((project, _)) => {
                            let next = NextProject {
                                folder: project.folder,
                                with_extensions: false,
                            };
                            commands.queue(|world: &mut World| open_next_project(world, next));
                            return OperationOutcome::Finished;
                        }
                        Err(error) => problem.0 = error.to_string(),
                    }
                }
                if forms.is_empty()
                    && let Ok(overlay) = overlays.single()
                {
                    let open = project.as_ref().map(|project| project.folder.as_path());
                    spawn_dialog(&mut commands, overlay, open_dialog(recent.others(open)));
                }
                OperationOutcome::Finished
            },
        )
    }
}

/// Replaces a leading `~` by the home folder.
pub fn from_home(folder: &str) -> PathBuf {
    let home = || env::var_os("HOME").or_else(|| env::var_os("USERPROFILE"));
    match folder.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => match home() {
            Some(home) => Path::new(&home).join(rest.trim_start_matches(['/', '\\'])),
            None => folder.into(),
        },
        _ => folder.into(),
    }
}

/// Marker for the form with the path field.
#[derive(Component, Default, Clone)]
struct OpenForm;

#[derive(Component, Default, Clone)]
struct FolderInput;

#[derive(Component, Default, Clone)]
struct OpenProblemText;

/// The screen shown when the editor starts without a project.
pub fn start_screen(recent: Vec<PathBuf>) -> impl Scene {
    bsn! {
        Node {
            width: percent(100),
            height: percent(100),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
        }
        ThemeBackgroundColor(tokens::WINDOW_BG)
        Children [
            Node {
                flex_direction: FlexDirection::Column,
                width: px(520),
                row_gap: px(12),
            }
            Children [
                @open_form(recent)
            ]
        ]
    }
}

fn open_dialog(recent: Vec<PathBuf>) -> impl Scene {
    bsn! {
        @FeathersDialog {
            @width: px(520),
            @contents: bsn_list! {
                @FeathersDialogHeader Children [
                    @caption("Open Project")
                    --
                    @FeathersDialogClose
                ]
                --
                @FeathersDialogBody Children [
                    @open_form(recent)
                ]
            }
        }
        on(|close: On<RequestClose>, mut commands: Commands| {
            commands.entity(close.event_target()).despawn();
        })
    }
}

fn open_form(recent: Vec<PathBuf>) -> impl Scene {
    let title_display = match recent.is_empty() {
        true => Display::None,
        false => Display::Flex,
    };
    let rows: Vec<_> = recent.into_iter().map(recent_row).collect();
    bsn! {
        OpenForm
        Node {
            flex_direction: FlexDirection::Column,
            row_gap: px(8),
        }
        Children [
            @label("The folder with the project's Cargo.toml")
            --
            Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(6),
            }
            Children [
                @FeathersTextInputContainer
                Children [
                    @FeathersTextInput
                    FolderInput
                    AutoFocus
                    on(|mut key: On<FocusedInput<KeyboardInput>>, inputs: Query<&EditableText, With<FolderInput>>, mut commands: Commands| {
                        let submits = matches!(key.input.key_code, KeyCode::Enter | KeyCode::NumpadEnter);
                        if submits && key.input.state.is_pressed() && !key.input.repeat {
                            key.propagate(false);
                            open_typed_folder(&inputs, &mut commands);
                        }
                    })
                ]
                --
                @FeathersButton {
                    @caption: bsn! { @caption("Open") },
                    @variant: ButtonVariant::Primary,
                }
                Node {
                    flex_grow: 0.0,
                }
                on(|_: On<Activate>, inputs: Query<&EditableText, With<FolderInput>>, mut commands: Commands| {
                    open_typed_folder(&inputs, &mut commands);
                })
            ]
            --
            @label("")
            OpenProblemText
            Node {
                display: Display::None,
            }
            --
            @label_dim("Recent projects")
            Node {
                display: {title_display},
                margin: UiRect::top(px(8)),
            }
            --
            Node {
                flex_direction: FlexDirection::Column,
                row_gap: px(4),
            }
            Children [
                {rows}
            ]
        ]
    }
}

fn open_typed_folder(inputs: &Query<&EditableText, With<FolderInput>>, commands: &mut Commands) {
    for input in inputs {
        let folder = input.value().to_string();
        if !folder.trim().is_empty() {
            commands.run_operation_with::<OpenProject>(OpenProject::args(folder));
        }
    }
}

fn recent_row(folder: PathBuf) -> impl Scene {
    let folder = folder.to_string_lossy().into_owned();
    let shown = folder.clone();
    bsn! {
        @FeathersButton {
            @caption: bsn! { @caption(shown) },
        }
        Node {
            justify_content: JustifyContent::Start,
        }
        on(move |_: On<Activate>, mut commands: Commands| {
            commands.run_operation_with::<OpenProject>(OpenProject::args(folder.clone()));
        })
    }
}

fn show_problem(
    problem: Res<OpenProblem>,
    mut texts: Query<(&mut Text, &mut Node), With<OpenProblemText>>,
) {
    let display = match problem.0.is_empty() {
        true => Display::None,
        false => Display::Flex,
    };
    for (mut text, mut node) in &mut texts {
        if text.0 != problem.0 {
            text.0.clone_from(&problem.0);
        }
        if node.display != display {
            node.display = display;
        }
    }
}
