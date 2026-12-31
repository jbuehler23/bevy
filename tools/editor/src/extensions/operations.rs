//! The operations for extensions.

use bevy::{
    editor::{
        cancel_with,
        extension::{InstallError, ListedExtension},
        is_unattended,
        remote::EditorRemoteAppExt,
        EditorMenuAppExt, EditorMenuEntry, EditorMenus,
    },
    operations::prelude::*,
    prelude::*,
};

use super::{dialogs, install, remove, set_used, try_again, ProjectExtensions};
use crate::open::{from_home, open_next_project, NextProject};

pub fn build(app: &mut App) {
    app.register_operation::<ShowExtensions>()
        .register_operation::<InstallExtension>()
        .register_operation::<RemoveExtension>()
        .register_operation::<UseExtension>()
        .register_operation::<TrustExtension>()
        .register_operation::<RetryExtension>()
        .register_operation::<RestartEditor>()
        .add_editor_menu_entry(
            EditorMenus::PROJECT,
            EditorMenuEntry::operation::<ShowExtensions>(),
        )
        .refuse_remote_operation(
            TrustExtension::ID,
            "Only a person can say in the window of the editor that they trust an extension",
        )
        .refuse_remote_operation(
            RestartEditor::ID,
            "It ends this editor. Quit it and start `bevy-editor` again",
        );
}

const NAME: OperationParam = OperationParam::new::<String>("name", "The name of the extension");

/// The arguments that name an extension.
pub fn named(name: impl Into<String>) -> OperationArgs {
    OperationArgs::new().with("name", name.into())
}

fn can_use() -> Option<AvailabilitySystem> {
    Some(AvailabilitySystem::new(
        |_: InRef<OperationArgs>, extensions: Option<Res<ProjectExtensions>>| {
            extensions.is_some_and(|extensions| extensions.unavailable.is_none())
        },
    ))
}

fn cannot_use_reason() -> Option<ReasonSystem> {
    Some(ReasonSystem::new(
        |_: InRef<OperationArgs>, extensions: Option<Res<ProjectExtensions>>| {
            extensions.and_then(|extensions| extensions.unavailable.clone())
        },
    ))
}

fn finish(world: &mut World, result: Result<(), String>) -> OperationOutcome {
    match result {
        Ok(()) => OperationOutcome::Finished,
        Err(problem) => cancel_with(world, problem),
    }
}

/// Shows the installed extensions and the ones the project uses.
pub struct ShowExtensions;

impl Operation for ShowExtensions {
    const ID: &'static str = "extensions.show";
    const LABEL: &'static str = "Extensions...";
    const DESCRIPTION: &'static str =
        "Shows the extensions that are installed or that the project uses";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, world: &mut World| {
            if let Some(mut extensions) = world.get_resource_mut::<ProjectExtensions>() {
                extensions.message = None;
                extensions.refresh();
            }
            match dialogs::show_extensions(world, None) {
                Some(_) => OperationOutcome::Finished,
                None => OperationOutcome::Canceled,
            }
        })
    }
}

/// Installs the extension in the `file` argument for all projects of the user, or asks for a file
/// without one. It does not run before a project uses it and the user trusts it.
pub struct InstallExtension;

impl Operation for InstallExtension {
    const ID: &'static str = "extensions.install";
    const LABEL: &'static str = "Install Extension...";
    const DESCRIPTION: &'static str = "Installs an extension for the editor from a .bext file";
    const PARAMETERS: &'static [OperationParam] = &[
        OperationParam::new::<String>("file", "The path of the .bext file").optional(),
        OperationParam::with_default::<bool>(
            "replace",
            "Whether to replace another version that is installed",
            &|| false,
        ),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(file) = args.get::<String>("file") else {
                return match dialogs::ask_for_file(world, None) {
                    Some(_) => OperationOutcome::Finished,
                    None => OperationOutcome::Canceled,
                };
            };
            let replace = *args.required::<bool>("replace");
            match install(world, &from_home(file.trim()), replace) {
                Ok(installed) => {
                    let mut reply = world.resource_mut::<OperationReply>();
                    reply.set_value(installed.id.name);
                    OperationOutcome::Finished
                }
                Err(error @ InstallError::InUse { .. }) if is_unattended(world) => {
                    cancel_with(world, format!("{error} Set `replace` to do that"))
                }
                Err(error) => cancel_with(world, error.to_string()),
            }
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        can_use()
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        cannot_use_reason()
    }
}

/// Removes an installed extension. The user is asked first if the project uses it or they trust it.
pub struct RemoveExtension;

impl Operation for RemoveExtension {
    const ID: &'static str = "extensions.remove";
    const LABEL: &'static str = "Remove Extension";
    const DESCRIPTION: &'static str = "Removes an extension from this computer. The projects that \
        use it still name it";
    const PARAMETERS: &'static [OperationParam] = &[NAME];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let name = args.required::<String>("name");
            let extensions = world.resource::<ProjectExtensions>();
            let listed = extensions.get(name).cloned();
            let is_wanted = |listed: &ListedExtension| {
                listed.installed.is_some() && (listed.used.is_some() || listed.is_trusted)
            };
            if let Some(listed) = listed.filter(is_wanted)
                && !is_unattended(world)
            {
                return match dialogs::ask_about_removal(world, &listed) {
                    Some(_) => OperationOutcome::Finished,
                    None => cancel_with(world, format!("Nobody can be asked about {name}")),
                };
            }
            let result = remove(world, name);
            finish(world, result)
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        can_use()
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        cannot_use_reason()
    }
}

/// Lets the project use an installed extension, or not. That takes effect with the next start. The first
/// time, the user is asked whether they trust it.
pub struct UseExtension;

impl UseExtension {
    /// The arguments that set whether the project uses the extension `name`.
    pub fn args(name: impl Into<String>, is_used: bool) -> OperationArgs {
        named(name).with("use", is_used)
    }
}

impl Operation for UseExtension {
    const ID: &'static str = "extensions.use";
    const LABEL: &'static str = "Use Extension";
    const DESCRIPTION: &'static str = "Lists an extension in the project's bevy_editor.toml, or \
        removes it there. That takes effect with the next start of the editor";
    const PARAMETERS: &'static [OperationParam] = &[
        NAME,
        OperationParam::with_default::<bool>("use", "Whether the project uses it", &|| true),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let is_used = *args.required::<bool>("use");
            let result = set_used(world, args.required::<String>("name"), is_used);
            finish(world, result)
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        can_use()
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        cannot_use_reason()
    }
}

/// Asks the user whether they trust an installed extension. Only their press on a button in the dialog is
/// an answer.
pub struct TrustExtension;

impl Operation for TrustExtension {
    const ID: &'static str = "extensions.trust";
    const LABEL: &'static str = "Trust Extension...";
    const DESCRIPTION: &'static str = "Asks whether you trust an extension";
    const PARAMETERS: &'static [OperationParam] = &[NAME];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let name = args.required::<String>("name");
            match dialogs::ask_about_trust(world, name, false) {
                Some(_) => OperationOutcome::Finished,
                None => cancel_with(world, format!("Nobody can be asked about {name}")),
            }
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        can_use()
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        cannot_use_reason()
    }
}

/// Lets an extension start again that is off since an editor ended while it was starting.
pub struct RetryExtension;

impl Operation for RetryExtension {
    const ID: &'static str = "extensions.retry";
    const LABEL: &'static str = "Try Extension Again";
    const DESCRIPTION: &'static str =
        "Lets an extension start again that was starting when an editor ended";
    const PARAMETERS: &'static [OperationParam] = &[NAME];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let result = try_again(world, args.required::<String>("name"));
            finish(world, result)
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        can_use()
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        cannot_use_reason()
    }
}

/// Starts the editor again with the same project, so that changes of its extensions take effect. The user
/// is asked about unsaved changes first.
pub struct RestartEditor;

impl Operation for RestartEditor {
    const ID: &'static str = "extensions.restart";
    const LABEL: &'static str = "Restart Editor";
    const DESCRIPTION: &'static str =
        "Starts the editor again with the extensions that the project uses";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, world: &mut World| {
            let next = NextProject {
                folder: world.resource::<ProjectExtensions>().project.folder.clone(),
                with_extensions: true,
            };
            dialogs::close::<dialogs::ExtensionsDialog>(world);
            open_next_project(world, next);
            OperationOutcome::Finished
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        can_use()
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        cannot_use_reason()
    }
}
