use alloc::{borrow::Cow, string::String};

use bevy_ecs::system::{In, IntoSystem, ReadOnlySystem, System};

use crate::OperationArgs;

/// A named operation that editor tools can run by its [`ID`](Operation::ID).
///
/// Register it with [`register_operation`](crate::OperationsAppExt::register_operation).
/// [`UNDO`](Self::UNDO) declares how a run relates to the undo history, for an undo crate to read.
pub trait Operation: 'static {
    /// Unique dotted id, such as `"inspector.panel.open"`.
    const ID: &'static str;
    /// Short name shown in buttons and menus.
    const LABEL: &'static str;
    /// Longer text shown in tooltips and listings.
    const DESCRIPTION: &'static str = "";
    /// The arguments this operation accepts. Arguments are checked against them before each run.
    const PARAMETERS: &'static [OperationParam] = &[];
    /// How a run relates to the undo history. Defaults to [`OperationUndo::Recorded`], so an
    /// operation that declares nothing cannot make undo pass over a real change.
    const UNDO: OperationUndo = OperationUndo::Recorded;

    /// The system that runs the operation, usually built with [`operation_system`].
    fn run() -> impl OperationSystem;

    /// The system that reports whether the operation can run with the arguments it is given.
    /// Defaults to always available.
    ///
    /// It receives the arguments after they were checked against [`PARAMETERS`](Self::PARAMETERS).
    /// If it is skipped because its parameters failed validation, the operation is unavailable.
    /// If it fails, running the operation returns [`OperationError::Availability`](crate::OperationError::Availability).
    fn availability() -> impl AvailabilitySystem {
        availability_system(|_: In<OperationArgs>| true)
    }

    /// The system that says why the operation cannot run with the arguments it is given, in a few
    /// words such as "Time is not paused". Defaults to no reason.
    ///
    /// It is asked only while [`availability`](Self::availability) reports the operation unavailable.
    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(|_: In<OperationArgs>| None)
    }
}

/// How a run of an operation relates to the undo history.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OperationUndo {
    /// The run changes what the user is editing, and an undo step should reverse it.
    #[default]
    Recorded,
    /// The run changes nothing the user is editing, such as moving the editor camera or opening a
    /// panel, and undo passes over it.
    Skipped,
}

/// A system that runs an operation with its [`OperationArgs`] and returns an [`OperationResult`].
pub trait OperationSystem: System<In = In<OperationArgs>, Out = OperationResult> {}

impl<S: System<In = In<OperationArgs>, Out = OperationResult>> OperationSystem for S {}

/// A read-only system that returns whether an operation can run with the [`OperationArgs`] it receives.
pub trait AvailabilitySystem: ReadOnlySystem<In = In<OperationArgs>, Out = bool> {}

impl<S: ReadOnlySystem<In = In<OperationArgs>, Out = bool>> AvailabilitySystem for S {}

/// Turns a function or closure into an [`OperationSystem`].
pub fn operation_system<M>(
    system: impl IntoSystem<In<OperationArgs>, OperationResult, M>,
) -> impl OperationSystem {
    IntoSystem::into_system(system)
}

/// Turns a read-only function or closure that takes [`In<OperationArgs>`](In) into an
/// [`AvailabilitySystem`].
pub fn availability_system<M, S>(system: S) -> impl AvailabilitySystem
where
    S: IntoSystem<In<OperationArgs>, bool, M, System: ReadOnlySystem>,
{
    IntoSystem::into_system(system)
}

/// A read-only system that returns why an operation cannot run with the [`OperationArgs`] it receives.
pub trait ReasonSystem: ReadOnlySystem<In = In<OperationArgs>, Out = Option<String>> {}

impl<S: ReadOnlySystem<In = In<OperationArgs>, Out = Option<String>>> ReasonSystem for S {}

/// Turns a read-only function or closure that takes [`In<OperationArgs>`](In) into a
/// [`ReasonSystem`].
pub fn reason_system<M, S>(system: S) -> impl ReasonSystem
where
    S: IntoSystem<In<OperationArgs>, Option<String>, M, System: ReadOnlySystem>,
{
    IntoSystem::into_system(system)
}

/// What a run of an operation did.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OperationResult {
    /// The operation ran to completion.
    Finished,
    /// The operation decided not to make any change.
    Canceled,
}

/// The kind of value an [`OperationParam`] expects.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OperationValueKind {
    /// A [`bool`].
    Bool,
    /// An [`i64`].
    Int,
    /// An [`f64`]. An [`Int`](OperationValueKind::Int) argument is accepted and converted.
    Float,
    /// A [`String`](alloc::string::String).
    String,
    /// An [`Entity`](bevy_ecs::entity::Entity).
    Entity,
}

/// One declared parameter of an operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperationParam {
    pub(crate) name: Cow<'static, str>,
    kind: OperationValueKind,
    description: Cow<'static, str>,
    required: bool,
}

impl OperationParam {
    /// Creates an optional parameter. Pass `""` for no description.
    pub const fn new(
        name: &'static str,
        kind: OperationValueKind,
        description: &'static str,
    ) -> Self {
        Self {
            name: Cow::Borrowed(name),
            kind,
            description: Cow::Borrowed(description),
            required: false,
        }
    }

    /// Creates an optional parameter from text built at runtime.
    pub fn owned(
        name: impl Into<Cow<'static, str>>,
        kind: OperationValueKind,
        description: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self {
            name: name.into(),
            kind,
            description: description.into(),
            required: false,
        }
    }

    /// Marks the parameter as required.
    pub const fn required(mut self) -> Self {
        self.required = true;
        self
    }

    /// The argument name used in [`OperationArgs`].
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The kind of value expected.
    pub const fn kind(&self) -> OperationValueKind {
        self.kind
    }

    /// What the parameter does.
    pub fn description(&self) -> &str {
        &self.description
    }

    /// Whether a run without this argument is rejected.
    pub const fn is_required(&self) -> bool {
        self.required
    }
}
