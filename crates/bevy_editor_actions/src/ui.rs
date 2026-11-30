use alloc::{borrow::Cow, vec::Vec};

use bevy_app::{App, PostUpdate};
use bevy_ecs::{
    component::Component,
    entity::Entity,
    lifecycle::{Insert, Remove},
    observer::On,
    query::{Has, QueryState, With},
    schedule::IntoScheduleConfigs,
    system::{Commands, Local, Query},
    world::World,
};
use bevy_ui::{InteractionDisabled, UiSystems};
use bevy_ui_widgets::Activate;

use crate::{ActionArgs, EditorAction, EditorActionsCommandsExt, EditorActionsWorldExt};

/// Runs an editor action when the widget it is on emits [`Activate`].
///
/// While bound, the binding owns the widget's disabled state: it adds [`InteractionDisabled`]
/// while the action is unavailable with [`args`](Self::args), unknown, rejects the arguments or
/// its availability check fails, and removes it
/// again when the action becomes available or the binding is removed. An
/// [`InteractionDisabled`] that was already on the widget when the action became unavailable
/// is left alone.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct RunAction {
    /// The id of the action to run.
    pub id: Cow<'static, str>,
    /// The arguments to run it with.
    pub args: ActionArgs,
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
        }
    }

    /// Sets the arguments to run the action with.
    pub fn with_args(mut self, args: ActionArgs) -> Self {
        self.args = args;
        self
    }
}

#[derive(Component)]
struct DisabledByAction;

pub(crate) fn build(app: &mut App) {
    app.add_observer(run_on_activate)
        .add_observer(disable_on_bind)
        .add_observer(clear_on_unbind)
        .add_systems(
            PostUpdate,
            sync_action_availability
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
    disabled: Query<(), With<DisabledByAction>>,
    mut commands: Commands,
) {
    if disabled.contains(remove.entity) {
        commands
            .entity(remove.entity)
            .try_remove::<(DisabledByAction, InteractionDisabled)>();
    }
}

struct Binding {
    entity: Entity,
    id: Cow<'static, str>,
    args: ActionArgs,
    disabled: bool,
    disabled_by_action: bool,
}

fn sync_action_availability(
    world: &mut World,
    bindings: &mut QueryState<(
        Entity,
        &RunAction,
        Has<InteractionDisabled>,
        Has<DisabledByAction>,
    )>,
    mut scratch: Local<Vec<Binding>>,
    mut available: Local<Vec<(Cow<'static, str>, ActionArgs, bool)>>,
) {
    let mut pending = core::mem::take(&mut *scratch);
    pending.extend(
        bindings
            .iter(world)
            .map(|(entity, binding, disabled, disabled_by_action)| Binding {
                entity,
                id: binding.id.clone(),
                args: binding.args.clone(),
                disabled,
                disabled_by_action,
            }),
    );
    if pending.is_empty() {
        *scratch = pending;
        return;
    }

    available.clear();
    for binding in pending.drain(..) {
        let known = available
            .iter()
            .find(|(id, args, _)| *id == binding.id && *args == binding.args)
            .map(|(.., is_available)| *is_available);
        let is_available = match known {
            Some(is_available) => is_available,
            None => {
                let is_available = world
                    .is_editor_action_available_with(&binding.id, binding.args.clone())
                    .unwrap_or(false);
                available.push((binding.id, binding.args, is_available));
                is_available
            }
        };
        let Ok(mut entity) = world.get_entity_mut(binding.entity) else {
            continue;
        };
        if is_available && binding.disabled_by_action {
            entity.remove::<(DisabledByAction, InteractionDisabled)>();
        } else if !is_available && !binding.disabled {
            entity.insert((DisabledByAction, InteractionDisabled));
        }
    }
    *scratch = pending;
}
