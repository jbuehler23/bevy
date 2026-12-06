use alloc::{borrow::Cow, boxed::Box, string::String};

use bevy_app::App;
use bevy_ecs::{
    event::Event,
    system::{
        BoxedSystem, Commands, In, IntoSystem, ReadOnlySystem, RegisteredSystemError, SystemId,
        SystemParamValidationError,
    },
    world::World,
};
use bevy_log::{debug, warn};
use thiserror::Error;

use crate::{
    ArgumentProblem, Operation, OperationArgs, OperationEntry, OperationInfo, OperationResult,
    Operations,
};

/// Triggered after an operation ran and the commands it queued were applied.
#[derive(Event, Clone, Debug, PartialEq, Eq)]
pub struct OperationRan {
    /// The id of the operation that ran.
    pub id: Cow<'static, str>,
    /// What the run returned.
    pub result: OperationResult,
}

/// Why an operation did not run.
#[derive(Error, Debug)]
#[non_exhaustive]
pub enum OperationError {
    /// No operation is registered under this id.
    #[error("no operation is registered with id `{0}`")]
    Unknown(Cow<'static, str>),
    /// An argument does not match the operation's declared parameters.
    #[error("argument `{name}` of operation `{id}` is invalid: {problem}")]
    Argument {
        /// The operation id.
        id: Cow<'static, str>,
        /// The argument name.
        name: Cow<'static, str>,
        /// What is wrong with it.
        problem: ArgumentProblem,
    },
    /// The operation's availability system returned false or was skipped.
    #[error("operation `{0}` is not available")]
    Unavailable(Cow<'static, str>),
    /// The availability system failed.
    #[error("checking availability of operation `{id}` failed: {source}")]
    Availability {
        /// The operation id.
        id: Cow<'static, str>,
        /// The underlying error.
        source: RegisteredSystemError<In<OperationArgs>, bool>,
    },
    /// The unavailable reason system failed.
    #[error("asking why operation `{id}` is unavailable failed: {source}")]
    Reason {
        /// The operation id.
        id: Cow<'static, str>,
        /// The underlying error.
        source: RegisteredSystemError<In<OperationArgs>, Option<String>>,
    },
    /// The run system was skipped because its parameters failed validation.
    #[error("operation `{id}` was skipped: {source}")]
    Skipped {
        /// The operation id.
        id: Cow<'static, str>,
        /// The failed validation.
        source: SystemParamValidationError,
    },
    /// The run system failed.
    #[error("running operation `{id}` failed: {source}")]
    Run {
        /// The operation id.
        id: Cow<'static, str>,
        /// The underlying error.
        source: RegisteredSystemError<In<OperationArgs>, OperationResult>,
    },
}

/// An operation described at runtime, for
/// [`register_operation_with`](OperationsAppExt::register_operation_with): its
/// [`OperationInfo`], its run system and, optionally, its availability and reason systems.
pub struct OperationRegistration {
    info: OperationInfo,
    run: BoxedSystem<In<OperationArgs>, OperationResult>,
    availability: Option<BoxedSystem<In<OperationArgs>, bool>>,
    reason: Option<BoxedSystem<In<OperationArgs>, Option<String>>>,
}

impl OperationRegistration {
    /// An operation described by `info` that runs `run` and is always available.
    pub fn new<M>(
        info: OperationInfo,
        run: impl IntoSystem<In<OperationArgs>, OperationResult, M> + 'static,
    ) -> Self {
        Self {
            info,
            run: Box::new(IntoSystem::into_system(run)),
            availability: None,
            reason: None,
        }
    }

    /// The operation declared by `A`, with its availability and reason systems.
    pub fn of<A: Operation>() -> Self {
        Self::new(OperationInfo::of::<A>(), A::run())
            .with_availability(A::availability())
            .with_reason(A::unavailable_reason())
    }

    /// Sets the read-only system that reports whether the operation can run with the arguments it
    /// receives.
    pub fn with_availability<M, S>(mut self, availability: S) -> Self
    where
        S: IntoSystem<In<OperationArgs>, bool, M, System: ReadOnlySystem> + 'static,
    {
        self.availability = Some(Box::new(IntoSystem::into_system(availability)));
        self
    }

    /// Sets the read-only system that says why the operation cannot run, asked only while it is
    /// unavailable.
    pub fn with_reason<M, S>(mut self, reason: S) -> Self
    where
        S: IntoSystem<In<OperationArgs>, Option<String>, M, System: ReadOnlySystem> + 'static,
    {
        self.reason = Some(Box::new(IntoSystem::into_system(reason)));
        self
    }
}

/// Registers operations on an [`App`]. Works before or after
/// [`OperationsPlugin`](crate::OperationsPlugin) is added.
pub trait OperationsAppExt {
    /// Registers `A`, replacing any operation with the same id.
    fn register_operation<A: Operation>(&mut self) -> &mut Self;

    /// Registers the operation described by `registration`, replacing any operation with the same id.
    fn register_operation_with(&mut self, registration: OperationRegistration) -> &mut Self;
}

impl OperationsAppExt for App {
    fn register_operation<A: Operation>(&mut self) -> &mut Self {
        self.world_mut().register_operation::<A>();
        self
    }

    fn register_operation_with(&mut self, registration: OperationRegistration) -> &mut Self {
        self.world_mut().register_operation_with(registration);
        self
    }
}

/// Registers, checks and runs operations on a [`World`].
///
/// Registering an id that is already registered replaces that operation and unregisters its
/// systems. An operation cannot run itself directly from its own run system, which returns
/// [`OperationError::Run`]; queue the run through [`Commands`] to chain it.
pub trait OperationsWorldExt {
    /// Registers `A`.
    fn register_operation<A: Operation>(&mut self);

    /// Registers the operation described by `registration`.
    fn register_operation_with(&mut self, registration: OperationRegistration);

    /// Removes the operation registered under `id` and unregisters its systems. Returns whether
    /// it was registered.
    fn unregister_operation(&mut self, id: &str) -> bool;

    /// Runs `A` with no arguments. See [`run_operation_by_id_with`](Self::run_operation_by_id_with).
    fn run_operation<A: Operation>(&mut self) -> Result<OperationResult, OperationError>;

    /// Runs `A` with `args`. See [`run_operation_by_id_with`](Self::run_operation_by_id_with).
    fn run_operation_with<A: Operation>(
        &mut self,
        args: OperationArgs,
    ) -> Result<OperationResult, OperationError>;

    /// Runs the operation registered under `id` with no arguments.
    /// See [`run_operation_by_id_with`](Self::run_operation_by_id_with).
    fn run_operation_by_id(&mut self, id: &str) -> Result<OperationResult, OperationError>;

    /// Runs the operation registered under `id` with `args`, then triggers [`OperationRan`].
    ///
    /// The operation does not run when `args` do not match its parameters or it is unavailable.
    /// Running an operation directly from its own run system returns [`OperationError::Run`];
    /// use [`OperationsCommandsExt`] to chain it instead.
    fn run_operation_by_id_with(
        &mut self,
        id: &str,
        args: OperationArgs,
    ) -> Result<OperationResult, OperationError>;

    /// Returns whether the operation registered under `id` can run right now with no arguments.
    /// See [`is_operation_available_with`](Self::is_operation_available_with).
    fn is_operation_available(&mut self, id: &str) -> Result<bool, OperationError>;

    /// Returns whether the operation registered under `id` can run right now with `args`.
    ///
    /// Arguments that do not match the operation's parameters return [`OperationError::Argument`].
    fn is_operation_available_with(
        &mut self,
        id: &str,
        args: OperationArgs,
    ) -> Result<bool, OperationError>;

    /// Returns why the operation registered under `id` cannot run right now with `args`, or `None`
    /// when it can or gives no reason.
    ///
    /// The reason system is only run when the availability system reports the operation
    /// unavailable. Arguments that do not match the operation's parameters return
    /// [`OperationError::Argument`].
    fn operation_unavailable_reason(
        &mut self,
        id: &str,
        args: OperationArgs,
    ) -> Result<Option<String>, OperationError>;
}

impl OperationsWorldExt for World {
    fn register_operation<A: Operation>(&mut self) {
        self.register_operation_with(OperationRegistration::of::<A>());
    }

    fn register_operation_with(&mut self, registration: OperationRegistration) {
        let OperationRegistration {
            info,
            run,
            availability,
            reason,
        } = registration;
        let run = self.register_boxed_system(run);
        let available = availability.map(|system| self.register_boxed_system(system));
        let reason = reason.map(|system| self.register_boxed_system(system));
        insert_entry(
            self,
            OperationEntry {
                info,
                run,
                available,
                reason,
            },
        );
    }

    fn unregister_operation(&mut self, id: &str) -> bool {
        let removed = self
            .get_resource_mut::<Operations>()
            .and_then(|mut operations| operations.remove(id));
        match removed {
            Some(entry) => {
                free_systems(self, entry);
                true
            }
            None => false,
        }
    }

    fn run_operation<A: Operation>(&mut self) -> Result<OperationResult, OperationError> {
        self.run_operation_by_id_with(A::ID, OperationArgs::new())
    }

    fn run_operation_with<A: Operation>(
        &mut self,
        args: OperationArgs,
    ) -> Result<OperationResult, OperationError> {
        self.run_operation_by_id_with(A::ID, args)
    }

    fn run_operation_by_id(&mut self, id: &str) -> Result<OperationResult, OperationError> {
        self.run_operation_by_id_with(id, OperationArgs::new())
    }

    fn run_operation_by_id_with(
        &mut self,
        id: &str,
        mut args: OperationArgs,
    ) -> Result<OperationResult, OperationError> {
        let Checked {
            id, run, available, ..
        } = checked(self, id, &mut args)?;
        if !check_available(self, || id.clone(), available, &args)? {
            return Err(OperationError::Unavailable(id));
        }
        let result = match self.run_system_with(run, args) {
            Ok(result) => result,
            Err(RegisteredSystemError::Skipped(source)) => {
                return Err(OperationError::Skipped { id, source });
            }
            Err(source) => return Err(OperationError::Run { id, source }),
        };
        self.trigger(OperationRan {
            id: id.clone(),
            result,
        });
        Ok(result)
    }

    fn is_operation_available(&mut self, id: &str) -> Result<bool, OperationError> {
        self.is_operation_available_with(id, OperationArgs::new())
    }

    fn is_operation_available_with(
        &mut self,
        id: &str,
        mut args: OperationArgs,
    ) -> Result<bool, OperationError> {
        let Checked { id, available, .. } = checked(self, id, &mut args)?;
        check_available(self, || id.clone(), available, &args)
    }

    fn operation_unavailable_reason(
        &mut self,
        id: &str,
        mut args: OperationArgs,
    ) -> Result<Option<String>, OperationError> {
        let checked = checked(self, id, &mut args)?;
        if check_available(self, || checked.id.clone(), checked.available, &args)? {
            return Ok(None);
        }
        ask_reason(self, checked, args)
    }
}

/// Checks `args` against the parameters of the operation under `id`, converting them in place.
#[cfg(feature = "ui")]
pub(crate) fn check_args(world: &World, id: &str, args: &mut OperationArgs) -> bool {
    checked(world, id, args).is_ok()
}

/// Whether the operation under `id` can run with `args`, which were already checked.
#[cfg(feature = "ui")]
pub(crate) fn available_with_checked(world: &mut World, id: &str, args: &OperationArgs) -> bool {
    let Ok(available) = lookup(world, id).map(|entry| entry.available) else {
        return false;
    };
    check_available(world, || Cow::Owned(id.into()), available, args).unwrap_or(false)
}

/// Why the operation under `id` cannot run with `args`, which were already checked, without
/// checking its availability.
#[cfg(feature = "ui")]
pub(crate) fn reason_with_checked(
    world: &mut World,
    id: &str,
    args: &OperationArgs,
) -> Option<String> {
    let reason = lookup(world, id).ok()?.reason?;
    world.run_system_with(reason, args.clone()).ok().flatten()
}

fn ask_reason(
    world: &mut World,
    checked: Checked,
    args: OperationArgs,
) -> Result<Option<String>, OperationError> {
    let Some(reason) = checked.reason else {
        return Ok(None);
    };
    match world.run_system_with(reason, args) {
        Ok(reason) => Ok(reason),
        Err(RegisteredSystemError::Skipped(_)) => Ok(None),
        Err(source) => Err(OperationError::Reason {
            id: checked.id,
            source,
        }),
    }
}

fn insert_entry(world: &mut World, entry: OperationEntry) {
    let replaced = world.get_resource_or_init::<Operations>().insert(entry);
    if let Some(old) = replaced {
        free_systems(world, old);
    }
}

fn free_systems(world: &mut World, entry: OperationEntry) {
    world.unregister_system(entry.run).ok();
    if let Some(available) = entry.available {
        world.unregister_system(available).ok();
    }
    if let Some(reason) = entry.reason {
        world.unregister_system(reason).ok();
    }
}

fn lookup<'w>(world: &'w World, id: &str) -> Result<&'w OperationEntry, OperationError> {
    world
        .get_resource::<Operations>()
        .and_then(|operations| operations.entry(id))
        .ok_or_else(|| OperationError::Unknown(Cow::Owned(id.into())))
}

struct Checked {
    id: Cow<'static, str>,
    run: SystemId<In<OperationArgs>, OperationResult>,
    available: Option<SystemId<In<OperationArgs>, bool>>,
    reason: Option<SystemId<In<OperationArgs>, Option<String>>>,
}

/// Looks up the operation under `id` and checks `args` against its parameters.
fn checked(world: &World, id: &str, args: &mut OperationArgs) -> Result<Checked, OperationError> {
    let entry = lookup(world, id)?;
    let id = entry.info.id_cow().clone();
    if let Err((name, problem)) = args.check(entry.info.parameters()) {
        return Err(OperationError::Argument { id, name, problem });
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
    available: Option<SystemId<In<OperationArgs>, bool>>,
    args: &OperationArgs,
) -> Result<bool, OperationError> {
    let Some(available) = available else {
        return Ok(true);
    };
    match world.run_system_with(available, args.clone()) {
        Ok(available) => Ok(available),
        Err(RegisteredSystemError::Skipped(_)) => Ok(false),
        Err(source) => Err(OperationError::Availability { id: id(), source }),
    }
}

/// Queues operations to run from [`Commands`].
///
/// When the command applies, an unavailable operation is logged at debug level. An unknown id, a
/// rejected argument and a run system skipped by failed parameter validation are logged as
/// warnings. A failing system goes to the command error handler. Queuing a run from inside a
/// run system is the way to chain operations, including the same operation.
pub trait OperationsCommandsExt {
    /// Queues `A` to run with no arguments.
    fn run_operation<A: Operation>(&mut self);

    /// Queues `A` to run with `args`.
    fn run_operation_with<A: Operation>(&mut self, args: OperationArgs);

    /// Queues the operation registered under `id` to run with no arguments.
    fn run_operation_by_id(&mut self, id: impl Into<Cow<'static, str>>);

    /// Queues the operation registered under `id` to run with `args`.
    fn run_operation_by_id_with(&mut self, id: impl Into<Cow<'static, str>>, args: OperationArgs);
}

impl OperationsCommandsExt for Commands<'_, '_> {
    fn run_operation<A: Operation>(&mut self) {
        self.run_operation_by_id_with(A::ID, OperationArgs::new());
    }

    fn run_operation_with<A: Operation>(&mut self, args: OperationArgs) {
        self.run_operation_by_id_with(A::ID, args);
    }

    fn run_operation_by_id(&mut self, id: impl Into<Cow<'static, str>>) {
        self.run_operation_by_id_with(id, OperationArgs::new());
    }

    fn run_operation_by_id_with(&mut self, id: impl Into<Cow<'static, str>>, args: OperationArgs) {
        let id = id.into();
        self.queue(move |world: &mut World| run_queued(world, &id, args));
    }
}

/// Runs an operation queued through [`Commands`], logging the errors that are not failures.
pub(crate) fn run_queued(
    world: &mut World,
    id: &str,
    args: OperationArgs,
) -> Result<(), OperationError> {
    match world.run_operation_by_id_with(id, args) {
        Ok(_) => Ok(()),
        Err(OperationError::Unavailable(id)) => {
            debug!("operation `{id}` is not available");
            Ok(())
        }
        Err(
            error @ (OperationError::Skipped { .. }
            | OperationError::Unknown(_)
            | OperationError::Argument { .. }),
        ) => {
            warn!("{error}");
            Ok(())
        }
        Err(error) => Err(error),
    }
}
