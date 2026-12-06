use alloc::{borrow::Cow, string::String, vec::Vec};

use bevy_app::{App, PostUpdate};
use bevy_ecs::{
    change_detection::{DetectChanges, Ref, Tick},
    component::Component,
    entity::Entity,
    lifecycle::{Insert, Remove},
    observer::On,
    query::{Has, QueryState, With},
    schedule::{IntoScheduleConfigs, SystemSet},
    system::{Commands, Local, Query},
    world::World,
};
use bevy_ui::{InteractionDisabled, UiSystems};
use bevy_ui_widgets::{popover::PopoverSide, Activate, MenuItemCheckbox, Tooltip, ValueChange};

use crate::{
    run::{available_with_checked, check_args, reason_with_checked},
    Operation, OperationArgs, Operations, OperationsCommandsExt, OperationsWorldExt,
};

/// Runs an operation when the widget it is on emits [`Activate`], or when it is a
/// [`MenuItemCheckbox`] and emits [`ValueChange<bool>`]. The operation runs the same whichever value
/// the menu item asks for, and the app keeps owning its [`Checked`](bevy_ui::Checked) state.
///
/// While bound, the binding owns the widget's disabled state: it adds [`InteractionDisabled`]
/// while the operation is unavailable with [`args`](Self::args), unknown, rejects the arguments or
/// its availability check fails, and removes it
/// again when the operation becomes available or the binding is removed. An
/// [`InteractionDisabled`] that was already on the widget when the operation became unavailable
/// is left alone.
///
/// The binding also gives the widget a [`Tooltip`] built from the operation, with its parts in an
/// [`OperationTooltip`]. A [`Tooltip`] the widget already has, or one that replaces or edits the
/// binding's own, is left alone, and [`NoOperationTooltip`] leaves the widget without one. [`OperationTooltipOptions`] sets which parts
/// the tooltip leaves out and where it goes.
#[derive(Component, Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct RunOperation {
    /// The id of the operation to run.
    pub id: Cow<'static, str>,
    /// The arguments to run it with.
    pub args: OperationArgs,
    /// The name used for the operation instead of its label, such as in its tooltip.
    pub label: Option<Cow<'static, str>>,
}

impl RunOperation {
    /// Runs `A` with no arguments.
    pub fn new<A: Operation>() -> Self {
        Self::by_id(A::ID)
    }

    /// Runs the operation registered under `id` with no arguments.
    pub fn by_id(id: impl Into<Cow<'static, str>>) -> Self {
        Self {
            id: id.into(),
            args: OperationArgs::new(),
            label: None,
        }
    }

    /// Sets the arguments to run the operation with.
    pub fn with_args(mut self, args: OperationArgs) -> Self {
        self.args = args;
        self
    }

    /// Sets the name used for the operation instead of its label.
    pub fn with_label(mut self, label: impl Into<Cow<'static, str>>) -> Self {
        self.label = Some(label.into());
        self
    }
}

/// The parts of the tooltip of a control bound to an operation, for a styling layer that lays them
/// out itself. Parts the control shows already are left out.
///
/// [`RunOperation`] keeps it in step with the [`Tooltip`] it gives a control. A control that is not
/// bound to an operation can carry one by hand, next to a [`Tooltip`] of its [`text`](Self::text).
#[derive(Component, Clone, Debug, Default, PartialEq, Eq)]
pub struct OperationTooltip {
    /// The operation's label, or the label set on the binding.
    pub label: Option<String>,
    /// The operation's description.
    pub description: Option<String>,
    /// The key chord that runs the operation with the binding's arguments.
    pub shortcut: Option<String>,
    /// Why the operation cannot run right now.
    pub reason: Option<String>,
}

impl OperationTooltip {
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

/// Leaves a control bound with [`RunOperation`] without the tooltip the binding would give it.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct NoOperationTooltip;

/// How [`RunOperation`] builds the tooltip of the control it is on: which parts the control shows
/// already, which the tooltip leaves out, where the tooltip goes and whether keyboard focus shows
/// it.
///
/// A tooltip left with nothing to show is not added.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct OperationTooltipOptions {
    /// The side of the control where the tooltip is shown when there is room for it.
    pub side: PopoverSide,
    /// The control shows the label.
    pub label_shown: bool,
    /// The control shows the description.
    pub description_shown: bool,
    /// The control shows the shortcut.
    pub shortcut_shown: bool,
    /// Whether visible keyboard focus shows the tooltip, as well as the mouse pointer.
    pub show_on_focus: bool,
}

impl OperationTooltipOptions {
    /// A menu item that shows its label and shortcut. The tooltip goes on the left, away from
    /// the submenus that open on the right, and only the mouse pointer shows it, so moving
    /// through the menu with the keyboard shows none.
    pub const MENU_ITEM: Self = Self {
        side: PopoverSide::Left,
        label_shown: true,
        description_shown: false,
        shortcut_shown: true,
        show_on_focus: false,
    };

    /// Sets the side of the control where the tooltip is shown.
    pub fn with_side(mut self, side: PopoverSide) -> Self {
        self.side = side;
        self
    }

    /// Sets whether the control shows the label, which the tooltip then leaves out.
    pub fn with_label_shown(mut self, shown: bool) -> Self {
        self.label_shown = shown;
        self
    }

    /// Sets whether the control shows the description, which the tooltip then leaves out.
    pub fn with_description_shown(mut self, shown: bool) -> Self {
        self.description_shown = shown;
        self
    }

    /// Sets whether the control shows the shortcut, which the tooltip then leaves out.
    pub fn with_shortcut_shown(mut self, shown: bool) -> Self {
        self.shortcut_shown = shown;
        self
    }

    /// Sets whether visible keyboard focus shows the tooltip.
    pub fn with_show_on_focus(mut self, show_on_focus: bool) -> Self {
        self.show_on_focus = show_on_focus;
        self
    }
}

impl Default for OperationTooltipOptions {
    /// A control that shows none of the parts, with its tooltip above it, shown by the mouse
    /// pointer and by keyboard focus.
    fn default() -> Self {
        Self {
            side: PopoverSide::Top,
            label_shown: false,
            description_shown: false,
            shortcut_shown: false,
            show_on_focus: true,
        }
    }
}

/// The systems that keep the disabled state and the tooltip of [`RunOperation`] controls in step
/// with their operations.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RunOperationSystems;

#[derive(Component)]
struct DisabledByOperation;

/// Marks a [`Tooltip`] the binding inserted, by the tick it was inserted at. A [`Tooltip`] changed
/// after that tick was replaced or edited by someone else.
#[derive(Component)]
struct TooltipFromOperation(Tick);

impl TooltipFromOperation {
    fn owns(&self, tooltip: &Ref<Tooltip>) -> bool {
        tooltip.last_changed() == self.0
    }
}

pub(crate) fn build(app: &mut App) {
    app.add_observer(run_on_activate)
        .add_observer(run_on_menu_check)
        .add_observer(disable_on_bind)
        .add_observer(clear_on_unbind)
        .add_systems(
            PostUpdate,
            sync_operation_bindings
                .in_set(RunOperationSystems)
                .ambiguous_with_all()
                .before(UiSystems::Prepare),
        );
}

fn run_on_activate(activate: On<Activate>, bindings: Query<&RunOperation>, mut commands: Commands) {
    if let Ok(binding) = bindings.get(activate.entity) {
        commands.run_operation_by_id_with(binding.id.clone(), binding.args.clone());
    }
}

fn run_on_menu_check(
    change: On<ValueChange<bool>>,
    bindings: Query<&RunOperation, With<MenuItemCheckbox>>,
    mut commands: Commands,
) {
    if let Ok(binding) = bindings.get(change.source) {
        commands.run_operation_by_id_with(binding.id.clone(), binding.args.clone());
    }
}

fn disable_on_bind(insert: On<Insert<RunOperation>>, mut commands: Commands) {
    let entity = insert.entity;
    commands.queue(move |world: &mut World| {
        let Some(binding) = world.get::<RunOperation>(entity).cloned() else {
            return;
        };
        if world.get::<InteractionDisabled>(entity).is_some() {
            return;
        }
        let available = world
            .is_operation_available_with(&binding.id, binding.args)
            .unwrap_or(false);
        if !available && let Ok(mut entity) = world.get_entity_mut(entity) {
            entity.insert((DisabledByOperation, InteractionDisabled));
        }
    });
}

fn clear_on_unbind(
    remove: On<Remove<RunOperation>>,
    disabled: Query<Has<DisabledByOperation>>,
    tooltips: Query<(&TooltipFromOperation, Option<Ref<Tooltip>>)>,
    mut commands: Commands,
) {
    let entity = remove.entity;
    if disabled.get(entity).unwrap_or(false) {
        commands
            .entity(entity)
            .try_remove::<(DisabledByOperation, InteractionDisabled)>();
    }
    if let Ok((written, tooltip)) = tooltips.get(entity) {
        if tooltip.is_some_and(|tooltip| written.owns(&tooltip)) {
            commands.entity(entity).try_remove::<Tooltip>();
        }
        commands
            .entity(entity)
            .try_remove::<(TooltipFromOperation, OperationTooltip)>();
    }
}

struct Binding {
    entity: Entity,
    pair: usize,
    disabled: bool,
    disabled_by_operation: bool,
}

/// One distinct operation and arguments pair among the bindings, kept between frames.
struct Pair {
    id: Cow<'static, str>,
    args: OperationArgs,
    checked: Option<OperationArgs>,
    shortcut: Option<String>,
    used: bool,
    displayed: bool,
    available: bool,
    reason: Option<String>,
}

#[derive(Default)]
struct SyncState {
    pairs: Vec<Pair>,
    bindings: Vec<Binding>,
    changes: Vec<TooltipChange>,
    operations_changed: Option<Tick>,
    keymap_changed: Option<Tick>,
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

    fn to_tooltip(&self) -> OperationTooltip {
        OperationTooltip {
            label: self.label.map(String::from),
            description: self.description.map(String::from),
            shortcut: self.shortcut.map(String::from),
            reason: self.reason.map(String::from),
        }
    }
}

enum TooltipChange {
    Set(Entity, OperationTooltip, PopoverSide, bool),
    Clear(Entity),
    Release(Entity),
}

type BindingData = (
    Entity,
    &'static RunOperation,
    Has<InteractionDisabled>,
    Has<DisabledByOperation>,
    Has<NoOperationTooltip>,
    Option<Ref<'static, Tooltip>>,
    Option<&'static TooltipFromOperation>,
);

fn checked_args(world: &World, id: &str, args: &OperationArgs) -> Option<OperationArgs> {
    let mut checked = args.clone();
    check_args(world, id, &mut checked).then_some(checked)
}

#[cfg(feature = "keys")]
fn shortcut_of(world: &World, id: &str, args: &OperationArgs) -> Option<String> {
    world
        .get_resource::<crate::OperationKeymap>()
        .and_then(|keymap| keymap.chord_for(id, args))
        .map(|chord| alloc::format!("{chord}"))
}

#[cfg(not(feature = "keys"))]
fn shortcut_of(_: &World, _: &str, _: &OperationArgs) -> Option<String> {
    None
}

#[cfg(feature = "keys")]
fn keymap_changed(world: &World) -> Option<Tick> {
    world
        .get_resource_ref::<crate::OperationKeymap>()
        .map(|keymap| keymap.last_changed())
}

#[cfg(not(feature = "keys"))]
fn keymap_changed(_: &World) -> Option<Tick> {
    None
}

/// Updates the disabled state and the tooltip of every [`RunOperation`] control.
///
/// The distinct operation and arguments pairs are kept between frames. Each pair's arguments are
/// checked when it first appears and when the registry changes, and its shortcut when it first
/// appears and when the keymap changes. Each frame every pair is checked for availability once,
/// and asked for its reason only while unavailable and shown by at least one binding.
fn sync_operation_bindings(
    world: &mut World,
    bindings: &mut QueryState<BindingData>,
    mut state: Local<SyncState>,
) {
    let state = &mut *state;
    let operations_changed = world
        .get_resource_ref::<Operations>()
        .map(|operations| operations.last_changed());
    let keymap_changed = keymap_changed(world);
    let recheck = operations_changed != state.operations_changed;
    let reshortcut = keymap_changed != state.keymap_changed;
    state.operations_changed = operations_changed;
    state.keymap_changed = keymap_changed;

    for pair in &mut state.pairs {
        pair.used = false;
        pair.displayed = false;
        if recheck {
            pair.checked = checked_args(world, &pair.id, &pair.args);
        }
        if reshortcut {
            pair.shortcut = shortcut_of(world, &pair.id, &pair.args);
        }
    }

    state.bindings.clear();
    for (entity, binding, disabled, disabled_by_operation, opted_out, tooltip, written) in
        bindings.iter(world)
    {
        let pair = match state
            .pairs
            .iter()
            .position(|pair| pair.id == binding.id && pair.args == binding.args)
        {
            Some(pair) => pair,
            None => {
                state.pairs.push(Pair {
                    checked: checked_args(world, &binding.id, &binding.args),
                    shortcut: shortcut_of(world, &binding.id, &binding.args),
                    id: binding.id.clone(),
                    args: binding.args.clone(),
                    used: false,
                    displayed: false,
                    available: false,
                    reason: None,
                });
                state.pairs.len() - 1
            }
        };
        let app_owned =
            tooltip.is_some_and(|tooltip| !written.is_some_and(|written| written.owns(&tooltip)));
        let pair_state = &mut state.pairs[pair];
        pair_state.used = true;
        pair_state.displayed |= !opted_out && !app_owned;
        state.bindings.push(Binding {
            entity,
            pair,
            disabled,
            disabled_by_operation,
        });
    }

    if state.pairs.iter().any(|pair| !pair.used) {
        let mut kept = 0;
        let remap: Vec<usize> = state
            .pairs
            .iter()
            .map(|pair| {
                let index = kept;
                kept += usize::from(pair.used);
                index
            })
            .collect();
        state.pairs.retain(|pair| pair.used);
        for binding in &mut state.bindings {
            binding.pair = remap[binding.pair];
        }
    }
    if state.bindings.is_empty() {
        return;
    }

    for pair in &mut state.pairs {
        pair.available = pair
            .checked
            .as_ref()
            .is_some_and(|args| available_with_checked(world, &pair.id, args));
        let reason = match (&pair.checked, pair.available || !pair.displayed) {
            (Some(args), false) => reason_with_checked(world, &pair.id, args),
            _ => None,
        };
        if pair.reason != reason {
            pair.reason = reason;
        }
    }

    for binding in &state.bindings {
        let available = state.pairs[binding.pair].available;
        let Ok(mut entity) = world.get_entity_mut(binding.entity) else {
            continue;
        };
        if available && binding.disabled_by_operation {
            entity.remove::<(DisabledByOperation, InteractionDisabled)>();
        } else if !available && !binding.disabled {
            entity.insert((DisabledByOperation, InteractionDisabled));
        }
    }

    state.changes.clear();
    for binding in &state.bindings {
        if let Some(change) = tooltip_change(world, binding, &state.pairs[binding.pair]) {
            state.changes.push(change);
        }
    }
    for change in state.changes.drain(..) {
        match change {
            TooltipChange::Set(entity, parts, side, show_on_focus) => {
                let Ok(mut entity) = world.get_entity_mut(entity) else {
                    continue;
                };
                let tooltip = Tooltip::new(parts.text())
                    .with_side(side)
                    .with_show_on_focus(show_on_focus);
                entity.insert((tooltip, parts));
                if let Some(written) = entity.get_ref::<Tooltip>().map(|t| t.last_changed()) {
                    entity.insert(TooltipFromOperation(written));
                }
            }
            TooltipChange::Clear(entity) => {
                if let Ok(mut entity) = world.get_entity_mut(entity) {
                    entity.remove::<(Tooltip, TooltipFromOperation, OperationTooltip)>();
                }
            }
            TooltipChange::Release(entity) => {
                if let Ok(mut entity) = world.get_entity_mut(entity) {
                    entity.remove::<(TooltipFromOperation, OperationTooltip)>();
                }
            }
        }
    }
}

fn tooltip_change(world: &World, binding: &Binding, pair: &Pair) -> Option<TooltipChange> {
    let entity = world.get_entity(binding.entity).ok()?;
    let run = entity.get::<RunOperation>()?;
    let tooltip = entity.get_ref::<Tooltip>();
    let written = entity.get::<TooltipFromOperation>();
    let owned = match (&tooltip, written) {
        (Some(tooltip), Some(written)) => written.owns(tooltip),
        _ => false,
    };
    if entity.contains::<NoOperationTooltip>() {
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
        .get::<OperationTooltipOptions>()
        .copied()
        .unwrap_or_default();
    let info = world
        .get_resource::<Operations>()
        .and_then(|operations| operations.get(&pair.id));
    let parts = match info {
        Some(info) => Parts {
            label: (!options.label_shown)
                .then(|| run.label.as_deref().unwrap_or(info.label()))
                .filter(|label| !label.is_empty()),
            description: (!options.description_shown)
                .then(|| info.description())
                .filter(|description| !description.is_empty()),
            shortcut: pair.shortcut.as_deref().filter(|_| !options.shortcut_shown),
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
        && tooltip.is_some_and(|tooltip| {
            tooltip.side == options.side && tooltip.show_on_focus == options.show_on_focus
        })
        && entity
            .get::<OperationTooltip>()
            .is_some_and(|current| current.matches(&parts));
    (!unchanged).then(|| {
        TooltipChange::Set(
            binding.entity,
            parts.to_tooltip(),
            options.side,
            options.show_on_focus,
        )
    })
}
