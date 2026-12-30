use alloc::string::String;

use bevy_ecs::prelude::*;
use bevy_operations::prelude::*;

/// Exists while an operation runs for a script. Nobody is there to answer a dialog then, so
/// [`open_editor_dialog`](crate::open_editor_dialog) opens none.
#[derive(Resource, Debug, Default)]
pub struct Unattended {
    /// Whether the operation wanted to ask something.
    pub asked: bool,
}

/// Whether nobody is there to answer a dialog, see [`Unattended`].
pub fn is_unattended(world: &World) -> bool {
    world.contains_resource::<Unattended>()
}

/// Cancels an operation because of `problem`, which its caller gets in the [`OperationReply`].
pub fn cancel_with(world: &mut World, problem: impl Into<String>) -> OperationOutcome {
    let mut reply = world.get_resource_or_init::<OperationReply>();
    reply.set_problem(problem);
    OperationOutcome::Canceled
}
