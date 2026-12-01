//! Tooltips shown when the mouse pointer rests on an entity or keyboard focus reaches it.

use core::time::Duration;

use bevy_app::{App, Plugin, PreUpdate};
use bevy_camera::{Camera, NormalizedRenderTarget};
use bevy_ecs::{
    component::Component,
    entity::{ContainsEntity, Entity, EntityHashMap, EntityHashSet},
    event::EntityEvent,
    hierarchy::ChildOf,
    message::MessageReader,
    query::{Has, With},
    reflect::{ReflectComponent, ReflectEvent, ReflectResource},
    resource::Resource,
    schedule::IntoScheduleConfigs,
    system::{Commands, Query, Res, ResMut, SystemParam},
};
use bevy_input::{
    keyboard::{KeyCode, KeyboardInput},
    ButtonState,
};
use bevy_input_focus::{InputFocus, InputFocusSystems, InputFocusVisible};
use bevy_math::Vec2;
use bevy_picking::{
    hover::HoverMap,
    pointer::{PointerAction, PointerId, PointerInput, PointerLocation},
    PickingSystems,
};
use bevy_reflect::{std_traits::ReflectDefault, Reflect};
use bevy_time::{Real, Time};
use bevy_ui::{ComputedNode, DefaultUiCamera, InteractionDisabled, UiScale};
use bevy_window::{CursorEntered, CursorLeft, WindowFocused};

use crate::popover::{PopoverAnchor, PopoverSide};

/// Gives an entity a tooltip. The styling layer shows it on [`ShowTooltip`] and hides it on
/// [`HideTooltip`].
///
/// The tooltip shows once the mouse pointer rests on the entity or a descendant for the warmup in
/// [`TooltipDelays`], or, unless [`show_on_focus`](Self::show_on_focus) is false, once the entity
/// has had visible keyboard focus for that long. The nearest
/// ancestor with a [`Tooltip`] wins, and one tooltip shows at a time. Within the cooldown after a
/// tooltip hides, the next one shows at once. It hides when the pointer or focus leaves, when the
/// pointer leaves the window or the window loses focus, on a press, scroll or Escape, and when the
/// entity is despawned. Escape is not consumed, so it also reaches the focused entity. Entities
/// with [`InteractionDisabled`] still show their tooltips, which often say why they are disabled,
/// but a shown tooltip hides when its entity becomes disabled.
#[derive(Component, Clone, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Clone, Debug, PartialEq)]
pub struct Tooltip {
    /// The text of the tooltip.
    pub text: String,
    /// The side of the entity where the tooltip is shown when there is room for it.
    pub side: PopoverSide,
    /// Overrides [`TooltipDelays::warmup`] for this tooltip.
    pub warmup: Option<Duration>,
    /// Whether visible keyboard focus shows the tooltip, as well as the mouse pointer.
    pub show_on_focus: bool,
}

impl Default for Tooltip {
    fn default() -> Self {
        Self::new("")
    }
}

impl Tooltip {
    /// A tooltip showing `text` above the entity.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            side: PopoverSide::Top,
            warmup: None,
            show_on_focus: true,
        }
    }

    /// Shows the tooltip on `side` of the entity when there is room for it.
    pub fn with_side(mut self, side: PopoverSide) -> Self {
        self.side = side;
        self
    }

    /// Uses `warmup` instead of [`TooltipDelays::warmup`] for this tooltip.
    pub fn with_warmup(mut self, warmup: Duration) -> Self {
        self.warmup = Some(warmup);
        self
    }

    /// Sets whether visible keyboard focus shows the tooltip. With `false` only the mouse pointer
    /// shows it.
    pub fn with_show_on_focus(mut self, show_on_focus: bool) -> Self {
        self.show_on_focus = show_on_focus;
        self
    }
}

/// Delays that control when tooltips show.
#[derive(Resource, Clone, Debug, PartialEq, Reflect)]
#[reflect(Resource, Default, Clone, Debug, PartialEq)]
pub struct TooltipDelays {
    /// How long the pointer rests on an entity, or keyboard focus stays on it, before its tooltip
    /// shows.
    pub warmup: Duration,
    /// How long after a tooltip hides the next one shows without waiting for the warmup.
    pub cooldown: Duration,
}

impl Default for TooltipDelays {
    fn default() -> Self {
        Self {
            warmup: Duration::from_millis(500),
            cooldown: Duration::from_millis(300),
        }
    }
}

/// Sent to an entity with a [`Tooltip`] when its tooltip should be shown. Changes to the
/// [`Tooltip`] while it is shown are left to the styling layer to follow.
#[derive(EntityEvent, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Event)]
pub struct ShowTooltip {
    /// The entity with the [`Tooltip`].
    pub entity: Entity,
    /// What to place the tooltip against: the entity itself when it is a UI node, otherwise the
    /// pointer position in the UI space of the default UI camera.
    pub anchor: PopoverAnchor,
}

/// Sent to an entity with a [`Tooltip`] when its tooltip should be hidden. The entity may have
/// been despawned.
#[derive(EntityEvent, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Event)]
pub struct HideTooltip {
    /// The entity with the [`Tooltip`].
    pub entity: Entity,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ShownTooltip {
    owner: Entity,
    anchor: PopoverAnchor,
    disabled: bool,
}

/// Tracks which tooltip is shown and which one is waiting for its warmup.
#[derive(Resource, Default, Debug)]
pub struct TooltipState {
    shown: Option<ShownTooltip>,
    candidate: Option<Entity>,
    candidate_since: Duration,
    dismissed: bool,
    last_hidden: Option<Duration>,
    cursor_outside: EntityHashSet,
    window_focus: EntityHashMap<bool>,
}

impl TooltipState {
    /// The entity whose tooltip is shown, if any.
    pub fn shown(&self) -> Option<Entity> {
        self.shown.map(|shown| shown.owner)
    }

    fn hide(&mut self, commands: &mut Commands, now: Option<Duration>) {
        if let Some(shown) = self.shown.take() {
            commands.trigger(HideTooltip {
                entity: shown.owner,
            });
            if now.is_some() {
                self.last_hidden = now;
            }
        }
    }
}

#[derive(SystemParam)]
struct TooltipInputs<'w, 's> {
    pointer: Option<MessageReader<'w, 's, PointerInput>>,
    keys: Option<MessageReader<'w, 's, KeyboardInput>>,
    cursor_left: Option<MessageReader<'w, 's, CursorLeft>>,
    cursor_entered: Option<MessageReader<'w, 's, CursorEntered>>,
    window_focused: Option<MessageReader<'w, 's, WindowFocused>>,
}

#[derive(SystemParam)]
struct PointerSpace<'w, 's> {
    pointers: Query<'w, 's, (&'static PointerId, &'static PointerLocation)>,
    default_camera: DefaultUiCamera<'w, 's>,
    cameras: Query<'w, 's, &'static Camera>,
    ui_scale: Option<Res<'w, UiScale>>,
}

impl PointerSpace<'_, '_> {
    fn mouse(&self) -> Option<&bevy_picking::pointer::Location> {
        self.pointers
            .iter()
            .find(|(id, _)| **id == PointerId::Mouse)
            .and_then(|(_, location)| location.location())
    }

    fn mouse_window(&self) -> Option<Entity> {
        match self.mouse()?.target {
            NormalizedRenderTarget::Window(window) => Some(window.entity()),
            _ => None,
        }
    }

    fn mouse_in_ui_space(&self) -> Option<Vec2> {
        let position = self.mouse()?.position;
        let ui_scale = self.ui_scale.as_ref().map_or(1.0, |scale| scale.0);
        let camera = self
            .default_camera
            .get()
            .and_then(|camera| self.cameras.get(camera).ok());
        let Some(camera) = camera else {
            return Some(position / ui_scale);
        };
        let scale_factor = camera.target_scaling_factor().unwrap_or(1.0);
        let viewport_min = camera
            .physical_viewport_rect()
            .map_or(Vec2::ZERO, |rect| rect.min.as_vec2());
        Some((position * scale_factor - viewport_min) / (scale_factor * ui_scale))
    }
}

fn nearest_tooltip_owner(
    entity: Entity,
    q_parent: &Query<&ChildOf>,
    q_tooltip: &Query<(&Tooltip, Has<InteractionDisabled>)>,
) -> Option<Entity> {
    core::iter::once(entity)
        .chain(q_parent.iter_ancestors(entity))
        .find(|ancestor| q_tooltip.contains(*ancestor))
}

fn update_tooltips(
    time: Option<Res<Time<Real>>>,
    delays: Res<TooltipDelays>,
    mut state: ResMut<TooltipState>,
    hover_map: Option<Res<HoverMap>>,
    focus: Option<Res<InputFocus>>,
    focus_visible: Option<Res<InputFocusVisible>>,
    mut inputs: TooltipInputs,
    pointer_space: PointerSpace,
    q_tooltip: Query<(&Tooltip, Has<InteractionDisabled>)>,
    q_parent: Query<&ChildOf>,
    q_ui_node: Query<(), With<ComputedNode>>,
    mut commands: Commands,
) {
    let Some(time) = time else {
        return;
    };
    let now = time.elapsed();

    let mut moved = false;
    let mut dismiss = false;
    if let Some(pointer) = inputs.pointer.as_mut() {
        for input in pointer.read() {
            if input.pointer_id != PointerId::Mouse {
                continue;
            }
            match input.action {
                PointerAction::Move { .. } => moved = true,
                PointerAction::Press(_) | PointerAction::Scroll { .. } => dismiss = true,
                _ => {}
            }
        }
    }
    if let Some(keys) = inputs.keys.as_mut() {
        for key in keys.read() {
            if key.key_code == KeyCode::Escape && key.state == ButtonState::Pressed {
                dismiss = true;
            }
        }
    }
    if let Some(cursor_left) = inputs.cursor_left.as_mut() {
        for left in cursor_left.read() {
            state.cursor_outside.insert(left.window);
        }
    }
    if let Some(cursor_entered) = inputs.cursor_entered.as_mut() {
        for entered in cursor_entered.read() {
            state.cursor_outside.remove(&entered.window);
        }
    }
    if let Some(window_focused) = inputs.window_focused.as_mut() {
        for focused in window_focused.read() {
            state.window_focus.insert(focused.window, focused.focused);
        }
    }

    let pointer_in_window = pointer_space.mouse_window().is_none_or(|window| {
        !state.cursor_outside.contains(&window) && state.window_focus.get(&window) != Some(&false)
    });
    let app_focused =
        state.window_focus.is_empty() || state.window_focus.values().any(|focused| *focused);

    let hover_owner = hover_map
        .as_ref()
        .filter(|_| pointer_in_window)
        .and_then(|hover_map| hover_map.get(&PointerId::Mouse))
        .and_then(|hits| {
            hits.iter()
                .min_by(|a, b| a.1.depth.total_cmp(&b.1.depth))
                .map(|(entity, _)| *entity)
        })
        .and_then(|entity| nearest_tooltip_owner(entity, &q_parent, &q_tooltip));
    let focus_owner = focus
        .as_ref()
        .and_then(|focus| focus.get())
        .filter(|_| app_focused && focus_visible.as_ref().is_some_and(|visible| visible.0))
        .and_then(|entity| nearest_tooltip_owner(entity, &q_parent, &q_tooltip))
        .filter(|owner| {
            q_tooltip
                .get(*owner)
                .is_ok_and(|(tooltip, _)| tooltip.show_on_focus)
        });
    let from_hover = hover_owner.is_some();
    let candidate = hover_owner.or(focus_owner);

    if let Some(shown) = state.shown {
        match q_tooltip.get(shown.owner) {
            Err(_) => state.hide(&mut commands, Some(now)),
            Ok((_, disabled)) if disabled && !shown.disabled => {
                state.hide(&mut commands, None);
                state.dismissed = true;
            }
            Ok(_) => {}
        }
    }

    if candidate != state.candidate {
        state.hide(&mut commands, Some(now));
        state.candidate = candidate;
        state.candidate_since = now;
        state.dismissed = false;
    } else if moved && from_hover && state.shown.is_none() {
        state.candidate_since = now;
    }

    if dismiss && candidate.is_some() {
        if state.shown.is_some() {
            state.hide(&mut commands, None);
            state.dismissed = true;
        } else if from_hover {
            state.candidate_since = now;
        } else {
            state.dismissed = true;
        }
    }

    if state.shown.is_some() || state.dismissed {
        return;
    }
    let Some(owner) = candidate else {
        return;
    };
    let Ok((tooltip, disabled)) = q_tooltip.get(owner) else {
        return;
    };
    let warmup = tooltip.warmup.unwrap_or(delays.warmup);
    let warm = state
        .last_hidden
        .is_some_and(|hidden| now.saturating_sub(hidden) <= delays.cooldown);
    if !warm && now.saturating_sub(state.candidate_since) < warmup {
        return;
    }

    let anchor = match pointer_space.mouse_in_ui_space() {
        Some(point) if from_hover && !q_ui_node.contains(owner) => PopoverAnchor::Point(point),
        _ => PopoverAnchor::Entity(owner),
    };
    state.shown = Some(ShownTooltip {
        owner,
        anchor,
        disabled,
    });
    commands.trigger(ShowTooltip {
        entity: owner,
        anchor,
    });
}

/// Plugin that shows and hides [`Tooltip`]s.
pub struct TooltipPlugin;

impl Plugin for TooltipPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TooltipDelays>()
            .init_resource::<TooltipState>()
            .add_systems(
                PreUpdate,
                update_tooltips
                    .after(PickingSystems::Hover)
                    .after(InputFocusSystems::Dispatch),
            );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_camera::{ComputedCameraValues, RenderTargetInfo, Viewport};
    use bevy_ecs::observer::On;
    use bevy_input::keyboard::Key;
    use bevy_input_focus::FocusCause;
    use bevy_math::UVec2;
    use bevy_picking::{
        backend::HitData,
        pointer::{Location, PointerButton, PointerMap},
    };
    use bevy_time::{TimePlugin, TimeUpdateStrategy};
    use bevy_ui::IsDefaultUiCamera;
    use bevy_window::WindowRef;

    const FRAME: Duration = Duration::from_millis(100);

    #[derive(Resource, Default)]
    struct Log(Vec<(&'static str, Entity, PopoverAnchor)>);

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((TimePlugin, TooltipPlugin))
            .insert_resource(TimeUpdateStrategy::ManualDuration(FRAME))
            .init_resource::<HoverMap>()
            .init_resource::<InputFocus>()
            .init_resource::<InputFocusVisible>()
            .init_resource::<PointerMap>()
            .init_resource::<Log>()
            .add_message::<PointerInput>()
            .add_message::<KeyboardInput>()
            .add_message::<CursorLeft>()
            .add_message::<CursorEntered>()
            .add_message::<WindowFocused>()
            .add_observer(|show: On<ShowTooltip>, mut log: ResMut<Log>| {
                log.0.push(("show", show.entity, show.anchor));
            })
            .add_observer(|hide: On<HideTooltip>, mut log: ResMut<Log>| {
                log.0.push(("hide", hide.entity, PopoverAnchor::Parent));
            });
        app
    }

    fn hover(app: &mut App, entity: Option<Entity>) {
        let mut hits = EntityHashMap::default();
        if let Some(entity) = entity {
            hits.insert(entity, HitData::new(Entity::PLACEHOLDER, 0.0, None, None));
        }
        app.world_mut()
            .resource_mut::<HoverMap>()
            .insert(PointerId::Mouse, hits);
    }

    fn location(target: NormalizedRenderTarget, position: Vec2) -> Location {
        Location { target, position }
    }

    fn no_target() -> NormalizedRenderTarget {
        NormalizedRenderTarget::None {
            width: 800,
            height: 600,
        }
    }

    fn spawn_mouse(app: &mut App, location: Location) {
        app.world_mut()
            .spawn((PointerId::Mouse, PointerLocation::new(location)));
    }

    fn pointer(app: &mut App, action: PointerAction) {
        let location = location(no_target(), Vec2::new(40.0, 30.0));
        app.world_mut()
            .write_message(PointerInput::new(PointerId::Mouse, location, action));
    }

    fn press(app: &mut App) {
        pointer(app, PointerAction::Press(PointerButton::Primary));
    }

    fn escape(app: &mut App) {
        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::Escape,
            logical_key: Key::Escape,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
    }

    fn focus(app: &mut App, entity: Option<Entity>) {
        let mut focus = app.world_mut().resource_mut::<InputFocus>();
        match entity {
            Some(entity) => focus.set(entity, FocusCause::Navigated),
            None => focus.clear(),
        }
        app.world_mut().resource_mut::<InputFocusVisible>().0 = true;
    }

    fn update(app: &mut App, frames: usize) {
        for _ in 0..frames {
            app.update();
        }
    }

    fn shown(app: &App) -> Option<Entity> {
        app.world().resource::<TooltipState>().shown()
    }

    fn log(app: &App) -> Vec<(&'static str, Entity)> {
        app.world()
            .resource::<Log>()
            .0
            .iter()
            .map(|(kind, entity, _)| (*kind, *entity))
            .collect()
    }

    fn last_anchor(app: &App) -> PopoverAnchor {
        app.world().resource::<Log>().0.last().unwrap().2
    }

    fn frames_until_shown(app: &mut App) -> usize {
        for frame in 1..=50 {
            app.update();
            if shown(app).is_some() {
                return frame;
            }
        }
        panic!("tooltip never shown");
    }

    #[test]
    fn runs_without_input_or_picking_plugins() {
        let mut app = App::new();
        app.add_plugins(TooltipPlugin);
        app.world_mut().spawn(Tooltip::new("Save"));
        update(&mut app, 3);
    }

    #[test]
    fn shows_after_the_pointer_rests_for_the_warmup() {
        let mut app = app();
        let owner = app.world_mut().spawn(Tooltip::new("Save")).id();
        hover(&mut app, Some(owner));
        update(&mut app, 5);
        assert_eq!(shown(&app), None);
        update(&mut app, 1);
        assert_eq!(shown(&app), Some(owner));
        assert_eq!(log(&app), vec![("show", owner)]);
    }

    #[test]
    fn pointer_movement_restarts_the_warmup() {
        let mut app = app();
        let owner = app.world_mut().spawn(Tooltip::new("Save")).id();
        hover(&mut app, Some(owner));
        update(&mut app, 4);
        pointer(
            &mut app,
            PointerAction::Move {
                delta: Vec2::new(1.0, 0.0),
            },
        );
        assert_eq!(frames_until_shown(&mut app), 6);
    }

    #[test]
    fn per_tooltip_warmup_overrides_the_default() {
        let mut app = app();
        let owner = app
            .world_mut()
            .spawn(Tooltip::new("Save").with_warmup(Duration::from_millis(200)))
            .id();
        hover(&mut app, Some(owner));
        assert_eq!(frames_until_shown(&mut app), 3);
    }

    #[test]
    fn nearest_ancestor_with_a_tooltip_wins() {
        let mut app = app();
        let outer = app.world_mut().spawn(Tooltip::new("Panel")).id();
        let inner = app
            .world_mut()
            .spawn((Tooltip::new("Button"), ChildOf(outer)))
            .id();
        let label = app.world_mut().spawn(ChildOf(inner)).id();
        hover(&mut app, Some(label));
        frames_until_shown(&mut app);
        assert_eq!(shown(&app), Some(inner));
    }

    #[test]
    fn moving_to_another_owner_hides_the_first_before_showing_the_second() {
        let mut app = app();
        let first = app.world_mut().spawn(Tooltip::new("Cut")).id();
        let second = app.world_mut().spawn(Tooltip::new("Copy")).id();
        hover(&mut app, Some(first));
        frames_until_shown(&mut app);
        hover(&mut app, Some(second));
        update(&mut app, 1);
        assert_eq!(
            log(&app),
            vec![("show", first), ("hide", first), ("show", second)]
        );
        assert_eq!(shown(&app), Some(second));
    }

    #[test]
    fn cooldown_skips_the_warmup_only_shortly_after_a_hide() {
        let mut app = app();
        let first = app.world_mut().spawn(Tooltip::new("Cut")).id();
        let second = app.world_mut().spawn(Tooltip::new("Copy")).id();
        hover(&mut app, Some(first));
        frames_until_shown(&mut app);

        hover(&mut app, None);
        update(&mut app, 3);
        hover(&mut app, Some(second));
        update(&mut app, 1);
        assert_eq!(shown(&app), Some(second));

        hover(&mut app, None);
        update(&mut app, 5);
        hover(&mut app, Some(first));
        update(&mut app, 1);
        assert_eq!(shown(&app), None);
        assert_eq!(frames_until_shown(&mut app), 5);
    }

    #[test]
    fn hover_takes_priority_over_focus() {
        let mut app = app();
        let hovered = app.world_mut().spawn(Tooltip::new("Cut")).id();
        let focused = app.world_mut().spawn(Tooltip::new("Copy")).id();
        hover(&mut app, Some(hovered));
        focus(&mut app, Some(focused));
        update(&mut app, 10);
        assert_eq!(log(&app), vec![("show", hovered)]);
    }

    #[test]
    fn hides_when_the_pointer_leaves() {
        let mut app = app();
        let owner = app.world_mut().spawn(Tooltip::new("Save")).id();
        hover(&mut app, Some(owner));
        frames_until_shown(&mut app);
        hover(&mut app, None);
        update(&mut app, 1);
        assert_eq!(shown(&app), None);
        assert_eq!(log(&app), vec![("show", owner), ("hide", owner)]);
    }

    fn window_app() -> (App, Entity, Entity) {
        let mut app = app();
        let window = app.world_mut().spawn_empty().id();
        let target =
            NormalizedRenderTarget::Window(WindowRef::Entity(window).normalize(None).unwrap());
        spawn_mouse(&mut app, location(target, Vec2::new(40.0, 30.0)));
        let owner = app.world_mut().spawn(Tooltip::new("Save")).id();
        hover(&mut app, Some(owner));
        (app, window, owner)
    }

    #[test]
    fn pointer_leaving_the_window_cancels_the_warmup_and_hides() {
        let (mut app, window, owner) = window_app();
        update(&mut app, 3);
        app.world_mut().write_message(CursorLeft { window });
        update(&mut app, 10);
        assert_eq!(shown(&app), None);

        app.world_mut().write_message(CursorEntered { window });
        frames_until_shown(&mut app);
        app.world_mut().write_message(CursorLeft { window });
        update(&mut app, 1);
        assert_eq!(shown(&app), None);
        assert_eq!(log(&app), vec![("show", owner), ("hide", owner)]);
    }

    #[test]
    fn window_losing_focus_cancels_the_warmup_and_hides() {
        let (mut app, window, owner) = window_app();
        update(&mut app, 3);
        app.world_mut().write_message(WindowFocused {
            window,
            focused: false,
        });
        update(&mut app, 10);
        assert_eq!(shown(&app), None);

        app.world_mut().write_message(WindowFocused {
            window,
            focused: true,
        });
        frames_until_shown(&mut app);
        app.world_mut().write_message(WindowFocused {
            window,
            focused: false,
        });
        update(&mut app, 1);
        assert_eq!(shown(&app), None);
        assert_eq!(log(&app), vec![("show", owner), ("hide", owner)]);
    }

    #[test]
    fn window_losing_focus_hides_a_keyboard_focus_tooltip() {
        let mut app = app();
        let window = app.world_mut().spawn_empty().id();
        let owner = app.world_mut().spawn(Tooltip::new("Save")).id();
        focus(&mut app, Some(owner));
        frames_until_shown(&mut app);
        app.world_mut().write_message(WindowFocused {
            window,
            focused: false,
        });
        update(&mut app, 1);
        assert_eq!(shown(&app), None);
    }

    #[test]
    fn press_scroll_or_escape_hides_until_the_pointer_leaves_and_returns() {
        let dismissals: [fn(&mut App); 3] = [
            press,
            |app| {
                pointer(
                    app,
                    PointerAction::Scroll {
                        unit: bevy_input::mouse::MouseScrollUnit::Line,
                        x: 0.0,
                        y: 1.0,
                        phase: bevy_input::touch::TouchPhase::Moved,
                    },
                );
            },
            escape,
        ];
        for dismiss in dismissals {
            let mut app = app();
            let owner = app.world_mut().spawn(Tooltip::new("Save")).id();
            hover(&mut app, Some(owner));
            frames_until_shown(&mut app);
            dismiss(&mut app);
            update(&mut app, 1);
            assert_eq!(shown(&app), None);
            update(&mut app, 10);
            assert_eq!(shown(&app), None);

            hover(&mut app, None);
            update(&mut app, 1);
            hover(&mut app, Some(owner));
            frames_until_shown(&mut app);
        }
    }

    #[test]
    fn press_or_escape_during_the_warmup_restarts_it() {
        for dismiss in [press as fn(&mut App), escape] {
            let mut app = app();
            let owner = app.world_mut().spawn(Tooltip::new("Save")).id();
            hover(&mut app, Some(owner));
            update(&mut app, 3);
            dismiss(&mut app);
            assert_eq!(frames_until_shown(&mut app), 6);
            assert_eq!(log(&app), vec![("show", owner)]);
        }
    }

    #[test]
    fn hides_when_the_owner_is_despawned() {
        let mut app = app();
        let owner = app.world_mut().spawn(Tooltip::new("Save")).id();
        hover(&mut app, Some(owner));
        frames_until_shown(&mut app);
        app.world_mut().entity_mut(owner).despawn();
        update(&mut app, 1);
        assert_eq!(shown(&app), None);
        assert_eq!(log(&app), vec![("show", owner), ("hide", owner)]);
    }

    #[test]
    fn hides_when_the_owner_becomes_disabled() {
        let mut app = app();
        let owner = app.world_mut().spawn(Tooltip::new("Save")).id();
        hover(&mut app, Some(owner));
        frames_until_shown(&mut app);
        app.world_mut()
            .entity_mut(owner)
            .insert(InteractionDisabled);
        update(&mut app, 1);
        assert_eq!(shown(&app), None);
        update(&mut app, 10);
        assert_eq!(shown(&app), None);
    }

    #[test]
    fn disabled_controls_show_their_tooltips() {
        let mut app = app();
        let owner = app
            .world_mut()
            .spawn((Tooltip::new("Needs a selection"), InteractionDisabled))
            .id();
        hover(&mut app, Some(owner));
        assert_eq!(frames_until_shown(&mut app), 6);
        assert_eq!(shown(&app), Some(owner));
    }

    #[test]
    fn changing_the_tooltip_while_shown_sends_nothing_more() {
        let mut app = app();
        let owner = app.world_mut().spawn(Tooltip::new("Save")).id();
        hover(&mut app, Some(owner));
        frames_until_shown(&mut app);
        app.world_mut().get_mut::<Tooltip>(owner).unwrap().text = "Saved".into();
        update(&mut app, 3);
        assert_eq!(log(&app), vec![("show", owner)]);
        assert_eq!(shown(&app), Some(owner));
    }

    #[test]
    fn keyboard_focus_does_not_show_a_hover_only_tooltip() {
        let mut app = app();
        let owner = app
            .world_mut()
            .spawn(Tooltip::new("Save").with_show_on_focus(false))
            .id();
        focus(&mut app, Some(owner));
        update(&mut app, 10);
        assert_eq!(shown(&app), None);

        hover(&mut app, Some(owner));
        frames_until_shown(&mut app);
        assert_eq!(shown(&app), Some(owner));
    }

    #[test]
    fn keyboard_focus_shows_and_blur_hides() {
        let mut app = app();
        let owner = app.world_mut().spawn(Tooltip::new("Save")).id();
        app.world_mut()
            .resource_mut::<InputFocus>()
            .set(owner, FocusCause::Navigated);
        update(&mut app, 10);
        assert_eq!(shown(&app), None);

        focus(&mut app, Some(owner));
        assert_eq!(frames_until_shown(&mut app), 6);

        focus(&mut app, None);
        update(&mut app, 1);
        assert_eq!(shown(&app), None);

        focus(&mut app, Some(owner));
        frames_until_shown(&mut app);
        escape(&mut app);
        update(&mut app, 1);
        assert_eq!(shown(&app), None);
    }

    #[test]
    fn anchors_to_ui_nodes_and_to_the_pointer_otherwise() {
        let mut app = app();
        spawn_mouse(&mut app, location(no_target(), Vec2::new(40.0, 30.0)));
        let ui_owner = app
            .world_mut()
            .spawn((Tooltip::new("Node"), ComputedNode::default()))
            .id();
        let world_owner = app.world_mut().spawn(Tooltip::new("Mesh")).id();

        hover(&mut app, Some(ui_owner));
        frames_until_shown(&mut app);
        assert_eq!(last_anchor(&app), PopoverAnchor::Entity(ui_owner));
        hover(&mut app, Some(world_owner));
        update(&mut app, 1);
        assert_eq!(
            last_anchor(&app),
            PopoverAnchor::Point(Vec2::new(40.0, 30.0))
        );
    }

    fn point_anchor(scale_factor: f32, ui_scale: f32) -> PopoverAnchor {
        let mut app = app();
        app.insert_resource(UiScale(ui_scale));
        app.world_mut().spawn((
            Camera {
                computed: ComputedCameraValues {
                    target_info: Some(RenderTargetInfo {
                        physical_size: UVec2::new(1600, 1200),
                        scale_factor,
                    }),
                    ..Default::default()
                },
                viewport: Some(Viewport {
                    physical_position: UVec2::new(100, 50),
                    physical_size: UVec2::new(800, 600),
                    ..Default::default()
                }),
                ..Default::default()
            },
            IsDefaultUiCamera,
        ));
        spawn_mouse(&mut app, location(no_target(), Vec2::new(140.0, 80.0)));
        let owner = app.world_mut().spawn(Tooltip::new("Mesh")).id();
        hover(&mut app, Some(owner));
        frames_until_shown(&mut app);
        last_anchor(&app)
    }

    #[test]
    fn pointer_anchor_is_in_the_ui_space_of_the_camera_viewport() {
        assert_eq!(
            point_anchor(1.0, 1.0),
            PopoverAnchor::Point(Vec2::new(40.0, 30.0))
        );
        assert_eq!(
            point_anchor(2.0, 1.0),
            PopoverAnchor::Point(Vec2::new(90.0, 55.0))
        );
    }

    #[test]
    fn pointer_anchor_accounts_for_ui_scale() {
        assert_eq!(
            point_anchor(1.0, 2.0),
            PopoverAnchor::Point(Vec2::new(20.0, 15.0))
        );
    }
}
