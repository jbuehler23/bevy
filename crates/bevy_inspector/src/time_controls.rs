//! Controls pausing, stepping and changing the speed of the local app's [`Time<Virtual>`].
//!
//! The controls act on the world the inspector runs in. They are hidden while that world has no
//! [`Time<Virtual>`]. The inspector's own panels pace themselves by [`Time<Real>`](bevy_time::Real),
//! so they keep updating while virtual time is paused or slowed down.

use alloc::string::String;

use bevy_app::{App, First, Last, PostUpdate};
use bevy_ecs::{
    change_detection::DetectChangesMut,
    component::Component,
    entity::Entity,
    hierarchy::Children,
    message::message_update_system,
    observer::On,
    query::With,
    reflect::ReflectComponent,
    resource::Resource,
    schedule::IntoScheduleConfigs,
    system::{Commands, In, Query, Res, ResMut},
    template::template,
};
use bevy_feathers::{
    controls::{ButtonVariant, FeathersButton, FeathersNumberInput, NumberInputStep, SoftLimit},
    display::caption,
    rounded_corners::RoundedCorners,
};
use bevy_operations::{OperationArgs, OperationResult, RunOperation};
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_scene::{bsn, on, Scene};
use bevy_time::{Time, TimeSystems, Virtual};
use bevy_ui::{px, AlignItems, Display, FlexDirection, FlexWrap, Node, UiSystems};
use bevy_ui_widgets::{NumericValue, ValueChange};

use crate::{
    entity_tree::InspectorUi,
    operations::{PauseTime, PlayTime, StepTime},
};

/// Marker for the root of [`time_controls`].
#[derive(Component, Debug, Default, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
pub struct TimeControls;

/// One of the controls of [`time_controls`].
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq, Reflect)]
#[reflect(Component, Debug, Default, Clone, PartialEq)]
pub enum TimeControl {
    /// A button that resumes paused virtual time. It is selected while virtual time runs.
    Play,
    /// A button that pauses virtual time. It is selected while virtual time is paused.
    #[default]
    Pause,
    /// A button that runs one frame of paused virtual time, which advances by that frame's real
    /// time scaled by the relative speed.
    Step,
    /// A number input showing the relative speed of virtual time, and setting it between
    /// [`MIN_SPEED`] and [`MAX_SPEED`].
    Speed,
}

/// The lowest relative speed the [`TimeControl::Speed`] input sets.
pub const MIN_SPEED: f32 = 0.05;

/// The highest relative speed the [`TimeControl::Speed`] input sets.
pub const MAX_SPEED: f32 = 100.0;

/// The highest relative speed the [`TimeControl::Speed`] input can be dragged to.
///
/// Higher speeds can still be typed, up to [`MAX_SPEED`].
const MAX_DRAG_SPEED: f32 = 4.0;

/// The relative speed of virtual time, which a resume or a step restores a zero speed to.
const NORMAL_SPEED: f32 = 1.0;

/// A one frame step of paused virtual time.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
pub(crate) struct FrameStep {
    requested: bool,
    /// The state to restore when the frame of the requested step ends.
    restore: Option<StepRestore>,
}

impl FrameStep {
    /// Returns `true` while the frame of a requested step is running.
    fn running(&self) -> bool {
        self.restore.is_some()
    }

    /// Returns `true` if the controls treat virtual time as paused: it is stopped, or running
    /// only for the frame of a step.
    fn paused(&self, time: &Time<Virtual>) -> bool {
        self.running() || stopped(time)
    }
}

/// The virtual time state to restore at the end of the frame of a step.
#[derive(Debug, Clone, Copy, PartialEq)]
struct StepRestore {
    paused: bool,
    speed: f32,
}

/// Returns `true` if virtual time is not advancing: it is paused, or scaled to zero.
fn stopped(time: &Time<Virtual>) -> bool {
    time.is_paused() || time.relative_speed() == 0.0
}

/// A group of buttons that resume, pause and step virtual time, and an input for its speed.
///
/// The controls act on the [`Time<Virtual>`] of the app the inspector runs in, and need
/// [`InspectorPlugin`](crate::InspectorPlugin). The buttons run [`PlayTime`], [`PauseTime`] and
/// [`StepTime`].
pub fn time_controls() -> impl Scene {
    let play = RunOperation::new::<PlayTime>();
    let pause = RunOperation::new::<PauseTime>();
    let step = RunOperation::new::<StepTime>();
    bsn! {
        TimeControls
        InspectorUi
        Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            flex_wrap: FlexWrap::Wrap,
            column_gap: px(6),
            row_gap: px(3),
        }
        Children [
            Node {
                flex_direction: FlexDirection::Row,
                column_gap: px(1),
            }
            Children [
                @FeathersButton {
                    @caption: bsn! { @caption("Play") },
                    @variant: ButtonVariant::Primary,
                    @corners: RoundedCorners::Left,
                }
                TimeControl::Play
                play
                --
                @FeathersButton {
                    @caption: bsn! { @caption("Pause") },
                    @corners: RoundedCorners::None,
                }
                TimeControl::Pause
                pause
                --
                @FeathersButton {
                    @caption: bsn! { @caption("Step") },
                    @corners: RoundedCorners::Right,
                }
                TimeControl::Step
                step
            ]
            --
            @FeathersNumberInput {
                @interior_label_text: {Some("Speed")},
            }
            TimeControl::Speed
            NumberInputStep(0.25)
            template(|_| Ok(SoftLimit::f32(MIN_SPEED..=MAX_DRAG_SPEED)))
            Node { width: px(104) }
            on(speed_changed)
        ]
    }
}

pub(crate) fn add_time_controls(app: &mut App) {
    app.init_resource::<FrameStep>()
        .add_systems(
            First,
            begin_frame_step
                .before(TimeSystems)
                .ambiguous_with(message_update_system),
        )
        .add_systems(Last, end_frame_step)
        .add_systems(
            PostUpdate,
            sync_time_controls
                .ambiguous_with_all()
                .before(UiSystems::Prepare),
        );
}

pub(crate) fn play(
    In(_): In<OperationArgs>,
    time: Option<ResMut<Time<Virtual>>>,
    mut step: ResMut<FrameStep>,
) -> OperationResult {
    let Some(mut time) = time.filter(|time| step.paused(time)) else {
        return OperationResult::Canceled;
    };
    if time.relative_speed() == 0.0 {
        time.set_relative_speed(NORMAL_SPEED);
    }
    time.unpause();
    *step = FrameStep::default();
    OperationResult::Finished
}

pub(crate) fn pause(
    In(_): In<OperationArgs>,
    time: Option<ResMut<Time<Virtual>>>,
    step: Res<FrameStep>,
) -> OperationResult {
    let Some(mut time) = time.filter(|time| !step.paused(time)) else {
        return OperationResult::Canceled;
    };
    time.pause();
    OperationResult::Finished
}

pub(crate) fn step(In(_): In<OperationArgs>, mut step: ResMut<FrameStep>) -> OperationResult {
    step.requested = true;
    OperationResult::Finished
}

pub(crate) fn step_available(
    _: In<OperationArgs>,
    time: Option<Res<Time<Virtual>>>,
    step: Res<FrameStep>,
) -> bool {
    time.is_some_and(|time| step.paused(&time))
}

/// Why [`step`] cannot run while [`step_available`] is false.
pub(crate) fn step_unavailable_reason(
    _: In<OperationArgs>,
    time: Option<Res<Time<Virtual>>>,
) -> Option<String> {
    let reason = match time {
        Some(_) => "Time is not paused",
        None => "This app has no virtual time",
    };
    Some(reason.into())
}

fn speed_changed(
    change: On<ValueChange<f32>>,
    controls: Query<&TimeControl>,
    time: Option<ResMut<Time<Virtual>>>,
) {
    let (Ok(TimeControl::Speed), Some(mut time)) = (controls.get(change.source), time) else {
        return;
    };
    if change.value.is_nan() || change.value == time.relative_speed() {
        return;
    }
    let speed = change.value.clamp(MIN_SPEED, MAX_SPEED);
    if time.relative_speed() != speed {
        time.set_relative_speed(speed);
    }
}

/// Starts the frame of a requested step, before virtual time advances.
///
/// Virtual time is unpaused for the frame, and a zero relative speed is raised to normal speed.
fn begin_frame_step(mut step: ResMut<FrameStep>, time: Option<ResMut<Time<Virtual>>>) {
    if !step.requested {
        return;
    }
    step.requested = false;
    let Some(mut time) = time else {
        return;
    };
    if !stopped(&time) {
        return;
    }
    step.restore = Some(StepRestore {
        paused: time.is_paused(),
        speed: time.relative_speed(),
    });
    if time.relative_speed() == 0.0 {
        time.set_relative_speed(NORMAL_SPEED);
    }
    time.unpause();
}

/// Restores the paused state and relative speed of virtual time after the frame of a step.
fn end_frame_step(mut step: ResMut<FrameStep>, time: Option<ResMut<Time<Virtual>>>) {
    let Some(restore) = step.restore.take() else {
        return;
    };
    let Some(mut time) = time else {
        return;
    };
    if restore.paused {
        time.pause();
    }
    // Undo only the speed the step raised, so that a speed set during the frame survives.
    if restore.speed == 0.0 && time.relative_speed() == NORMAL_SPEED {
        time.set_relative_speed(0.0);
    }
}

fn sync_time_controls(
    time: Option<Res<Time<Virtual>>>,
    step: Res<FrameStep>,
    mut roots: Query<&mut Node, With<TimeControls>>,
    mut controls: Query<(
        Entity,
        &TimeControl,
        Option<&mut ButtonVariant>,
        Option<&NumericValue>,
    )>,
    mut commands: Commands,
) {
    let display = if time.is_some() {
        Display::Flex
    } else {
        Display::None
    };
    for mut node in &mut roots {
        if node.display != display {
            node.display = display;
        }
    }

    let Some(time) = time else {
        return;
    };
    let paused = step.paused(&time);
    // Show the speed the step will restore, rather than the one it raises a zero speed to.
    let shown = step
        .restore
        .map_or(time.relative_speed(), |restore| restore.speed);
    let speed = NumericValue::F32(shown);
    for (entity, control, variant, value) in &mut controls {
        match control {
            TimeControl::Play | TimeControl::Pause => {
                let selected = (*control == TimeControl::Pause) == paused;
                if let Some(mut variant) = variant {
                    variant.set_if_neq(ButtonVariant::selected(selected));
                }
            }
            TimeControl::Speed if value != Some(&speed) => {
                commands.entity(entity).insert(speed);
            }
            TimeControl::Step | TimeControl::Speed => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_app::Update;
    use bevy_ecs::{query::With, world::World};
    use bevy_feathers::controls::FeathersTooltipContent;
    use bevy_input::keyboard::KeyCode;
    use bevy_operations::{
        KeyChord, Operation, OperationError, OperationKeymapAppExt, OperationTooltip, Operations,
        OperationsWorldExt,
    };
    use bevy_scene::WorldSceneExt;
    use bevy_time::{TimePlugin, TimeUpdateStrategy};
    use bevy_ui::InteractionDisabled;
    use bevy_ui_widgets::{Activate, Tooltip};
    use core::time::Duration;

    use crate::{InspectorPlugin, SetInspectorMode};

    const FRAME: Duration = Duration::from_millis(20);

    fn test_app(with_time: bool) -> App {
        app_with(with_time, true)
    }

    fn app_with(with_time: bool, with_plugin: bool) -> App {
        let mut app = crate::inspector_test_app();
        if with_plugin {
            app.add_plugins(InspectorPlugin);
        }
        if with_time {
            app.add_plugins(TimePlugin)
                .insert_resource(TimeUpdateStrategy::ManualDuration(FRAME));
        }
        app.world_mut().spawn_scene(time_controls()).unwrap();
        app.update();
        app
    }

    fn control(app: &mut App, kind: TimeControl) -> Entity {
        let world = app.world_mut();
        world
            .query::<(Entity, &TimeControl)>()
            .iter(world)
            .find(|(_, control)| **control == kind)
            .unwrap()
            .0
    }

    fn click(app: &mut App, kind: TimeControl) {
        let entity = control(app, kind);
        app.world_mut().trigger(Activate { entity });
        app.update();
    }

    fn set_speed(app: &mut App, value: f32) {
        let source = control(app, TimeControl::Speed);
        app.world_mut().trigger(ValueChange {
            source,
            value,
            is_final: true,
        });
        app.update();
    }

    fn virtual_time(app: &App) -> &Time<Virtual> {
        app.world().resource::<Time<Virtual>>()
    }

    fn variant(app: &mut App, kind: TimeControl) -> ButtonVariant {
        let button = control(app, kind);
        app.world().get::<ButtonVariant>(button).unwrap().clone()
    }

    fn step_disabled(app: &mut App) -> bool {
        let step = control(app, TimeControl::Step);
        app.world().get::<InteractionDisabled>(step).is_some()
    }

    fn root_display(world: &mut World) -> Display {
        let mut roots = world.query_filtered::<&Node, With<TimeControls>>();
        roots.single(world).unwrap().display
    }

    #[test]
    fn the_buttons_follow_paused_time() {
        let mut app = test_app(true);
        assert!(!virtual_time(&app).is_paused());
        assert_eq!(variant(&mut app, TimeControl::Play), ButtonVariant::Primary);
        assert!(step_disabled(&mut app));

        click(&mut app, TimeControl::Pause);
        assert!(virtual_time(&app).is_paused());
        assert_eq!(
            variant(&mut app, TimeControl::Pause),
            ButtonVariant::Primary
        );
        assert_eq!(variant(&mut app, TimeControl::Play), ButtonVariant::Normal);
        assert!(!step_disabled(&mut app));

        click(&mut app, TimeControl::Play);
        assert!(!virtual_time(&app).is_paused());
        assert_eq!(variant(&mut app, TimeControl::Play), ButtonVariant::Primary);
        assert!(step_disabled(&mut app));
    }

    #[test]
    fn a_pause_made_by_the_app_shows_on_the_buttons() {
        let mut app = test_app(true);
        app.add_systems(Update, |mut time: ResMut<Time<Virtual>>| time.pause());
        app.update();
        assert_eq!(
            variant(&mut app, TimeControl::Pause),
            ButtonVariant::Primary
        );
        assert_eq!(variant(&mut app, TimeControl::Play), ButtonVariant::Normal);
        assert!(!step_disabled(&mut app));
    }

    #[test]
    fn the_speed_input_sets_the_relative_speed_and_shows_the_apps_speed() {
        let mut app = test_app(true);
        let input = control(&mut app, TimeControl::Speed);
        assert_eq!(
            app.world().get::<NumericValue>(input),
            Some(&NumericValue::F32(1.0))
        );

        set_speed(&mut app, 0.25);
        assert_eq!(virtual_time(&app).relative_speed(), 0.25);

        set_speed(&mut app, f32::NAN);
        assert_eq!(virtual_time(&app).relative_speed(), 0.25);

        app.world_mut()
            .resource_mut::<Time<Virtual>>()
            .set_relative_speed(3.0);
        app.update();
        assert_eq!(
            app.world().get::<NumericValue>(input),
            Some(&NumericValue::F32(3.0))
        );
    }

    #[test]
    fn the_speed_input_keeps_the_speed_above_zero_and_shows_an_app_speed_of_zero() {
        let mut app = test_app(true);
        set_speed(&mut app, 0.0);
        assert_eq!(virtual_time(&app).relative_speed(), MIN_SPEED);
        set_speed(&mut app, -1.0);
        assert_eq!(virtual_time(&app).relative_speed(), MIN_SPEED);

        app.world_mut()
            .resource_mut::<Time<Virtual>>()
            .set_relative_speed(0.0);
        app.update();
        app.update();
        let input = control(&mut app, TimeControl::Speed);
        assert_eq!(
            app.world().get::<NumericValue>(input),
            Some(&NumericValue::F32(0.0))
        );
        assert_eq!(virtual_time(&app).relative_speed(), 0.0);
        assert_eq!(
            variant(&mut app, TimeControl::Pause),
            ButtonVariant::Primary
        );
        assert!(!step_disabled(&mut app));
    }

    #[test]
    fn stepping_and_playing_resume_a_zero_speed() {
        let mut app = test_app(true);
        app.world_mut()
            .resource_mut::<Time<Virtual>>()
            .set_relative_speed(0.0);
        app.update();
        let stopped_at = virtual_time(&app).elapsed();
        app.update();
        assert_eq!(virtual_time(&app).elapsed(), stopped_at);

        click(&mut app, TimeControl::Step);
        assert_eq!(virtual_time(&app).elapsed(), stopped_at + FRAME);
        assert_eq!(virtual_time(&app).relative_speed(), 0.0);
        assert!(!virtual_time(&app).is_paused());
        let input = control(&mut app, TimeControl::Speed);
        assert_eq!(
            app.world().get::<NumericValue>(input),
            Some(&NumericValue::F32(0.0))
        );

        click(&mut app, TimeControl::Play);
        assert_eq!(virtual_time(&app).relative_speed(), NORMAL_SPEED);
        assert!(!virtual_time(&app).is_paused());
    }

    #[test]
    fn a_speed_set_during_the_frame_of_a_step_survives() {
        let mut app = test_app(true);
        app.world_mut()
            .resource_mut::<Time<Virtual>>()
            .set_relative_speed(0.0);
        app.add_systems(Update, |mut time: ResMut<Time<Virtual>>| {
            if !time.is_paused() && time.relative_speed() == NORMAL_SPEED {
                time.set_relative_speed(0.5);
            }
        });
        app.update();

        click(&mut app, TimeControl::Step);
        assert_eq!(virtual_time(&app).relative_speed(), 0.5);
    }

    #[test]
    fn confirming_the_shown_speed_keeps_an_app_speed_outside_the_range() {
        let mut app = test_app(true);
        for speed in [0.0, 250.0] {
            app.world_mut()
                .resource_mut::<Time<Virtual>>()
                .set_relative_speed(speed);
            app.update();
            set_speed(&mut app, speed);
            assert_eq!(virtual_time(&app).relative_speed(), speed);
        }
    }

    #[test]
    fn a_huge_or_infinite_speed_is_clamped_and_time_keeps_running() {
        let mut app = test_app(true);
        set_speed(&mut app, 1e30);
        assert_eq!(virtual_time(&app).relative_speed(), MAX_SPEED);
        set_speed(&mut app, f32::INFINITY);
        assert_eq!(virtual_time(&app).relative_speed(), MAX_SPEED);
        let before = virtual_time(&app).elapsed();
        app.update();
        assert!(virtual_time(&app).elapsed() > before);
    }

    #[test]
    fn a_step_advances_paused_virtual_time_by_one_frame() {
        let mut app = test_app(true);
        click(&mut app, TimeControl::Pause);
        app.update();
        let paused_at = virtual_time(&app).elapsed();
        app.update();
        assert_eq!(virtual_time(&app).elapsed(), paused_at);

        click(&mut app, TimeControl::Step);
        assert_eq!(virtual_time(&app).elapsed(), paused_at + FRAME);
        assert_eq!(virtual_time(&app).delta(), FRAME);
        assert!(virtual_time(&app).is_paused());
        assert_eq!(
            variant(&mut app, TimeControl::Pause),
            ButtonVariant::Primary
        );
        assert_eq!(variant(&mut app, TimeControl::Play), ButtonVariant::Normal);
        assert!(!step_disabled(&mut app));

        app.update();
        assert_eq!(virtual_time(&app).elapsed(), paused_at + FRAME);
        assert_eq!(virtual_time(&app).delta(), Duration::ZERO);
    }

    #[test]
    fn a_step_follows_the_relative_speed() {
        let mut app = test_app(true);
        set_speed(&mut app, 0.5);
        click(&mut app, TimeControl::Pause);
        let paused_at = virtual_time(&app).elapsed();
        click(&mut app, TimeControl::Step);
        assert_eq!(virtual_time(&app).elapsed(), paused_at + FRAME / 2);
        assert!(virtual_time(&app).is_paused());
    }

    #[derive(Resource, Default)]
    struct RunningFrames(Vec<(Duration, bool)>);

    #[test]
    fn a_step_runs_one_whole_frame_of_unpaused_time() {
        let mut app = test_app(true);
        app.init_resource::<RunningFrames>().add_systems(
            Update,
            (|time: Res<Time<Virtual>>, mut frames: ResMut<RunningFrames>| {
                frames.0.push((time.delta(), time.was_paused()));
            })
            .run_if(|time: Res<Time<Virtual>>| !time.is_paused()),
        );
        click(&mut app, TimeControl::Pause);
        app.update();
        app.world_mut().resource_mut::<RunningFrames>().0.clear();

        click(&mut app, TimeControl::Step);
        assert_eq!(app.world().resource::<RunningFrames>().0, [(FRAME, false)]);
        assert!(virtual_time(&app).is_paused());

        app.update();
        app.update();
        assert_eq!(app.world().resource::<RunningFrames>().0.len(), 1);

        click(&mut app, TimeControl::Step);
        assert_eq!(app.world().resource::<RunningFrames>().0.len(), 2);
    }

    #[test]
    fn a_step_advances_by_at_most_the_max_delta() {
        let mut app = test_app(true);
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs(2)));
        click(&mut app, TimeControl::Pause);
        let paused_at = virtual_time(&app).elapsed();
        let max_delta = virtual_time(&app).max_delta();
        click(&mut app, TimeControl::Step);
        assert_eq!(virtual_time(&app).elapsed(), paused_at + max_delta);
    }

    #[test]
    fn without_the_inspector_plugin_clicks_do_not_panic_and_do_not_step() {
        let mut app = app_with(true, false);
        click(&mut app, TimeControl::Pause);
        assert!(!virtual_time(&app).is_paused());
        app.world_mut().resource_mut::<Time<Virtual>>().pause();
        app.update();
        let paused_at = virtual_time(&app).elapsed();
        click(&mut app, TimeControl::Step);
        set_speed(&mut app, 2.0);
        assert_eq!(virtual_time(&app).elapsed(), paused_at);
        assert!(virtual_time(&app).is_paused());
    }

    #[test]
    fn the_controls_hide_without_virtual_time() {
        let mut app = test_app(false);
        assert_eq!(root_display(app.world_mut()), Display::None);
        click(&mut app, TimeControl::Play);
        click(&mut app, TimeControl::Pause);
        click(&mut app, TimeControl::Step);
        set_speed(&mut app, 2.0);
        assert!(app.world().get_resource::<Time<Virtual>>().is_none());

        app.insert_resource(Time::<Virtual>::default());
        app.update();
        assert_eq!(root_display(app.world_mut()), Display::Flex);
    }

    #[test]
    fn the_inspector_plugin_registers_the_time_and_mode_operations() {
        let app = test_app(true);
        let operations = app.world().resource::<Operations>();
        for id in [
            PlayTime::ID,
            PauseTime::ID,
            StepTime::ID,
            SetInspectorMode::ID,
        ] {
            assert!(operations.contains(id), "{id} is not registered");
        }
    }

    #[test]
    fn running_step_by_id_while_time_runs_is_unavailable_and_does_nothing() {
        let mut app = test_app(true);
        let world = app.world_mut();
        assert!(!world.is_operation_available(StepTime::ID).unwrap());
        assert!(matches!(
            world.run_operation_by_id(StepTime::ID),
            Err(OperationError::Unavailable(_))
        ));
        assert!(!world.resource::<FrameStep>().requested);
        app.update();
        assert!(!virtual_time(&app).is_paused());
    }

    #[test]
    fn step_is_unavailable_without_virtual_time() {
        let mut app = test_app(false);
        let world = app.world_mut();
        assert!(!world.is_operation_available(StepTime::ID).unwrap());
    }

    #[test]
    fn the_buttons_run_the_time_operations_and_step_follows_its_availability() {
        let mut app = test_app(true);
        for (kind, id) in [
            (TimeControl::Play, PlayTime::ID),
            (TimeControl::Pause, PauseTime::ID),
            (TimeControl::Step, StepTime::ID),
        ] {
            let button = control(&mut app, kind);
            assert_eq!(app.world().get::<RunOperation>(button).unwrap().id, id);
        }
        assert!(step_disabled(&mut app));

        app.world_mut().run_operation::<PauseTime>().unwrap();
        app.update();
        assert!(app
            .world_mut()
            .is_operation_available(StepTime::ID)
            .unwrap());
        assert!(!step_disabled(&mut app));

        app.world_mut().run_operation::<PlayTime>().unwrap();
        app.update();
        assert!(step_disabled(&mut app));
    }

    #[test]
    fn play_and_pause_stay_enabled_and_do_nothing_when_already_in_that_state() {
        let mut app = test_app(true);
        let world = app.world_mut();
        assert_eq!(
            world.run_operation::<PlayTime>().unwrap(),
            OperationResult::Canceled
        );
        assert_eq!(
            world.run_operation::<PauseTime>().unwrap(),
            OperationResult::Finished
        );
        assert_eq!(
            world.run_operation::<PauseTime>().unwrap(),
            OperationResult::Canceled
        );
        app.update();
        for kind in [TimeControl::Play, TimeControl::Pause] {
            let button = control(&mut app, kind);
            assert!(app.world().get::<InteractionDisabled>(button).is_none());
        }
    }

    fn step_tooltip(app: &mut App) -> (Option<String>, Option<OperationTooltip>, bool) {
        let step = control(app, TimeControl::Step);
        let world = app.world();
        (
            world
                .get::<Tooltip>(step)
                .map(|tooltip| tooltip.text.clone()),
            world.get::<OperationTooltip>(step).cloned(),
            world.get::<FeathersTooltipContent>(step).is_some(),
        )
    }

    #[test]
    fn step_tooltip_gives_the_reason_while_time_runs_and_drops_it_when_paused() {
        let mut app = test_app(true);
        app.bind_operation::<StepTime>(KeyChord::code(KeyCode::F10));
        app.update();
        let (text, parts, rich) = step_tooltip(&mut app);
        assert_eq!(
            text.as_deref(),
            Some("Step (F10)\nRuns one frame of paused virtual time\nTime is not paused")
        );
        assert_eq!(parts.unwrap().reason.as_deref(), Some("Time is not paused"));
        assert!(rich);

        click(&mut app, TimeControl::Pause);
        app.update();
        let (text, parts, _) = step_tooltip(&mut app);
        assert_eq!(
            text.as_deref(),
            Some("Step (F10)\nRuns one frame of paused virtual time")
        );
        assert_eq!(parts.unwrap().reason, None);
    }

    #[test]
    fn step_reason_without_virtual_time_says_so() {
        let mut app = test_app(false);
        assert_eq!(
            app.world_mut()
                .operation_unavailable_reason(StepTime::ID, OperationArgs::new())
                .unwrap()
                .as_deref(),
            Some("This app has no virtual time")
        );
    }
}
