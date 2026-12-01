use alloc::{borrow::Cow, string::String, vec::Vec};

use bevy_app::{App, PostUpdate};
use bevy_ecs::{
    component::Component,
    entity::Entity,
    lifecycle::{Insert, Remove},
    observer::On,
    query::{Has, QueryState},
    schedule::{IntoScheduleConfigs, SystemSet},
    system::{Commands, Local, Query},
    world::World,
};
use bevy_ui::{InteractionDisabled, UiSystems};
use bevy_ui_widgets::{popover::PopoverSide, Activate, Tooltip};

use crate::{
    run::reason_for_unavailable, ActionArgs, EditorAction, EditorActions, EditorActionsCommandsExt,
    EditorActionsWorldExt,
};

/// Runs an editor action when the widget it is on emits [`Activate`].
///
/// While bound, the binding owns the widget's disabled state: it adds [`InteractionDisabled`]
/// while the action is unavailable with [`args`](Self::args), unknown, rejects the arguments or
/// its availability check fails, and removes it
/// again when the action becomes available or the binding is removed. An
/// [`InteractionDisabled`] that was already on the widget when the action became unavailable
/// is left alone.
///
/// The binding also gives the widget a [`Tooltip`] built from the action, with its parts in an
/// [`ActionTooltip`]. A [`Tooltip`] the widget already has is left alone, and
/// [`NoActionTooltip`] leaves the widget without one. [`ActionTooltipOptions`] sets which parts
/// the tooltip leaves out and where it goes.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct RunAction {
    /// The id of the action to run.
    pub id: Cow<'static, str>,
    /// The arguments to run it with.
    pub args: ActionArgs,
    /// The name used for the action instead of its label, such as in its tooltip.
    pub label: Option<Cow<'static, str>>,
}

impl RunAction {
    /// Runs `A` with no arguments.
    pub fn new<A: EditorAction>() -> Self {
        Self::by_id(A::ID)
    }

    /// Runs the action registered under `id` with no arguments.
    pub fn by_id(id: impl Into<Cow<'static, str>>) -> Self {
        Self {
            id: id.into(),
            args: ActionArgs::new(),
            label: None,
        }
    }

    /// Sets the arguments to run the action with.
    pub fn with_args(mut self, args: ActionArgs) -> Self {
        self.args = args;
        self
    }

    /// Sets the name used for the action instead of its label.
    pub fn with_label(mut self, label: impl Into<Cow<'static, str>>) -> Self {
        self.label = Some(label.into());
        self
    }
}

/// The parts of the tooltip of a control bound to an action, for a styling layer that lays them
/// out itself. Parts the control shows already are left out.
///
/// [`RunAction`] keeps it in step with the [`Tooltip`] it gives a control. A control that is not
/// bound to an action can carry one by hand, next to a [`Tooltip`] of its [`text`](Self::text).
#[derive(Component, Clone, Debug, Default, PartialEq, Eq)]
pub struct ActionTooltip {
    /// The action's label, or the label set on the binding.
    pub label: Option<String>,
    /// The action's description.
    pub description: Option<String>,
    /// The key chord that runs the action with the binding's arguments.
    pub shortcut: Option<String>,
    /// Why the action cannot run right now.
    pub reason: Option<String>,
}

impl ActionTooltip {
    /// Returns true when there is nothing to show.
    pub fn is_empty(&self) -> bool {
        self.label.is_none()
            && self.description.is_none()
            && self.shortcut.is_none()
            && self.reason.is_none()
    }

    /// The plain text form: the label with the shortcut in parentheses, then the description,
    /// then the reason, each on its own line.
    pub fn text(&self) -> String {
        let mut text = String::new();
        let mut line = |part: &str| {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(part);
        };
        match (&self.label, &self.shortcut) {
            (Some(label), Some(shortcut)) => line(&alloc::format!("{label} ({shortcut})")),
            (Some(part), None) | (None, Some(part)) => line(part),
            (None, None) => {}
        }
        for part in [&self.description, &self.reason].into_iter().flatten() {
            line(part);
        }
        text
    }

    fn matches(&self, parts: &Parts) -> bool {
        self.label.as_deref() == parts.label
            && self.description.as_deref() == parts.description
            && self.shortcut.as_deref() == parts.shortcut
            && self.reason.as_deref() == parts.reason
    }
}

/// Leaves a control bound with [`RunAction`] without the tooltip the binding would give it.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct NoActionTooltip;

/// How [`RunAction`] builds the tooltip of the control it is on: which parts the control shows
/// already, which the tooltip leaves out, and where the tooltip goes.
///
/// A tooltip left with nothing to show is not added.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct ActionTooltipOptions {
    /// The side of the control where the tooltip is shown when there is room for it.
    pub side: PopoverSide,
    /// The control shows the label.
    pub shows_label: bool,
    /// The control shows the description.
    pub shows_description: bool,
    /// The control shows the shortcut.
    pub shows_shortcut: bool,
}

impl ActionTooltipOptions {
    /// A control that shows none of the parts, with its tooltip above it.
    pub const DEFAULT: Self = Self {
        side: PopoverSide::Top,
        shows_label: false,
        shows_description: false,
        shows_shortcut: false,
    };

    /// A menu item that shows its label and shortcut. The tooltip goes on the left, away from
    /// the submenus that open on the right.
    pub const MENU_ITEM: Self = Self {
        side: PopoverSide::Left,
        shows_label: true,
        shows_description: false,
        shows_shortcut: true,
    };
}

impl Default for ActionTooltipOptions {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The systems that keep the disabled state and the tooltip of [`RunAction`] controls in step
/// with their actions.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RunActionSystems;

#[derive(Component)]
struct DisabledByAction;

/// The [`Tooltip`] text last written by the binding.
#[derive(Component)]
struct TooltipFromAction(String);

pub(crate) fn build(app: &mut App) {
    app.add_observer(run_on_activate)
        .add_observer(disable_on_bind)
        .add_observer(clear_on_unbind)
        .add_systems(
            PostUpdate,
            sync_action_bindings
                .in_set(RunActionSystems)
                .ambiguous_with_all()
                .before(UiSystems::Prepare),
        );
}

fn run_on_activate(activate: On<Activate>, bindings: Query<&RunAction>, mut commands: Commands) {
    if let Ok(binding) = bindings.get(activate.entity) {
        commands.run_editor_action_by_id_with(binding.id.clone(), binding.args.clone());
    }
}

fn disable_on_bind(insert: On<Insert<RunAction>>, mut commands: Commands) {
    let entity = insert.entity;
    commands.queue(move |world: &mut World| {
        let Some(binding) = world.get::<RunAction>(entity).cloned() else {
            return;
        };
        if world.get::<InteractionDisabled>(entity).is_some() {
            return;
        }
        let available = world
            .is_editor_action_available_with(&binding.id, binding.args)
            .unwrap_or(false);
        if !available && let Ok(mut entity) = world.get_entity_mut(entity) {
            entity.insert((DisabledByAction, InteractionDisabled));
        }
    });
}

fn clear_on_unbind(
    remove: On<Remove<RunAction>>,
    disabled: Query<Has<DisabledByAction>>,
    tooltips: Query<(&TooltipFromAction, Option<&Tooltip>)>,
    mut commands: Commands,
) {
    let entity = remove.entity;
    if disabled.get(entity).unwrap_or(false) {
        commands
            .entity(entity)
            .try_remove::<(DisabledByAction, InteractionDisabled)>();
    }
    if let Ok((written, tooltip)) = tooltips.get(entity) {
        if tooltip.is_some_and(|tooltip| tooltip.text == written.0) {
            commands.entity(entity).try_remove::<Tooltip>();
        }
        commands
            .entity(entity)
            .try_remove::<(TooltipFromAction, ActionTooltip)>();
    }
}

struct Binding {
    entity: Entity,
    pair: usize,
    disabled: bool,
    disabled_by_action: bool,
}

struct Pair {
    id: Cow<'static, str>,
    args: ActionArgs,
    available: bool,
    reason: Option<String>,
}

struct Parts<'a> {
    label: Option<&'a str>,
    description: Option<&'a str>,
    shortcut: Option<&'a str>,
    reason: Option<&'a str>,
}

impl Parts<'_> {
    fn is_empty(&self) -> bool {
        self.label.is_none()
            && self.description.is_none()
            && self.shortcut.is_none()
            && self.reason.is_none()
    }

    fn to_tooltip(&self) -> ActionTooltip {
        ActionTooltip {
            label: self.label.map(String::from),
            description: self.description.map(String::from),
            shortcut: self.shortcut.map(String::from),
            reason: self.reason.map(String::from),
        }
    }
}

enum TooltipChange {
    Set(Entity, ActionTooltip, PopoverSide),
    Clear(Entity),
    Release(Entity),
}

type BindingData = (
    Entity,
    &'static RunAction,
    Has<InteractionDisabled>,
    Has<DisabledByAction>,
);

/// Updates the disabled state and the tooltip of every [`RunAction`] control. Each distinct
/// action and arguments pair is checked once, and asked for its reason only when unavailable.
fn sync_action_bindings(
    world: &mut World,
    bindings: &mut QueryState<BindingData>,
    mut pending: Local<Vec<Binding>>,
    mut pairs: Local<Vec<Pair>>,
    mut changes: Local<Vec<TooltipChange>>,
    mut chord: Local<String>,
) {
    pending.clear();
    pairs.clear();
    for (entity, binding, disabled, disabled_by_action) in bindings.iter(world) {
        let pair = match pairs
            .iter()
            .position(|pair| pair.id == binding.id && pair.args == binding.args)
        {
            Some(pair) => pair,
            None => {
                pairs.push(Pair {
                    id: binding.id.clone(),
                    args: binding.args.clone(),
                    available: false,
                    reason: None,
                });
                pairs.len() - 1
            }
        };
        pending.push(Binding {
            entity,
            pair,
            disabled,
            disabled_by_action,
        });
    }
    if pending.is_empty() {
        return;
    }

    for pair in pairs.iter_mut() {
        pair.available = world
            .is_editor_action_available_with(&pair.id, pair.args.clone())
            .unwrap_or(false);
        if !pair.available {
            pair.reason = reason_for_unavailable(world, &pair.id, pair.args.clone())
                .ok()
                .flatten();
        }
    }

    for binding in pending.iter() {
        let available = pairs[binding.pair].available;
        let Ok(mut entity) = world.get_entity_mut(binding.entity) else {
            continue;
        };
        if available && binding.disabled_by_action {
            entity.remove::<(DisabledByAction, InteractionDisabled)>();
        } else if !available && !binding.disabled {
            entity.insert((DisabledByAction, InteractionDisabled));
        }
    }

    changes.clear();
    for binding in pending.iter() {
        if let Some(change) = tooltip_change(world, binding, &pairs[binding.pair], &mut chord) {
            changes.push(change);
        }
    }
    for change in changes.drain(..) {
        match change {
            TooltipChange::Set(entity, parts, side) => {
                let text = parts.text();
                if let Ok(mut entity) = world.get_entity_mut(entity) {
                    entity.insert((
                        Tooltip::new(text.clone()).with_side(side),
                        TooltipFromAction(text),
                        parts,
                    ));
                }
            }
            TooltipChange::Clear(entity) => {
                if let Ok(mut entity) = world.get_entity_mut(entity) {
                    entity.remove::<(Tooltip, TooltipFromAction, ActionTooltip)>();
                }
            }
            TooltipChange::Release(entity) => {
                if let Ok(mut entity) = world.get_entity_mut(entity) {
                    entity.remove::<(TooltipFromAction, ActionTooltip)>();
                }
            }
        }
    }
}

fn tooltip_change(
    world: &World,
    binding: &Binding,
    pair: &Pair,
    chord: &mut String,
) -> Option<TooltipChange> {
    let entity = world.get_entity(binding.entity).ok()?;
    let run = entity.get::<RunAction>()?;
    let tooltip = entity.get::<Tooltip>();
    let written = entity.get::<TooltipFromAction>();
    let owned = match (tooltip, written) {
        (Some(tooltip), Some(written)) => tooltip.text == written.0,
        _ => false,
    };
    if entity.contains::<NoActionTooltip>() {
        return match (owned, written.is_some()) {
            (true, _) => Some(TooltipChange::Clear(binding.entity)),
            (false, true) => Some(TooltipChange::Release(binding.entity)),
            (false, false) => None,
        };
    }
    if tooltip.is_some() && !owned {
        return written.map(|_| TooltipChange::Release(binding.entity));
    }

    let options = entity
        .get::<ActionTooltipOptions>()
        .copied()
        .unwrap_or_default();
    let info = world
        .get_resource::<EditorActions>()
        .and_then(|actions| actions.get(&pair.id));
    chord.clear();
    #[cfg(feature = "keys")]
    if info.is_some()
        && !options.shows_shortcut
        && let Some(found) = world
            .get_resource::<crate::ActionKeymap>()
            .and_then(|keymap| keymap.chord_for(&pair.id, &pair.args))
    {
        use core::fmt::Write;
        write!(chord, "{found}").ok();
    }
    let parts = match info {
        Some(info) => Parts {
            label: (!options.shows_label)
                .then(|| run.label.as_deref().unwrap_or(info.label()))
                .filter(|label| !label.is_empty()),
            description: (!options.shows_description)
                .then(|| info.description())
                .filter(|description| !description.is_empty()),
            shortcut: (!chord.is_empty()).then_some(chord.as_str()),
            reason: pair.reason.as_deref(),
        },
        None => Parts {
            label: None,
            description: None,
            shortcut: None,
            reason: None,
        },
    };

    if parts.is_empty() {
        return owned.then_some(TooltipChange::Clear(binding.entity));
    }
    let unchanged = owned
        && tooltip.is_some_and(|tooltip| tooltip.side == options.side)
        && entity
            .get::<ActionTooltip>()
            .is_some_and(|current| current.matches(&parts));
    (!unchanged).then(|| TooltipChange::Set(binding.entity, parts.to_tooltip(), options.side))
}
