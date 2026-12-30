use alloc::{string::String, string::ToString};

use bevy_app::App;
use bevy_ecs::prelude::*;
use bevy_operations::prelude::*;

use super::{
    discard_recovery_copy, question::ask_about, recovery_copies, restore_recovery_copy, Recovery,
    RecoveryFolder, RecoverySettings,
};
use crate::{cancel_with, is_unattended, EditorMenuEntry, EditorMenus};

/// The place in the File menu below the entry that closes a document.
const AFTER_CLOSE: usize = 4;

const COPY: OperationParam = OperationParam::new::<String>("copy", "The `id` of the copy");

pub(super) fn add_recovery_operations(app: &mut App) {
    app.register_operation::<ListRecoveryCopies>()
        .register_operation::<RestoreRecoveryCopy>()
        .register_operation::<DiscardRecoveryCopy>()
        .register_operation::<ToggleRecoveryCopies>();
    let mut menus = app.world_mut().get_resource_or_init::<EditorMenus>();
    menus.menu_mut(EditorMenus::FILE).insert(
        AFTER_CLOSE,
        EditorMenuEntry::operation::<ListRecoveryCopies>(),
    );
}

/// Asks about each copy that is left from an editor that did not end normally. A script gets their list.
pub struct ListRecoveryCopies;

impl Operation for ListRecoveryCopies {
    const ID: &'static str = "document.recovery.list";
    const LABEL: &'static str = "Recover Unsaved Changes...";
    const DESCRIPTION: &'static str =
        "Offers the unsaved changes of an editor that did not end normally";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, world: &mut World| {
            let copies = recovery_copies(world);
            if !is_unattended(world) {
                ask_about(world, copies.iter().map(|copy| copy.id.clone()));
            }
            let mut reply = world.get_resource_or_init::<OperationReply>();
            reply.set_value(copies);
            OperationOutcome::Finished
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |_: InRef<OperationArgs>,
             folder: Option<Res<RecoveryFolder>>,
             unattended: Option<Res<crate::Unattended>>,
             recovery: Res<Recovery>| {
                folder.is_some() && (unattended.is_some() || recovery.left > 0)
            },
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(|_: InRef<OperationArgs>| {
            Some("There are no unsaved changes to recover".to_string())
        }))
    }
}

/// Opens the copy in the argument `copy` as unsaved changes.
pub struct RestoreRecoveryCopy;

impl RestoreRecoveryCopy {
    /// The arguments that restore the copy `id`.
    pub fn args(id: impl Into<String>) -> OperationArgs {
        OperationArgs::new().with("copy", id.into())
    }
}

impl Operation for RestoreRecoveryCopy {
    const ID: &'static str = "document.recovery.restore";
    const LABEL: &'static str = "Restore Recovery Copy";
    const DESCRIPTION: &'static str = "Opens a recovery copy as unsaved changes of its document";
    const PARAMETERS: &'static [OperationParam] = &[COPY];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            match restore_recovery_copy(world, args.required::<String>("copy")) {
                Ok(document) => {
                    let mut reply = world.get_resource_or_init::<OperationReply>();
                    reply.set_value(document);
                    OperationOutcome::Finished
                }
                Err(problem) => cancel_with(world, problem),
            }
        })
    }
}

/// Removes the copy in the argument `copy`.
pub struct DiscardRecoveryCopy;

impl DiscardRecoveryCopy {
    /// The arguments that remove the copy `id`.
    pub fn args(id: impl Into<String>) -> OperationArgs {
        OperationArgs::new().with("copy", id.into())
    }
}

impl Operation for DiscardRecoveryCopy {
    const ID: &'static str = "document.recovery.discard";
    const LABEL: &'static str = "Discard Recovery Copy";
    const DESCRIPTION: &'static str = "Removes a recovery copy";
    const PARAMETERS: &'static [OperationParam] = &[COPY];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            match discard_recovery_copy(world, args.required::<String>("copy")) {
                Ok(()) => OperationOutcome::Finished,
                Err(problem) => cancel_with(world, problem),
            }
        })
    }
}

/// Turns the copies of unsaved changes on or off, see [`RecoverySettings`].
pub struct ToggleRecoveryCopies;

impl Operation for ToggleRecoveryCopies {
    const ID: &'static str = "document.recovery.toggle";
    const LABEL: &'static str = "Toggle Recovery Copies";
    const DESCRIPTION: &'static str =
        "Turns the copies of unsaved changes, which survive a crash, on or off";

    fn system() -> OperationSystem {
        OperationSystem::new(
            |_: InRef<OperationArgs>, mut settings: ResMut<RecoverySettings>| {
                settings.enabled = !settings.enabled;
                OperationOutcome::Finished
            },
        )
    }
}
