use alloc::{borrow::Cow, string::String};

use bevy_app::App;
use bevy_ecs::{
    event::Event,
    system::{
        Commands, In, IntoSystem, ReadOnlySystem, RegisteredSystemError, SystemId,
        SystemParamValidationError,
    },
    world::World,
};
use bevy_log::{debug, warn};
use thiserror::Error;

use crate::{
    ActionArgs, ActionEntry, ActionInfo, ActionResult, ArgumentProblem, EditorAction, EditorActions,
};

/// Triggered after an action ran and the commands it queued were applied.
#[derive(Event, Clone, Debug, PartialEq, Eq)]
pub struct ActionRan {
    /// The id of the action that ran.
    pub id: Cow<'static, str>,
    /// What the run returned.
    pub result: ActionResult,
}

/// Why an action did not run.
#[derive(Error, Debug)]
#[non_exhaustive]
pub enum ActionError {
    /// No action is registered under this id.
    #[error("no editor action is registered with id `{0}`")]
    Unknown(Cow<'static, str>),
    /// An argument does not match the action's declared parameters.
    #[error("argument `{name}` of editor action `{id}` is invalid: {problem}")]
    Argument {
        /// The action id.
        id: Cow<'static, str>,
        /// The argument name.
        name: Cow<'static, str>,
        /// What is wrong with it.
        problem: ArgumentProblem,
    },
    /// The action's availability system returned false or was skipped.
    #[error("editor action `{0}` is not available")]
    Unavailable(Cow<'static, str>),
    /// The availability system failed.
    #[error("checking availability of editor action `{id}` failed: {source}")]
    Availability {
        /// The action id.
        id: Cow<'static, str>,
        /// The underlying error.
        source: RegisteredSystemError<In<ActionArgs>, bool>,
    },
    /// The unavailable reason system failed.
    #[error("asking why editor action `{id}` is unavailable failed: {source}")]
    Reason {
        /// The action id.
        id: Cow<'static, str>,
        /// The underlying error.
        source: RegisteredSystemError<In<ActionArgs>, Option<String>>,
    },
    /// The run system was skipped because its parameters failed validation.
    #[error("editor action `{id}` was skipped: {source}")]
    Skipped {
        /// The action id.
        id: Cow<'static, str>,
        /// The failed validation.
        source: SystemParamValidationError,
    },
    /// The run system failed.
    #[error("running editor action `{id}` failed: {source}")]
    Run {
        /// The action id.
        id: Cow<'static, str>,
        /// The underlying error.
        source: RegisteredSystemError<In<ActionArgs>, ActionResult>,
    },
}

/// Registers editor actions on an [`App`]. Works before or after
/// [`EditorActionsPlugin`](crate::EditorActionsPlugin) is added.
pub trait EditorActionsAppExt {
    /// Registers `A`, replacing any action with the same id.
    fn register_editor_action<A: EditorAction>(&mut self) -> &mut Self;

    /// Registers an action described by `info` that is always available.
    fn register_editor_action_with<M>(
        &mut self,
        info: ActionInfo,
        run: impl IntoSystem<In<ActionArgs>, ActionResult, M> + 'static,
    ) -> &mut Self;

    /// Registers an action described by `info` whose `availability` system reports whether it
    /// can run with the arguments it receives.
    fn register_editor_action_with_availability<M, N, S>(
        &mut self,
        info: ActionInfo,
        run: impl IntoSystem<In<ActionArgs>, ActionResult, M> + 'static,
        availability: S,
    ) -> &mut Self
    where
        S: IntoSystem<In<ActionArgs>, bool, N, System: ReadOnlySystem> + 'static;

    /// Registers an action described by `info` whose `availability` system reports whether it
    /// can run with the arguments it receives, and whose `reason` system says why it cannot.
    fn register_editor_action_with_reason<M, N, O, S, R>(
        &mut self,
        info: ActionInfo,
        run: impl IntoSystem<In<ActionArgs>, ActionResult, M> + 'static,
        availability: S,
        reason: R,
    ) -> &mut Self
    where
        S: IntoSystem<In<ActionArgs>, bool, N, System: ReadOnlySystem> + 'static,
        R: IntoSystem<In<ActionArgs>, Option<String>, O, System: ReadOnlySystem> + 'static;
}

impl EditorActionsAppExt for App {
    fn register_editor_action<A: EditorAction>(&mut self) -> &mut Self {
        self.world_mut().register_editor_action::<A>();
        self
    }

    fn register_editor_action_with<M>(
        &mut self,
        info: ActionInfo,
        run: impl IntoSystem<In<ActionArgs>, ActionResult, M> + 'static,
    ) -> &mut Self {
        self.world_mut().register_editor_action_with(info, run);
        self
    }

    fn register_editor_action_with_availability<M, N, S>(
        &mut self,
        info: ActionInfo,
        run: impl IntoSystem<In<ActionArgs>, ActionResult, M> + 'static,
        availability: S,
    ) -> &mut Self
    where
        S: IntoSystem<In<ActionArgs>, bool, N, System: ReadOnlySystem> + 'static,
    {
        self.world_mut()
            .register_editor_action_with_availability(info, run, availability);
        self
    }

    fn register_editor_action_with_reason<M, N, O, S, R>(
        &mut self,
        info: ActionInfo,
        run: impl IntoSystem<In<ActionArgs>, ActionResult, M> + 'static,
        availability: S,
        reason: R,
    ) -> &mut Self
    where
        S: IntoSystem<In<ActionArgs>, bool, N, System: ReadOnlySystem> + 'static,
        R: IntoSystem<In<ActionArgs>, Option<String>, O, System: ReadOnlySystem> + 'static,
    {
        self.world_mut()
            .register_editor_action_with_reason(info, run, availability, reason);
        self
    }
}

/// Registers, checks and runs editor actions on a [`World`].
///
/// Registering an id that is already registered replaces that action and unregisters its
/// systems. An action cannot run itself directly from its own run system, which returns
/// [`ActionError::Run`]; queue the run through [`Commands`] to chain it.
pub trait EditorActionsWorldExt {
    /// Registers `A`.
    fn register_editor_action<A: EditorAction>(&mut self);

    /// Registers an action described by `info` that is always available.
    fn register_editor_action_with<M>(
        &mut self,
        info: ActionInfo,
        run: impl IntoSystem<In<ActionArgs>, ActionResult, M> + 'static,
    );

    /// Registers an action described by `info` whose `availability` system reports whether it
    /// can run with the arguments it receives.
    fn register_editor_action_with_availability<M, N, S>(
        &mut self,
        info: ActionInfo,
        run: impl IntoSystem<In<ActionArgs>, ActionResult, M> + 'static,
        availability: S,
    ) where
        S: IntoSystem<In<ActionArgs>, bool, N, System: ReadOnlySystem> + 'static;

    /// Registers an action described by `info` whose `availability` system reports whether it
    /// can run with the arguments it receives, and whose `reason` system says why it cannot.
    fn register_editor_action_with_reason<M, N, O, S, R>(
        &mut self,
        info: ActionInfo,
        run: impl IntoSystem<In<ActionArgs>, ActionResult, M> + 'static,
        availability: S,
        reason: R,
    ) where
        S: IntoSystem<In<ActionArgs>, bool, N, System: ReadOnlySystem> + 'static,
        R: IntoSystem<In<ActionArgs>, Option<String>, O, System: ReadOnlySystem> + 'static;

    /// Removes the action registered under `id` and unregisters its systems. Returns whether
    /// it was registered.
    fn unregister_editor_action(&mut self, id: &str) -> bool;

    /// Runs `A` with no arguments. See [`run_editor_action_by_id_with`](Self::run_editor_action_by_id_with).
    fn run_editor_action<A: EditorAction>(&mut self) -> Result<ActionResult, ActionError>;

    /// Runs `A` with `args`. See [`run_editor_action_by_id_with`](Self::run_editor_action_by_id_with).
    fn run_editor_action_with<A: EditorAction>(
        &mut self,
        args: ActionArgs,
    ) -> Result<ActionResult, ActionError>;

    /// Runs the action registered under `id` with no arguments.
    /// See [`run_editor_action_by_id_with`](Self::run_editor_action_by_id_with).
    fn run_editor_action_by_id(&mut self, id: &str) -> Result<ActionResult, ActionError>;

    /// Runs the action registered under `id` with `args`, then triggers [`ActionRan`].
    ///
    /// The action does not run when `args` do not match its parameters or it is unavailable.
    /// Running an action directly from its own run system returns [`ActionError::Run`];
    /// use [`EditorActionsCommandsExt`] to chain it instead.
    fn run_editor_action_by_id_with(
        &mut self,
        id: &str,
        args: ActionArgs,
    ) -> Result<ActionResult, ActionError>;

    /// Returns whether the action registered under `id` can run right now with no arguments.
    /// See [`is_editor_action_available_with`](Self::is_editor_action_available_with).
    fn is_editor_action_available(&mut self, id: &str) -> Result<bool, ActionError>;

    /// Returns whether the action registered under `id` can run right now with `args`.
    ///
    /// Arguments that do not match the action's parameters return [`ActionError::Argument`].
    fn is_editor_action_available_with(
        &mut self,
        id: &str,
        args: ActionArgs,
    ) -> Result<bool, ActionError>;

    /// Returns why the action registered under `id` cannot run right now with `args`, or `None`
    /// when it can or gives no reason.
    ///
    /// The reason system is only run when the availability system reports the action
    /// unavailable. Arguments that do not match the action's parameters return
    /// [`ActionError::Argument`].
    fn editor_action_unavailable_reason(
        &mut self,
        id: &str,
        args: ActionArgs,
    ) -> Result<Option<String>, ActionError>;
}

impl EditorActionsWorldExt for World {
    fn register_editor_action<A: EditorAction>(&mut self) {
        self.register_editor_action_with_reason(
            ActionInfo::of::<A>(),
            A::run(),
            A::availability(),
            A::unavailable_reason(),
        );
    }

    fn register_editor_action_with<M>(
        &mut self,
        info: ActionInfo,
        run: impl IntoSystem<In<ActionArgs>, ActionResult, M> + 'static,
    ) {
        let run = self.register_system(run);
        insert_entry(
            self,
            ActionEntry {
                info,
                run,
                available: None,
                reason: None,
            },
        );
    }

    fn register_editor_action_with_availability<M, N, S>(
        &mut self,
        info: ActionInfo,
        run: impl IntoSystem<In<ActionArgs>, ActionResult, M> + 'static,
        availability: S,
    ) where
        S: IntoSystem<In<ActionArgs>, bool, N, System: ReadOnlySystem> + 'static,
    {
        let run = self.register_system(run);
        let available = Some(self.register_system(availability));
        insert_entry(
            self,
            ActionEntry {
                info,
                run,
                available,
                reason: None,
            },
        );
    }

    fn register_editor_action_with_reason<M, N, O, S, R>(
        &mut self,
        info: ActionInfo,
        run: impl IntoSystem<In<ActionArgs>, ActionResult, M> + 'static,
        availability: S,
        reason: R,
    ) where
        S: IntoSystem<In<ActionArgs>, bool, N, System: ReadOnlySystem> + 'static,
        R: IntoSystem<In<ActionArgs>, Option<String>, O, System: ReadOnlySystem> + 'static,
    {
        let run = self.register_system(run);
        let available = Some(self.register_system(availability));
        let reason = Some(self.register_system(reason));
        insert_entry(
            self,
            ActionEntry {
                info,
                run,
                available,
                reason,
            },
        );
    }

    fn unregister_editor_action(&mut self, id: &str) -> bool {
        let removed = self
            .get_resource_mut::<EditorActions>()
            .and_then(|mut actions| actions.remove(id));
        match removed {
            Some(entry) => {
                free_systems(self, entry);
                true
            }
            None => false,
        }
    }

    fn run_editor_action<A: EditorAction>(&mut self) -> Result<ActionResult, ActionError> {
        self.run_editor_action_by_id_with(A::ID, ActionArgs::new())
    }

    fn run_editor_action_with<A: EditorAction>(
        &mut self,
        args: ActionArgs,
    ) -> Result<ActionResult, ActionError> {
        self.run_editor_action_by_id_with(A::ID, args)
    }

    fn run_editor_action_by_id(&mut self, id: &str) -> Result<ActionResult, ActionError> {
        self.run_editor_action_by_id_with(id, ActionArgs::new())
    }

    fn run_editor_action_by_id_with(
        &mut self,
        id: &str,
        mut args: ActionArgs,
    ) -> Result<ActionResult, ActionError> {
        let Checked {
            id, run, available, ..
        } = checked(self, id, &mut args)?;
        if !check_available(self, || id.clone(), available, &args)? {
            return Err(ActionError::Unavailable(id));
        }
        let result = match self.run_system_with(run, args) {
            Ok(result) => result,
            Err(RegisteredSystemError::Skipped(source)) => {
                return Err(ActionError::Skipped { id, source });
            }
            Err(source) => return Err(ActionError::Run { id, source }),
        };
        self.trigger(ActionRan {
            id: id.clone(),
            result,
        });
        Ok(result)
    }

    fn is_editor_action_available(&mut self, id: &str) -> Result<bool, ActionError> {
        self.is_editor_action_available_with(id, ActionArgs::new())
    }

    fn is_editor_action_available_with(
        &mut self,
        id: &str,
        mut args: ActionArgs,
    ) -> Result<bool, ActionError> {
        let Checked { id, available, .. } = checked(self, id, &mut args)?;
        check_available(self, || id.clone(), available, &args)
    }

    fn editor_action_unavailable_reason(
        &mut self,
        id: &str,
        mut args: ActionArgs,
    ) -> Result<Option<String>, ActionError> {
        let checked = checked(self, id, &mut args)?;
        if check_available(self, || checked.id.clone(), checked.available, &args)? {
            return Ok(None);
        }
        ask_reason(self, checked, args)
    }
}

/// Returns why the action under `id` cannot run with `args`, without checking its availability.
#[cfg(feature = "ui")]
pub(crate) fn reason_for_unavailable(
    world: &mut World,
    id: &str,
    mut args: ActionArgs,
) -> Result<Option<String>, ActionError> {
    let checked = checked(world, id, &mut args)?;
    ask_reason(world, checked, args)
}

fn ask_reason(
    world: &mut World,
    checked: Checked,
    args: ActionArgs,
) -> Result<Option<String>, ActionError> {
    let Some(reason) = checked.reason else {
        return Ok(None);
    };
    match world.run_system_with(reason, args) {
        Ok(reason) => Ok(reason),
        Err(RegisteredSystemError::Skipped(_)) => Ok(None),
        Err(source) => Err(ActionError::Reason {
            id: checked.id,
            source,
        }),
    }
}

fn insert_entry(world: &mut World, entry: ActionEntry) {
    let replaced = world.get_resource_or_init::<EditorActions>().insert(entry);
    if let Some(old) = replaced {
        free_systems(world, old);
    }
}

fn free_systems(world: &mut World, entry: ActionEntry) {
    world.unregister_system(entry.run).ok();
    if let Some(available) = entry.available {
        world.unregister_system(available).ok();
    }
    if let Some(reason) = entry.reason {
        world.unregister_system(reason).ok();
    }
}

fn lookup<'w>(world: &'w World, id: &str) -> Result<&'w ActionEntry, ActionError> {
    world
        .get_resource::<EditorActions>()
        .and_then(|actions| actions.entry(id))
        .ok_or_else(|| ActionError::Unknown(Cow::Owned(id.into())))
}

struct Checked {
    id: Cow<'static, str>,
    run: SystemId<In<ActionArgs>, ActionResult>,
    available: Option<SystemId<In<ActionArgs>, bool>>,
    reason: Option<SystemId<In<ActionArgs>, Option<String>>>,
}

/// Looks up the action under `id` and checks `args` against its parameters.
fn checked(world: &World, id: &str, args: &mut ActionArgs) -> Result<Checked, ActionError> {
    let entry = lookup(world, id)?;
    let id = entry.info.id_cow().clone();
    if let Err((name, problem)) = args.check(entry.info.parameters()) {
        return Err(ActionError::Argument { id, name, problem });
    }
    Ok(Checked {
        id,
        run: entry.run,
        available: entry.available,
        reason: entry.reason,
    })
}

fn check_available(
    world: &mut World,
    id: impl FnOnce() -> Cow<'static, str>,
    available: Option<SystemId<In<ActionArgs>, bool>>,
    args: &ActionArgs,
) -> Result<bool, ActionError> {
    let Some(available) = available else {
        return Ok(true);
    };
    match world.run_system_with(available, args.clone()) {
        Ok(available) => Ok(available),
        Err(RegisteredSystemError::Skipped(_)) => Ok(false),
        Err(source) => Err(ActionError::Availability { id: id(), source }),
    }
}

/// Queues editor actions to run from [`Commands`].
///
/// When the command applies, an unavailable action is logged at debug level. An unknown id, a
/// rejected argument and a run system skipped by failed parameter validation are logged as
/// warnings. A failing system goes to the command error handler. Queuing a run from inside a
/// run system is the way to chain actions, including the same action.
pub trait EditorActionsCommandsExt {
    /// Queues `A` to run with no arguments.
    fn run_editor_action<A: EditorAction>(&mut self);

    /// Queues `A` to run with `args`.
    fn run_editor_action_with<A: EditorAction>(&mut self, args: ActionArgs);

    /// Queues the action registered under `id` to run with no arguments.
    fn run_editor_action_by_id(&mut self, id: impl Into<Cow<'static, str>>);

    /// Queues the action registered under `id` to run with `args`.
    fn run_editor_action_by_id_with(&mut self, id: impl Into<Cow<'static, str>>, args: ActionArgs);
}

impl EditorActionsCommandsExt for Commands<'_, '_> {
    fn run_editor_action<A: EditorAction>(&mut self) {
        self.run_editor_action_by_id_with(A::ID, ActionArgs::new());
    }

    fn run_editor_action_with<A: EditorAction>(&mut self, args: ActionArgs) {
        self.run_editor_action_by_id_with(A::ID, args);
    }

    fn run_editor_action_by_id(&mut self, id: impl Into<Cow<'static, str>>) {
        self.run_editor_action_by_id_with(id, ActionArgs::new());
    }

    fn run_editor_action_by_id_with(&mut self, id: impl Into<Cow<'static, str>>, args: ActionArgs) {
        let id = id.into();
        self.queue(move |world: &mut World| run_queued(world, &id, args));
    }
}

/// Runs an action queued through [`Commands`], logging the errors that are not failures.
pub(crate) fn run_queued(world: &mut World, id: &str, args: ActionArgs) -> Result<(), ActionError> {
    match world.run_editor_action_by_id_with(id, args) {
        Ok(_) => Ok(()),
        Err(ActionError::Unavailable(id)) => {
            debug!("editor action `{id}` is not available");
            Ok(())
        }
        Err(
            error @ (ActionError::Skipped { .. }
            | ActionError::Unknown(_)
            | ActionError::Argument { .. }),
        ) => {
            warn!("{error}");
            Ok(())
        }
        Err(error) => Err(error),
    }
}
