//! The dialogs for extensions.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

use bevy::{
    editor::{
        extension::{
            EditorExtensions, ExtensionId, ExtensionObstacle, InstallError, ListedExtension,
            RefusedExtension,
        },
        is_unattended, open_editor_dialog, EditorShellAppExt, EditorStatusItem, FileType,
        FileTypes, ProjectFiles,
    },
    feathers::{
        constants::size,
        controls::{
            ButtonVariant, FeathersButton, FeathersDialog, FeathersDialogBody, FeathersDialogClose,
            FeathersDialogFooter, FeathersDialogHeader, FeathersScrollbar, FeathersTextInput,
            FeathersTextInputContainer, FeathersToggleSwitch,
        },
        display::{caption, label, label_dim},
        font_styles::InheritableFont,
    },
    input::keyboard::KeyboardInput,
    input_focus::{AutoFocus, FocusCause, FocusedInput, InputFocus},
    inspector::{
        operation_tooltip::{described_tooltip, TooltipParts},
        overlay::InspectorOverlay,
    },
    operations::prelude::*,
    prelude::*,
    text::{EditableText, EditableTextSystems, TextEdit},
    ui::{Checked, InteractionDisabled},
    ui_widgets::{
        popover::PopoverSide, Activate, ControlOrientation, ModalDialog, RequestClose, ScrollArea,
        ValueChange,
    },
};

use super::{
    install,
    operations::{
        named, RemoveExtension, RestartEditor, RetryExtension, ShowExtensions, TrustExtension,
        UseExtension,
    },
    remove, ProjectExtensions,
};
use crate::{
    open::from_home,
    shell::{break_anywhere, spawn_dialog},
    trust::{trust_button, TrustProject},
};

/// The most files that the dialog for a new extension lists.
const MOST_FILES: usize = 200;
const INSTALL: &str = "install";

pub fn build(app: &mut App) {
    let mut types = app.world_mut().get_resource_or_init::<FileTypes>();
    let extension = FileType::new("Extension", ["bext"]).on_open(open_from_files);
    types.register("extension", extension.with_files_outside_assets());
    app.add_editor_status_item("project.extensions", EditorStatusItem::right(-20, status))
        .add_systems(
            Update,
            (
                show_refused,
                (
                    ask_next,
                    rebuild.run_if(resource_exists_and_changed::<ProjectExtensions>),
                    show_status,
                )
                    .chain()
                    .run_if(resource_exists::<ProjectExtensions>),
                list_files,
            ),
        )
        .add_systems(PostUpdate, fill_file_input.before(EditableTextSystems));
}

/// Marker for the dialog that lists the extensions that were not loaded.
#[derive(Component, Default, Clone)]
pub struct RefusedDialog;

/// Marker for the dialog that lists all extensions.
#[derive(Component, Default, Clone)]
pub struct ExtensionsDialog;

/// The dialog that asks whether the user trusts an extension.
#[derive(Component)]
pub struct TrustDialog {
    /// The content that the question is about.
    pub id: ExtensionId,
    /// Whether the project shall use the extension if it is trusted.
    uses: bool,
    /// Whether the list of the extensions was open before.
    returns: bool,
}

/// The dialog that asks whether to remove an extension.
#[derive(Component)]
pub struct RemoveDialog {
    name: String,
    /// Whether the list of the extensions was open before.
    returns: bool,
}

/// The dialog that asks for the file of an extension.
#[derive(Component)]
pub struct InstallDialog {
    /// The path of the extension that would replace another one, as the user was told.
    warned: Option<String>,
    /// Whether the list of the extensions was open before.
    returns: bool,
}

/// A control in the list of the extensions. Its key is the same after the list was made again.
#[derive(Component, Default, Clone)]
pub struct RowControl(pub String);

/// The switch that lets the project use an extension.
#[derive(Component, Default, Clone)]
struct UseSwitch {
    is_on: bool,
    is_disabled: bool,
}

#[derive(Component, Default, Clone)]
struct ExtensionList;

/// The text input for the path of a file, with the one it starts with.
#[derive(Component, Default, Clone)]
pub struct FileInput(pub String);

/// The list of the files in a folder, with the folder.
#[derive(Component, Default, Clone)]
struct FileList(Option<PathBuf>);

#[derive(Component, Default, Clone)]
struct InstallProblem;

#[derive(Component, Default, Clone)]
struct InstallCaption;

#[derive(Component, Default, Clone)]
struct ExtensionStatus;

/// A text from a package or a project as a single line, so that it cannot pretend to be a part of the
/// dialog around it.
fn plain(text: &str, most: usize) -> String {
    let is_hidden = |letter: char| {
        letter.is_control()
            || matches!(letter, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    let text = text.replace(is_hidden, " ");
    let words: Vec<_> = text.split_whitespace().collect();
    let line = words.join(" ");
    match line.char_indices().nth(most) {
        Some((end, _)) => format!("{}...", &line[..end]),
        None => line,
    }
}

/// The name of a file in a button. A long one keeps its end, where the version is.
pub(super) fn short_file_name(name: &str) -> String {
    let name: Vec<char> = plain(name, usize::MAX).chars().collect();
    let text = |part: &[char]| part.iter().collect::<String>();
    match name.len() {
        ..=48 => text(&name),
        length => format!("{}...{}", text(&name[..24]), text(&name[length - 21..])),
    }
}

/// The name of an extension with its version.
fn title(name: &str, version: &str) -> String {
    [plain(name, 64), plain(version, 64)].join(" ")
}

/// Runs an operation for a button and shows its problem in the list.
fn act(world: &mut World, id: &str, args: OperationArgs) {
    let problem = match world.run_operation_for_reply(id, args) {
        Ok((_, reply)) => reply.problem,
        Err(error) => Some(error.to_string()),
    };
    let mut extensions = world.resource_mut::<ProjectExtensions>();
    extensions.set_changed();
    if problem.is_some() {
        extensions.message = problem;
    }
}

fn dialogs<T: Component>(world: &mut World) -> Vec<Entity> {
    let mut dialogs = world.query_filtered::<Entity, With<T>>();
    dialogs.iter(world).collect()
}

/// Closes the dialogs with `T` and returns whether there was one.
pub fn close<T: Component>(world: &mut World) -> bool {
    let open = dialogs::<T>(world);
    for dialog in &open {
        world.despawn(*dialog);
    }
    !open.is_empty()
}

/// Shows the list of the extensions, in place of one that is open, and moves the focus to the control with
/// the key `focus`.
pub fn show_extensions(world: &mut World, focus: Option<&str>) -> Option<Entity> {
    let extensions = world.get_resource::<ProjectExtensions>()?;
    let scene = extensions_dialog(extensions, world.resource::<EditorExtensions>());
    let mut lists = world.query_filtered::<&ScrollPosition, With<ExtensionList>>();
    let scrolled = lists.iter(world).next().cloned();
    let scrolled = scrolled.unwrap_or_default();
    let old = dialogs::<ExtensionsDialog>(world);
    let dialog = open_editor_dialog(world, scene)?;
    for old in old {
        world.despawn(old);
    }
    let mut lists = world.query_filtered::<&mut ScrollPosition, With<ExtensionList>>();
    for mut list in lists.iter_mut(world) {
        list.0 = scrolled.0;
    }
    let mut switches = world.query::<(Entity, &UseSwitch)>();
    let switches: Vec<_> = switches
        .iter(world)
        .map(|(entity, of)| (entity, of.clone()))
        .collect();
    for (entity, UseSwitch { is_on, is_disabled }) in switches {
        let mut switch = world.entity_mut(entity);
        if is_on {
            switch.insert(Checked);
        }
        if is_disabled {
            switch.insert(InteractionDisabled);
        }
    }
    if let Some(focus) = focus {
        let mut controls = world.query::<(Entity, &RowControl)>();
        let mut find = |key: &str| {
            let mut controls = controls.iter(world);
            controls
                .find(|(_, control)| control.0 == key)
                .map(|(entity, _)| entity)
        };
        let row = focus
            .split_once('/')
            .map(|(name, _)| control_key(name, "use"));
        let control = find(focus)
            .or_else(|| find(&row?))
            .or_else(|| find(INSTALL));
        let mut focused = world.get_resource_or_init::<InputFocus>();
        if let Some(control) = control {
            focused.set(control, FocusCause::Navigated);
        }
    }
    Some(dialog)
}

/// Shows what changed in the list if it is open.
fn rebuild(world: &mut World) {
    if dialogs::<ExtensionsDialog>(world).is_empty() {
        return;
    }
    let focused = world.get_resource::<InputFocus>().and_then(InputFocus::get);
    let control = focused.and_then(|focused| world.get::<RowControl>(focused));
    let key = control.map_or_else(|| INSTALL.to_owned(), |control| control.0.clone());
    show_extensions(world, Some(&key));
}

fn extensions_dialog(
    extensions: &ProjectExtensions,
    loaded: &EditorExtensions,
) -> impl Scene + use<> {
    let is_available = extensions.unavailable.is_none();
    let empty = "No extension is installed. Install one from a .bext file.";
    let notes = match &extensions.unavailable {
        Some(reason) => vec![reason.clone()],
        None => {
            let none = extensions.arguments.none;
            let off = none.then(|| "This editor was started without extensions.".to_owned());
            let is_untrusted = !extensions.is_project_trusted;
            let untrusted =
                "The extensions of the project are off, because you did not say that you trust \
                the project.";
            let problems: Vec<_> = extensions.problems().map(ToOwned::to_owned).collect();
            let restart = extensions
                .needs_restart()
                .then(|| match problems.is_empty() {
                    true => "Restart the editor for the changes to take effect.".to_owned(),
                    false => "Restart the editor when that is solved.".to_owned(),
                });
            let is_empty = extensions.list.is_empty() && problems.is_empty();
            let others = [
                off,
                is_untrusted.then(|| untrusted.to_owned()),
                restart,
                is_empty.then(|| empty.to_owned()),
            ];
            let message = extensions.message.clone().into_iter();
            message
                .chain(problems)
                .chain(others.into_iter().flatten())
                .collect()
        }
    };
    let notes: Vec<_> = notes
        .iter()
        .map(|note| {
            let note = plain(note, 600);
            bsn! {
                @label(note)
                @break_anywhere()
            }
        })
        .collect();
    let rows = extensions.list.iter();
    let rows: Vec<_> = rows
        .map(|listed| extension_row(extensions, listed, loaded))
        .collect();
    let restart = extensions.needs_restart().then(|| {
        bsn_list! {
            @FeathersButton {
                @caption: bsn! { @caption("Restart Editor") },
            }
            RowControl({"restart".to_owned()})
            on(|_: On<Activate>, mut commands: Commands| {
                commands.queue(|world: &mut World| act(world, RestartEditor::ID, OperationArgs::new()));
            })
        }
    });
    let trust = (!extensions.is_project_trusted).then(|| {
        bsn_list! {
            @FeathersButton {
                @caption: bsn! { @caption(TrustProject::LABEL) },
            }
            RowControl({"project".to_owned()})
            @trust_button()
        }
    });
    let install = is_available.then(|| {
        bsn_list! {
            @FeathersButton {
                @caption: bsn! { @caption("Install...") },
            }
            RowControl({INSTALL.to_owned()})
            on(|_: On<Activate>, mut commands: Commands| {
                commands.queue(|world: &mut World| _ = ask_for_file(world, None));
            })
        }
    });
    bsn! {
        @FeathersDialog {
            @width: px(620),
            @contents: bsn_list! {
                @FeathersDialogHeader Children [
                    @caption("Extensions")
                    --
                    @FeathersDialogClose
                ]
                --
                @FeathersDialogBody
                Node {
                    row_gap: px(10),
                }
                Children [
                    {notes}
                    --
                    Node
                    Children [
                        #extensions
                        Node {
                            flex_direction: FlexDirection::Column,
                            flex_grow: 1.0,
                            flex_basis: px(0),
                            max_height: vh(55),
                            row_gap: px(16),
                            padding: UiRect::new(px(0), px(14), px(4), px(4)),
                            overflow: Overflow::scroll_y(),
                        }
                        ScrollArea
                        ExtensionList
                        Children [
                            {rows}
                        ]
                        --
                        @FeathersScrollbar {
                            @target: #extensions,
                            @orientation: {ControlOrientation::Vertical}
                        }
                        Node {
                            position_type: PositionType::Absolute,
                            right: px(2),
                            top: px(0),
                            bottom: px(0),
                            width: px(6),
                        }
                    ]
                ]
                --
                @FeathersDialogFooter Children [
                    {install}
                    --
                    {restart}
                    --
                    {trust}
                    --
                    @FeathersButton {
                        @caption: bsn! { @caption("Close") },
                        @variant: ButtonVariant::Primary,
                    }
                    RowControl({"close".to_owned()})
                    on(|activate: On<Activate>, mut commands: Commands| {
                        commands.trigger(RequestClose { source: activate.event_target() });
                    })
                ]
            }
        }
        ExtensionsDialog
        on(|close: On<RequestClose>, mut commands: Commands| {
            commands.entity(close.event_target()).despawn();
        })
    }
}

fn extension_row(
    extensions: &ProjectExtensions,
    listed: &ListedExtension,
    loaded: &EditorExtensions,
) -> impl Scene + use<> {
    let installed = listed.installed.as_ref();
    let name = listed.name.clone();
    let version = installed.map(|installed| installed.id.version.as_str());
    let title = title(&name, version.unwrap_or_default());
    let details = installed.map_or_else(Vec::new, |installed| {
        let authors = installed.info.authors.join(", ");
        [&installed.info.description, &authors]
            .into_iter()
            .filter(|text| !text.trim().is_empty())
            .map(|text| {
                let text = plain(text, 300);
                bsn! {
                    @label_dim(text)
                    @break_anywhere()
                }
            })
            .collect()
    });
    let status = plain(&extensions.status(listed, loaded), 600);
    let cannot_start = matches!(
        listed.obstacle,
        Some(ExtensionObstacle::NotInstalled | ExtensionObstacle::Unfit(_))
    );
    let is_on = listed.used.is_some();
    let is_disabled = !is_on && cannot_start;
    let is_other =
        version.filter(|version| listed.used.as_deref().is_some_and(|used| used != *version));
    let buttons = [
        is_other.map(|version| {
            let text = format!("Use {}", plain(version, 16));
            (
                text,
                "version",
                UseExtension::ID,
                UseExtension::args(name.clone(), true),
            )
        }),
        match &listed.obstacle {
            Some(ExtensionObstacle::EndedEditor) => {
                let text = "Try Again".to_owned();
                Some((text, "retry", RetryExtension::ID, named(name.clone())))
            }
            Some(ExtensionObstacle::NotAsked | ExtensionObstacle::NotTrusted)
                if listed.used.is_some() =>
            {
                let text = "Trust...".to_owned();
                Some((text, "trust", TrustExtension::ID, named(name.clone())))
            }
            _ => None,
        },
        (listed.obstacle != Some(ExtensionObstacle::NotInstalled)).then(|| {
            let text = "Remove".to_owned();
            (text, "remove", RemoveExtension::ID, named(name.clone()))
        }),
    ];
    let buttons = buttons.into_iter().flatten();
    let buttons: Vec<_> = buttons
        .map(|(text, key, id, args)| row_button(text, control_key(&name, key), id, args))
        .collect();
    let key = control_key(&name, "use");
    bsn! {
        Node {
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
            row_gap: px(4),
        }
        Children [
            Node {
                align_items: AlignItems::Center,
                justify_content: JustifyContent::SpaceBetween,
                column_gap: px(12),
            }
            Children [
                @label(title)
                @break_anywhere()
                --
                Node {
                    align_items: AlignItems::Center,
                    flex_shrink: 0.0,
                    column_gap: px(8),
                }
                Children [
                    @label("Use in this project")
                    --
                    @FeathersToggleSwitch
                    RowControl({key})
                    UseSwitch {
                        is_on: {is_on},
                        is_disabled: {is_disabled},
                    }
                    on(move |change: On<ValueChange<bool>>, mut commands: Commands| {
                        let args = UseExtension::args(name.clone(), change.value);
                        commands.queue(move |world: &mut World| act(world, UseExtension::ID, args));
                    })
                ]
            ]
            --
            {details}
            --
            Node {
                align_items: AlignItems::Center,
                justify_content: JustifyContent::SpaceBetween,
                column_gap: px(12),
            }
            Children [
                @label(status)
                @break_anywhere()
                --
                Node {
                    flex_shrink: 0.0,
                    column_gap: px(6),
                }
                Children [
                    {buttons}
                ]
            ]
        ]
    }
}

pub fn control_key(name: &str, control: &str) -> String {
    format!("{name}/{control}")
}

fn row_button(text: String, key: String, id: &'static str, args: OperationArgs) -> impl Scene {
    bsn! {
        @FeathersButton {
            @caption: bsn! { @caption(text) },
        }
        RowControl({key})
        on(move |_: On<Activate>, mut commands: Commands| {
            let args = args.clone();
            commands.queue(move |world: &mut World| act(world, id, args));
        })
    }
}

/// Asks whether the user trusts the installed extension `name`. With `uses`, the project uses it if they
/// do. Returns the dialog.
pub fn ask_about_trust(world: &mut World, name: &str, uses: bool) -> Option<Entity> {
    let mut extensions = world.resource_mut::<ProjectExtensions>();
    extensions.questions.retain(|other| other != name);
    let listed = extensions.get(name)?;
    let installed = listed.installed.as_ref()?;
    let id = installed.id.clone();
    let trusted_before = listed.trusted_before.as_deref();
    let scene = trust_dialog(&id, &installed.info.authors, trusted_before);
    let dialog = open_editor_dialog(world, scene)?;
    close::<TrustDialog>(world);
    let returns = close::<ExtensionsDialog>(world);
    world
        .entity_mut(dialog)
        .insert(TrustDialog { id, uses, returns });
    Some(dialog)
}

fn trust_dialog(
    id: &ExtensionId,
    authors: &[String],
    trusted_before: Option<&str>,
) -> impl Scene + use<> {
    let before = trusted_before.map(|before| {
        let name = title(&id.name, before);
        let text = format!("You trusted {name} before. This is another file with other content.");
        bsn_list! {
            @label(text)
            @break_anywhere()
        }
    });
    let title = title(&id.name, &id.version);
    let authors = plain(&authors.join(", "), 300);
    let authors = match authors.is_empty() {
        true => "Its file names no authors.".to_owned(),
        false => format!("Authors, as its file says: {authors}"),
    };
    bsn! {
        @FeathersDialog {
            @width: px(480),
            @contents: bsn_list! {
                @FeathersDialogHeader Children [
                    @caption("Do you trust this extension?")
                    --
                    @FeathersDialogClose
                ]
                --
                @FeathersDialogBody
                Node {
                    row_gap: px(6),
                }
                Children [
                    @label(title)
                    @break_anywhere()
                    --
                    @label_dim(authors)
                    @break_anywhere()
                    --
                    {before}
                    --
                    @label("An extension is a program that runs with all of your rights. It can read, change \
                        and delete your files and use the network.")
                    --
                    @label("Only trust it if you know where its file is from. Nobody has checked it.")
                ]
                --
                @FeathersDialogFooter Children [
                    @FeathersButton {
                        @caption: bsn! { @caption("Trust and Run") },
                    }
                    RowControl({"trust".to_owned()})
                    on(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(|world: &mut World| answer(world, Some(true)));
                    })
                    --
                    @FeathersButton {
                        @caption: bsn! { @caption("Don't Run") },
                        @variant: ButtonVariant::Primary,
                    }
                    RowControl({"distrust".to_owned()})
                    AutoFocus
                    on(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(|world: &mut World| answer(world, Some(false)));
                    })
                ]
            }
        }
        on(|_: On<RequestClose>, mut commands: Commands| {
            commands.queue(|world: &mut World| answer(world, None));
        })
    }
}

/// Keeps what the user said about the extension in the dialog. Nothing is kept if they closed it.
fn answer(world: &mut World, trusted: Option<bool>) {
    let Some(entity) = dialogs::<TrustDialog>(world).first().copied() else {
        return;
    };
    let Some(TrustDialog { id, uses, returns }) = world.entity_mut(entity).take() else {
        return;
    };
    world.despawn(entity);
    let mut extensions = world.resource_mut::<ProjectExtensions>();
    if let (Some(trusted), Some(store)) = (trusted, &extensions.store) {
        let kept = store.answer(&id, trusted);
        let kept = kept.map_err(|error| format!("Your answer cannot be kept: {error}"));
        let written = kept.and_then(|()| match trusted && uses {
            true => extensions.write_used(&id.name, Some(&id.version)),
            false => Ok(()),
        });
        extensions.message = written.err();
        extensions.refresh();
    }
    let is_last = extensions.questions.is_empty();
    if returns || (is_last && trusted == Some(true)) {
        show_extensions(world, Some(&control_key(&id.name, "use")));
    }
}

/// Asks whether to remove the installed extension `name`, with what is lost. Returns the dialog.
pub fn ask_about_removal(world: &mut World, listed: &ListedExtension) -> Option<Entity> {
    let dialog = open_editor_dialog(world, remove_dialog(listed))?;
    close::<RemoveDialog>(world);
    let returns = close::<ExtensionsDialog>(world);
    let name = listed.name.clone();
    world
        .entity_mut(dialog)
        .insert(RemoveDialog { name, returns });
    Some(dialog)
}

fn remove_dialog(listed: &ListedExtension) -> impl Scene + use<> {
    let installed = listed.installed.as_ref();
    let version = installed.map_or("", |installed| installed.id.version.as_str());
    let title = title(&listed.name, version);
    let used = listed.used.as_ref().map(|_| {
        bsn_list! {
            @label("This project uses it. It still names the extension then, which is off until it is \
                installed again.")
        }
    });
    let trusted = listed.is_trusted.then(|| {
        bsn_list! {
            @label("You trust it. The editor asks again when it is installed again.")
        }
    });
    bsn! {
        @FeathersDialog {
            @width: px(460),
            @contents: bsn_list! {
                @FeathersDialogHeader Children [
                    @caption("Remove this extension?")
                    --
                    @FeathersDialogClose
                ]
                --
                @FeathersDialogBody
                Node {
                    row_gap: px(6),
                }
                Children [
                    @label(title)
                    @break_anywhere()
                    --
                    @label_dim("It is removed for all of your projects.")
                    --
                    {used}
                    --
                    {trusted}
                ]
                --
                @FeathersDialogFooter Children [
                    @FeathersButton {
                        @caption: bsn! { @caption("Remove") },
                    }
                    RowControl({"remove".to_owned()})
                    on(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(|world: &mut World| end_removal(world, true));
                    })
                    --
                    @FeathersButton {
                        @caption: bsn! { @caption("Keep") },
                        @variant: ButtonVariant::Primary,
                    }
                    RowControl({"keep".to_owned()})
                    AutoFocus
                    on(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(|world: &mut World| end_removal(world, false));
                    })
                ]
            }
        }
        on(|_: On<RequestClose>, mut commands: Commands| {
            commands.queue(|world: &mut World| end_removal(world, false));
        })
    }
}

fn end_removal(world: &mut World, removes: bool) {
    let Some(entity) = dialogs::<RemoveDialog>(world).first().copied() else {
        return;
    };
    let Some(RemoveDialog { name, returns }) = world.entity_mut(entity).take() else {
        return;
    };
    world.despawn(entity);
    let error = removes.then(|| remove(world, &name).err()).flatten();
    let is_failed = error.is_some();
    if is_failed {
        world.resource_mut::<ProjectExtensions>().message = error;
    }
    if returns || is_failed {
        show_extensions(world, Some(&control_key(&name, "remove")));
    }
}

/// Tells which extensions are off since an editor ended, and then asks about the ones the user does not
/// know. Waits while another dialog is open.
fn ask_next(world: &mut World) {
    let extensions = world.resource::<ProjectExtensions>();
    if (extensions.ended.is_empty() && extensions.questions.is_empty())
        || is_unattended(world)
        || dialogs::<InspectorOverlay>(world).is_empty()
        || !dialogs::<ModalDialog>(world).is_empty()
    {
        return;
    }
    let mut extensions = world.resource_mut::<ProjectExtensions>();
    let ended = core::mem::take(&mut extensions.ended);
    if let Some(first) = ended.first() {
        let names: Vec<_> = ended.iter().map(|id| id.name.as_str()).collect();
        extensions.message = Some(format!(
            "An editor ended while it was starting. These extensions are off now: {}.",
            names.join(", ")
        ));
        let store = extensions.store.clone();
        let is_shown = show_extensions(world, Some(&control_key(&first.name, "retry"))).is_some();
        if let Some(store) = store.filter(|_| is_shown)
            && let Err(error) = store.set_told(&ended)
        {
            warn!("The editor tells about the extensions again next time: {error}");
        }
        return;
    }
    if let Some(name) = extensions.questions.pop_front() {
        ask_about_trust(world, &name, false);
    }
}

/// Opens the dialog for the file at `path` of the Project Files panel.
fn open_from_files(world: &mut World, path: &str) {
    let file = world.resource::<ProjectFiles>().place(path);
    let extensions = world.get_resource::<ProjectExtensions>();
    match extensions.is_some_and(|extensions| extensions.unavailable.is_none()) {
        true => ask_for_file(world, Some(&file)),
        false => show_extensions(world, None),
    };
}

/// Asks which extension to install, starting with `file`. Returns the dialog.
pub fn ask_for_file(world: &mut World, file: Option<&Path>) -> Option<Entity> {
    let home = || env::var_os("HOME").or_else(|| env::var_os("USERPROFILE"));
    let path = match file {
        Some(file) => file.display().to_string(),
        None => folder_text(Path::new(&home().unwrap_or_default())),
    };
    let dialog = open_editor_dialog(world, install_dialog(path))?;
    close::<InstallDialog>(world);
    let returns = close::<ExtensionsDialog>(world);
    let warned = None;
    world
        .entity_mut(dialog)
        .insert(InstallDialog { warned, returns });
    Some(dialog)
}

/// The path of a folder with a separator at its end.
fn folder_text(folder: &Path) -> String {
    folder.join("").display().to_string()
}

fn install_dialog(path: String) -> impl Scene {
    bsn! {
        @FeathersDialog {
            @width: px(520),
            @contents: bsn_list! {
                @FeathersDialogHeader Children [
                    @caption("Install Extension")
                    --
                    @FeathersDialogClose
                ]
                --
                @FeathersDialogBody
                Node {
                    row_gap: px(8),
                }
                Children [
                    @label("The path of the .bext file")
                    --
                    @FeathersTextInputContainer
                    Children [
                        @FeathersTextInput
                        FileInput({path})
                        on(|mut key: On<FocusedInput<KeyboardInput>>, mut commands: Commands| {
                            let submits = matches!(key.input.key_code, KeyCode::Enter | KeyCode::NumpadEnter);
                            if submits && key.input.state.is_pressed() && !key.input.repeat {
                                key.propagate(false);
                                commands.queue(accept_typed_file);
                            }
                        })
                    ]
                    --
                    @label("")
                    @break_anywhere()
                    InstallProblem
                    Node {
                        display: Display::None,
                    }
                    --
                    Node
                    Children [
                        #files
                        Node {
                            flex_direction: FlexDirection::Column,
                            flex_grow: 1.0,
                            max_height: vh(35),
                            row_gap: px(4),
                            padding: UiRect::right(px(14)),
                            overflow: Overflow::scroll_y(),
                        }
                        ScrollArea
                        FileList
                        --
                        @FeathersScrollbar {
                            @target: #files,
                            @orientation: {ControlOrientation::Vertical}
                        }
                        Node {
                            position_type: PositionType::Absolute,
                            right: px(2),
                            top: px(0),
                            bottom: px(0),
                            width: px(6),
                        }
                    ]
                    --
                    @label_dim("It is installed for all of your projects. It does not run before a \
                        project uses it and you say that you trust it.")
                ]
                --
                @FeathersDialogFooter Children [
                    @FeathersButton {
                        @caption: bsn! { @caption("Cancel") },
                    }
                    on(|activate: On<Activate>, mut commands: Commands| {
                        commands.trigger(RequestClose { source: activate.event_target() });
                    })
                    --
                    @FeathersButton {
                        @caption: bsn! { @caption("Install") InstallCaption },
                        @variant: ButtonVariant::Primary,
                    }
                    on(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(accept_typed_file);
                    })
                ]
            }
        }
        on(|_: On<RequestClose>, mut commands: Commands| {
            commands.queue(cancel_install);
        })
    }
}

fn cancel_install(world: &mut World) {
    let Some(entity) = dialogs::<InstallDialog>(world).first().copied() else {
        return;
    };
    let dialog = world.entity_mut(entity).take::<InstallDialog>();
    world.despawn(entity);
    if dialog.is_some_and(|dialog| dialog.returns) {
        show_extensions(world, Some(INSTALL));
    }
}

/// Fills a new input with the path it starts with and moves the focus there.
fn fill_file_input(
    mut inputs: Query<(Entity, &FileInput, &mut EditableText), Added<FileInput>>,
    focus: Option<ResMut<InputFocus>>,
) {
    let Some(mut focus) = focus else {
        return;
    };
    for (entity, path, mut text) in &mut inputs {
        text.queue_edit(TextEdit::Insert(path.0.as_str().into()));
        focus.set(entity, FocusCause::Navigated);
    }
}

/// Lists the folder of the path in the input.
fn list_files(
    inputs: Query<&EditableText, With<FileInput>>,
    mut lists: Query<(Entity, &mut FileList)>,
    mut commands: Commands,
) {
    let (Ok(input), Ok((entity, mut list))) = (inputs.single(), lists.single_mut()) else {
        return;
    };
    let text = input.value().to_string();
    let end = text.rfind(['/', '\\']).map_or(0, |end| end + 1);
    let folder = from_home(text[..end].trim_start());
    if list.0.as_ref() == Some(&folder) {
        return;
    }
    let rows: Vec<_> = choices(&folder).into_iter().map(choice_row).collect();
    list.0 = Some(folder);
    commands
        .entity(entity)
        .despawn_related::<Children>()
        .insert(ScrollPosition::default())
        .queue_spawn_related_scenes::<Children>(rows);
}

/// A folder or an extension that can be chosen.
struct Choice {
    name: String,
    path: PathBuf,
    is_folder: bool,
}

/// The folder above `folder`, the folders in it and its extensions.
fn choices(folder: &Path) -> Vec<Choice> {
    if !folder.is_absolute() {
        return Vec::new();
    }
    let mut choices = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let is_folder = path.is_dir();
        let is_package = path.extension().is_some_and(|end| end == "bext");
        if !name.starts_with('.') && (is_folder || is_package) {
            choices.push(Choice {
                name,
                path,
                is_folder,
            });
        }
    }
    choices.sort_by_key(|choice| (choice.is_folder, choice.name.to_lowercase()));
    choices.truncate(MOST_FILES);
    let parent = folder.parent().map(|parent| Choice {
        name: "..".to_owned(),
        path: parent.to_owned(),
        is_folder: true,
    });
    parent.into_iter().chain(choices).collect()
}

fn choice_row(choice: Choice) -> impl Scene {
    let Choice {
        name,
        path,
        is_folder,
    } = choice;
    let name = short_file_name(&name);
    let shown = match is_folder {
        true => format!("{name}/"),
        false => name,
    };
    bsn! {
        @FeathersButton {
            @caption: bsn! { @caption(shown) },
        }
        Node {
            justify_content: JustifyContent::Start,
            flex_shrink: 0.0,
        }
        on(move |_: On<Activate>, mut commands: Commands| {
            let path = path.clone();
            commands.queue(move |world: &mut World| choose(world, &path, is_folder));
        })
    }
}

/// Shows what is in a folder, or installs an extension.
fn choose(world: &mut World, path: &Path, is_folder: bool) {
    let text = match is_folder {
        true => folder_text(path),
        false => path.display().to_string(),
    };
    let mut inputs = world.query_filtered::<(Entity, &mut EditableText), With<FileInput>>();
    let Ok((entity, mut input)) = inputs.single_mut(world) else {
        return;
    };
    input.queue_edit(TextEdit::SelectAll);
    input.queue_edit(TextEdit::Insert(text.as_str().into()));
    if let Some(mut focus) = world.get_resource_mut::<InputFocus>() {
        focus.set(entity, FocusCause::Navigated);
    }
    if !is_folder {
        accept_file(world, text);
    }
}

fn accept_typed_file(world: &mut World) {
    let mut inputs = world.query_filtered::<&EditableText, With<FileInput>>();
    if let Ok(input) = inputs.single(world) {
        let path = input.value().to_string();
        accept_file(world, path.trim().to_owned());
    }
}

/// Installs the extension in the file at `path`. It replaces another one only when the user accepts the
/// path a second time.
fn accept_file(world: &mut World, path: String) {
    let mut open = world.query::<(Entity, &InstallDialog)>();
    let Ok((entity, dialog)) = open.single(world) else {
        return;
    };
    let is_warned = dialog.warned.as_ref() == Some(&path);
    let error = match install(world, &from_home(&path), is_warned) {
        Ok(installed) => {
            world.despawn(entity);
            show_extensions(world, Some(&control_key(&installed.id.name, "use")));
            return;
        }
        Err(error) => error,
    };
    let is_in_use = matches!(error, InstallError::InUse { .. });
    if let Some(mut dialog) = world.get_mut::<InstallDialog>(entity) {
        dialog.warned = is_in_use.then_some(path);
    }
    let mut problems = world.query_filtered::<(&mut Text, &mut Node), With<InstallProblem>>();
    for (mut text, mut node) in problems.iter_mut(world) {
        text.0 = plain(&error.to_string(), 600);
        node.display = Display::Flex;
    }
    let mut captions = world.query_filtered::<&mut Text, With<InstallCaption>>();
    for mut text in captions.iter_mut(world) {
        text.0 = if is_in_use { "Replace" } else { "Install" }.to_owned();
    }
}

fn status() -> impl Scene {
    bsn! {
        @FeathersButton {
            @variant: ButtonVariant::Plain,
            @caption: bsn! { @caption("") ExtensionStatus },
        }
        Node {
            display: Display::None,
            height: size::ICON_BUTTON,
            padding: UiRect::horizontal(px(4)),
        }
        InheritableFont {
            font_size: size::SMALL_FONT,
        }
        ExtensionStatusButton
        on(|_: On<Activate>, mut commands: Commands| {
            commands.run_operation::<ShowExtensions>();
        })
        @described_tooltip(PopoverSide::Top, |_, world| {
            let extensions = world.get_resource::<ProjectExtensions>();
            let (label, description) = extensions.and_then(notice).unwrap_or_default();
            TooltipParts {
                label: Some(label),
                description: Some(description),
                ..Default::default()
            }
        })
    }
}

#[derive(Component, Default, Clone)]
struct ExtensionStatusButton;

/// What the status bar says about the extensions of the project, and the details.
pub fn notice(extensions: &ProjectExtensions) -> Option<(String, String)> {
    if extensions.unavailable.is_some() {
        return None;
    }
    let troubles = extensions.troubles();
    let lines: Vec<_> = troubles
        .iter()
        .map(|(name, trouble)| match name {
            Some(name) => format!("{}: {}", plain(name, 64), plain(trouble, 300)),
            None => plain(trouble, 300),
        })
        .collect();
    let text = match troubles[..] {
        [] if extensions.arguments.none => "Extensions are off",
        [] if extensions.needs_restart() => "Extensions changed",
        [] => return None,
        _ => "Check extensions",
    };
    let details = match lines.is_empty() {
        true if extensions.arguments.none => {
            "This editor was started with --no-extensions.".to_owned()
        }
        true => "Restart the editor for the changes to take effect.".to_owned(),
        false => lines.join("\n"),
    };
    Some((text.to_owned(), details))
}

fn show_status(
    extensions: Res<ProjectExtensions>,
    mut texts: Query<&mut Text, With<ExtensionStatus>>,
    mut buttons: Query<&mut Node, With<ExtensionStatusButton>>,
) {
    let (text, display) = match notice(&extensions) {
        Some((text, _)) => (text, Display::Flex),
        None => (String::new(), Display::None),
    };
    for mut shown in &mut texts {
        if shown.0 != text {
            shown.0.clone_from(&text);
        }
    }
    for mut node in &mut buttons {
        if node.display != display {
            node.display = display;
        }
    }
}

fn show_refused(
    loaded: Res<EditorExtensions>,
    overlay: Single<Entity, With<InspectorOverlay>>,
    mut shown: Local<bool>,
    mut commands: Commands,
) {
    if !*shown && !loaded.refused.is_empty() {
        spawn_dialog(&mut commands, *overlay, refused_dialog(&loaded.refused));
    }
    *shown = true;
}

fn refused_dialog(refused: &[RefusedExtension]) -> impl Scene + use<> {
    let rows: Vec<_> = refused
        .iter()
        .map(|refused| refused_row(refused.name(), refused.error.to_string()))
        .collect();
    bsn! {
        @FeathersDialog {
            @width: px(620),
            @contents: bsn_list! {
                @FeathersDialogHeader Children [
                    @caption("Extensions that were not loaded")
                    --
                    @FeathersDialogClose
                ]
                --
                @FeathersDialogBody
                Node {
                    row_gap: px(12),
                }
                Children [
                    {rows}
                ]
                --
                @FeathersDialogFooter Children [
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
        RefusedDialog
        on(|close: On<RequestClose>, mut commands: Commands| {
            commands.entity(close.event_target()).despawn();
        })
    }
}

fn refused_row(name: String, reason: String) -> impl Scene {
    bsn! {
        Node {
            flex_direction: FlexDirection::Column,
            row_gap: px(4),
        }
        Children [
            @label(name)
            @break_anywhere()
            --
            @label_dim(reason)
            @break_anywhere()
        ]
    }
}
