//! Shows which project is open, and whether it uses the Bevy version of the editor.

use bevy::{
    editor::{EditorMenuEntry, EditorMenus, EditorShellAppExt, EditorStatusItem, Quit},
    feathers::{
        controls::{
            ButtonVariant, FeathersButton, FeathersDialog, FeathersDialogBody, FeathersDialogClose,
            FeathersDialogFooter, FeathersDialogHeader,
        },
        display::{caption, label},
    },
    inspector::overlay::{InspectorOverlay, InspectorPanels},
    operations::prelude::*,
    prelude::*,
    settings::SaveSettingsSync,
    ui_widgets::{Activate, DockLeaf, DockTree, RequestClose},
    window::{PrimaryWindow, WindowCloseRequested},
};

use crate::{
    open::OpenProject,
    project::{BevyVersion, Project},
    settings::RecentProjects,
    trust::{is_trusted, ProjectTrust},
    types::{Activity, ProjectTypes},
};

/// Names the open [`Project`] in the status bar, remembers it as a recent project, compares its Bevy
/// version with the editor's, and closes the window. The app's `WindowPlugin` must not close it.
pub struct ProjectShellPlugin;

impl Plugin for ProjectShellPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(EditorBevyVersion(BevyVersion::of_editor()))
            .init_resource::<VersionMismatch>()
            .add_editor_status_item("project.name", EditorStatusItem::left(-20, project_name))
            .add_editor_status_item(
                "editor.bevy_version",
                EditorStatusItem::middle(0, editor_version),
            )
            .add_editor_status_item(
                "project.bevy_version",
                EditorStatusItem::middle(10, version_status),
            )
            .add_systems(Startup, remember_project)
            .add_systems(
                Update,
                (
                    close_window,
                    compare_versions,
                    show_mismatch,
                    show_project_name,
                    show_version_status,
                )
                    .chain(),
            )
            .add_systems(
                Update,
                select_panel.run_if(resource_exists::<PanelToSelect>),
            );
    }
}

/// The Bevy version the project is compared with.
#[derive(Resource)]
pub struct EditorBevyVersion(pub BevyVersion);

/// The project's Bevy version when it is not the editor's.
#[derive(Resource, Default, Debug, PartialEq)]
pub struct VersionMismatch(pub Option<BevyVersion>);

#[derive(Component, Default, Clone)]
struct ProjectName;

/// Marker for the status bar item that is shown for a project on another Bevy version.
#[derive(Component, Default, Clone)]
pub struct VersionStatus;

/// Marker for the dialog that names both Bevy versions.
#[derive(Component, Default, Clone)]
pub struct VersionDialog;

/// Quits like the menu entry when the main window is closed, so that unsaved changes are asked about.
fn close_window(
    mut closed: MessageReader<WindowCloseRequested>,
    main: Query<(), With<PrimaryWindow>>,
    mut commands: Commands,
) {
    for WindowCloseRequested { window } in closed.read() {
        if main.contains(*window) {
            commands.run_operation::<Quit>();
        } else {
            commands.entity(*window).try_despawn();
        }
    }
}

fn project_name() -> impl Scene {
    bsn! {
        @caption("")
        ProjectName
    }
}

fn editor_version() -> impl Scene {
    let version = format!("Bevy {}", BevyVersion::of_editor().version);
    bsn! { @caption(version) }
}

fn version_status() -> impl Scene {
    bsn! {
        @caption("")
        VersionStatus
        Node {
            display: Display::None,
        }
    }
}

fn remember_project(
    project: Res<Project>,
    mut recent: ResMut<RecentProjects>,
    mut menus: ResMut<EditorMenus>,
    mut commands: Commands,
) {
    recent.add(&project.folder);
    commands.queue(SaveSettingsSync::IfChanged);
    let entries: Vec<_> = recent
        .others(Some(&project.folder))
        .into_iter()
        .map(|folder| {
            let folder = folder.to_string_lossy().into_owned();
            EditorMenuEntry::operation::<OpenProject>()
                .with_label(folder.clone())
                .with_args(OpenProject::args(folder))
        })
        .collect();
    if !entries.is_empty() {
        menus
            .menu_mut(EditorMenus::PROJECT)
            .push(EditorMenuEntry::submenu("Open Recent", entries));
    }
}

/// Reads the project's version at the start and after every build, which can change the lock file.
fn compare_versions(
    project: Res<Project>,
    editor: Res<EditorBevyVersion>,
    types: Option<Res<ProjectTypes>>,
    trust: Option<Res<ProjectTrust>>,
    mut compared: Local<Option<bool>>,
    mut mismatch: ResMut<VersionMismatch>,
) {
    let building = types
        .is_some_and(|types| matches!(types.activity, Activity::Building(_) | Activity::Asking));
    if building && compared.is_some() {
        *compared = Some(false);
        return;
    }
    if *compared == Some(true) {
        return;
    }
    *compared = Some(true);
    let other = project
        .bevy_version(is_trusted(trust))
        .filter(|version| !version.matches(&editor.0));
    mismatch.set_if_neq(VersionMismatch(other));
}

fn show_mismatch(
    project: Res<Project>,
    editor: Res<EditorBevyVersion>,
    mismatch: Res<VersionMismatch>,
    dialogs: Query<Entity, With<VersionDialog>>,
    overlay: Single<Entity, With<InspectorOverlay>>,
    mut shown: Local<Option<BevyVersion>>,
    mut commands: Commands,
) {
    if *shown == mismatch.0 {
        return;
    }
    shown.clone_from(&mismatch.0);
    for dialog in &dialogs {
        commands.entity(dialog).despawn();
    }
    if let Some(version) = &mismatch.0 {
        let dialog = version_dialog(&project.name, version, &editor.0);
        spawn_dialog(&mut commands, *overlay, dialog);
    }
}

/// The key of a panel whose tab is selected once the dock has it.
#[derive(Resource)]
struct PanelToSelect(&'static str);

/// Opens the panel under `key` and selects its tab.
pub fn show_panel(world: &mut World, key: &'static str) {
    if let Some(mut panels) = world.get_resource_mut::<InspectorPanels>() {
        panels.set_open(key, true);
        world.insert_resource(PanelToSelect(key));
    }
}

fn select_panel(
    panel: Res<PanelToSelect>,
    mut docks: Query<&mut DockTree>,
    mut commands: Commands,
) {
    for mut dock in &mut docks {
        if let Some((group, tab)) = dock.find_panel(panel.0) {
            if dock.leaf(group).and_then(DockLeaf::active) != Some(tab)
                && let Err(error) = dock.set_active(group, tab)
            {
                warn!("the panel {} cannot be selected: {error:?}", panel.0);
            }
            commands.remove_resource::<PanelToSelect>();
        }
    }
}

/// Spawns `dialog` on top of the editor's panels.
pub fn spawn_dialog(commands: &mut Commands, overlay: Entity, dialog: impl Scene) {
    commands
        .entity(overlay)
        .queue_spawn_related_scenes::<Children>(vec![dialog]);
}

/// Lets a text go on in the next line inside of a word, so that long names stay in their dialog.
/// It leaves `min_width` alone, since a text is measured with that width if it has one.
pub fn break_anywhere() -> impl Scene {
    bsn! {
        TextLayout {
            linebreak: LineBreak::WordOrCharacter,
        }
        Node {
            flex_shrink: 1.0,
        }
    }
}

fn version_dialog(
    project: &str,
    version: &BevyVersion,
    editor: &BevyVersion,
) -> impl Scene + use<> {
    let project_line = format!("{project} uses Bevy {version}.");
    let editor_line = format!("This editor is made for Bevy {editor}.");
    bsn! {
        @FeathersDialog {
            @width: px(460),
            @contents: bsn_list! {
                @FeathersDialogHeader Children [
                    @caption("Different Bevy version")
                    --
                    @FeathersDialogClose
                ]
                --
                @FeathersDialogBody
                Node {
                    row_gap: px(6),
                }
                Children [
                    @label(project_line)
                    @break_anywhere()
                    --
                    @label(editor_line)
                    --
                    @label("Types that differ between the two can show wrong fields or be missing.")
                ]
                --
                @FeathersDialogFooter Children [
                    @FeathersButton {
                        @caption: bsn! { @caption("Quit") },
                    }
                    on(|_: On<Activate>, mut commands: Commands| {
                        commands.run_operation::<Quit>();
                    })
                    --
                    @FeathersButton {
                        @caption: bsn! { @caption("Continue") },
                        @variant: ButtonVariant::Primary,
                    }
                    on(|activate: On<Activate>, mut commands: Commands| {
                        commands.trigger(RequestClose { source: activate.event_target() });
                    })
                ]
            }
        }
        VersionDialog
        on(|close: On<RequestClose>, mut commands: Commands| {
            commands.entity(close.event_target()).despawn();
        })
    }
}

fn show_project_name(project: Res<Project>, mut texts: Query<&mut Text, With<ProjectName>>) {
    for mut text in &mut texts {
        if text.0 != project.name {
            text.0.clone_from(&project.name);
        }
    }
}

fn show_version_status(
    mismatch: Res<VersionMismatch>,
    mut texts: Query<(&mut Text, &mut Node), With<VersionStatus>>,
) {
    let (status, display) = match &mismatch.0 {
        Some(version) => (format!("The project uses {version}"), Display::Flex),
        None => (String::new(), Display::None),
    };
    for (mut text, mut node) in &mut texts {
        if text.0 != status {
            text.0.clone_from(&status);
        }
        if node.display != display {
            node.display = display;
        }
    }
}
