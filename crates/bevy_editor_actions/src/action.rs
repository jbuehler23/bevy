use alloc::{borrow::Cow, string::String};

use bevy_ecs::system::{In, IntoSystem, ReadOnlySystem, System};

use crate::ActionArgs;

/// A named action that editor tools can run by its [`ID`](EditorAction::ID).
///
/// Register it with [`register_editor_action`](crate::EditorActionsAppExt::register_editor_action).
pub trait EditorAction: 'static {
    /// Unique dotted id, such as `"inspector.panel.open"`.
    const ID: &'static str;
    /// Short name shown in buttons and menus.
    const LABEL: &'static str;
    /// Longer text shown in tooltips and listings.
    const DESCRIPTION: &'static str = "";
    /// The arguments this action accepts. Arguments are checked against them before each run.
    const PARAMETERS: &'static [ActionParam] = &[];

    /// The system that runs the action, usually built with [`action_system`].
    fn run() -> impl ActionSystem;

    /// The system that reports whether the action can run with the arguments it is given.
    /// Defaults to always available.
    ///
    /// It receives the arguments after they were checked against [`PARAMETERS`](Self::PARAMETERS).
    /// If it is skipped because its parameters failed validation, the action is unavailable.
    /// If it fails, running the action returns [`ActionError::Availability`](crate::ActionError::Availability).
    fn availability() -> impl AvailabilitySystem {
        availability_system(|_: In<ActionArgs>| true)
    }

    /// The system that says why the action cannot run with the arguments it is given, in a few
    /// words such as "Time is not paused". Defaults to no reason.
    ///
    /// It is asked only while [`availability`](Self::availability) reports the action unavailable.
    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(|_: In<ActionArgs>| None)
    }
}

/// A system that runs an action with its [`ActionArgs`] and returns an [`ActionResult`].
pub trait ActionSystem: System<In = In<ActionArgs>, Out = ActionResult> {}

impl<S: System<In = In<ActionArgs>, Out = ActionResult>> ActionSystem for S {}

/// A read-only system that returns whether an action can run with the [`ActionArgs`] it receives.
pub trait AvailabilitySystem: ReadOnlySystem<In = In<ActionArgs>, Out = bool> {}

impl<S: ReadOnlySystem<In = In<ActionArgs>, Out = bool>> AvailabilitySystem for S {}

/// Turns a function or closure into an [`ActionSystem`].
pub fn action_system<M>(
    system: impl IntoSystem<In<ActionArgs>, ActionResult, M>,
) -> impl ActionSystem {
    IntoSystem::into_system(system)
}

/// Turns a read-only function or closure that takes [`In<ActionArgs>`](In) into an
/// [`AvailabilitySystem`].
pub fn availability_system<M, S>(system: S) -> impl AvailabilitySystem
where
    S: IntoSystem<In<ActionArgs>, bool, M, System: ReadOnlySystem>,
{
    IntoSystem::into_system(system)
}

/// A read-only system that returns why an action cannot run with the [`ActionArgs`] it receives.
pub trait ReasonSystem: ReadOnlySystem<In = In<ActionArgs>, Out = Option<String>> {}

impl<S: ReadOnlySystem<In = In<ActionArgs>, Out = Option<String>>> ReasonSystem for S {}

/// Turns a read-only function or closure that takes [`In<ActionArgs>`](In) into a
/// [`ReasonSystem`].
pub fn reason_system<M, S>(system: S) -> impl ReasonSystem
where
    S: IntoSystem<In<ActionArgs>, Option<String>, M, System: ReadOnlySystem>,
{
    IntoSystem::into_system(system)
}

/// What a run of an action did.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ActionResult {
    /// The action ran to completion.
    Finished,
    /// The action decided not to make any change.
    Canceled,
}

/// The kind of value an [`ActionParam`] expects.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ActionValueKind {
    /// A [`bool`].
    Bool,
    /// An [`i64`].
    Int,
    /// An [`f64`]. An [`Int`](ActionValueKind::Int) argument is accepted and converted.
    Float,
    /// A [`String`](alloc::string::String).
    String,
    /// An [`Entity`](bevy_ecs::entity::Entity).
    Entity,
}

/// One declared parameter of an action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionParam {
    pub(crate) name: Cow<'static, str>,
    kind: ActionValueKind,
    description: Cow<'static, str>,
    required: bool,
}

impl ActionParam {
    /// Creates an optional parameter. Pass `""` for no description.
    pub const fn new(name: &'static str, kind: ActionValueKind, description: &'static str) -> Self {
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
        kind: ActionValueKind,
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

    /// The argument name used in [`ActionArgs`].
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The kind of value expected.
    pub const fn kind(&self) -> ActionValueKind {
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
