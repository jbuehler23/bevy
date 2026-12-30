//! `time.*` verbs for the Bevy Remote Protocol, which pause, resume and step [`Time<Virtual>`].

use bevy_ecs::{
    change_detection::Mut,
    resource::Resource,
    system::{Commands, In, Res, ResMut},
    world::World,
};
use bevy_time::{Time, Virtual};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{BrpError, BrpResult};

/// The method path for a `time.status` request.
pub const BRP_TIME_STATUS: &str = "time.status";
/// The method path for a `time.pause` request.
pub const BRP_TIME_PAUSE: &str = "time.pause";
/// The method path for a `time.resume` request.
pub const BRP_TIME_RESUME: &str = "time.resume";
/// The method path for a `time.step` request.
pub const BRP_TIME_STEP: &str = "time.step";

/// The response to every `time.*` request.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq)]
pub struct BrpTimeResponse {
    /// Whether virtual time stands still, because it is paused or its speed is zero.
    pub paused: bool,
    /// How fast virtual time runs compared to real time while it is not paused.
    pub relative_speed: f32,
    /// How long virtual time has run, in seconds.
    pub elapsed: f64,
}

type TimeMethod = fn(In<Option<Value>>, &mut World) -> BrpResult;

pub(crate) const TIME_METHODS: [(&str, TimeMethod); 4] = [
    (BRP_TIME_STATUS, time_status),
    (BRP_TIME_PAUSE, time_pause),
    (BRP_TIME_RESUME, time_resume),
    (BRP_TIME_STEP, time_step),
];

/// Adds the `time.*` methods that the app does not have.
#[cfg(all(feature = "http", not(target_family = "wasm")))]
pub(crate) fn add_missing_time_methods(world: &mut World) {
    for (name, method) in TIME_METHODS {
        if !world.resource::<crate::RemoteMethods>().contains(name) {
            let handler = crate::RemoteMethodHandler::Instant(Box::new(
                bevy_ecs::system::IntoSystem::into_system(method),
            ));
            let method = handler.register(world);
            world
                .resource_mut::<crate::RemoteMethods>()
                .insert(name, method);
        }
    }
}

/// Put into the world for the one frame that virtual time runs after a `time.step` request.
#[derive(Resource, Clone, Copy)]
pub(crate) struct TimeStep {
    paused: bool,
    relative_speed: f32,
}

/// Handles a `time.status` request coming from a client.
pub fn time_status(In(_params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let step = world.get_resource::<TimeStep>().copied();
    let time = time(world)?;
    let relative_speed = step.map_or(time.relative_speed(), |step| step.relative_speed);
    serde_json::to_value(BrpTimeResponse {
        paused: step.is_some() || is_stopped(time),
        relative_speed,
        elapsed: time.elapsed_secs_f64(),
    })
    .map_err(BrpError::internal)
}

/// Handles a `time.pause` request coming from a client.
pub fn time_pause(params: In<Option<Value>>, world: &mut World) -> BrpResult {
    world.remove_resource::<TimeStep>();
    time(world)?.pause();
    time_status(params, world)
}

/// Handles a `time.resume` request coming from a client. A speed of zero becomes the normal one.
pub fn time_resume(params: In<Option<Value>>, world: &mut World) -> BrpResult {
    world.remove_resource::<TimeStep>();
    run(time(world)?);
    time_status(params, world)
}

/// Handles a `time.step` request coming from a client. Does nothing while time runs.
pub fn time_step(params: In<Option<Value>>, world: &mut World) -> BrpResult {
    let time = time(world)?;
    if is_stopped(time) {
        let step = TimeStep {
            paused: time.is_paused(),
            relative_speed: time.relative_speed(),
        };
        run(time);
        world.insert_resource(step);
    }
    time_status(params, world)
}

/// Stops virtual time again after the frame of a step.
pub(crate) fn end_time_step(
    step: Res<TimeStep>,
    time: Option<ResMut<Time<Virtual>>>,
    mut commands: Commands,
) {
    if let Some(mut time) = time {
        if step.paused {
            time.pause();
        }
        if step.relative_speed == 0.0 && time.relative_speed() == 1.0 {
            time.set_relative_speed(0.0);
        }
    }
    commands.remove_resource::<TimeStep>();
}

fn time(world: &mut World) -> Result<&mut Time<Virtual>, BrpError> {
    world
        .get_resource_mut::<Time<Virtual>>()
        .map(Mut::into_inner)
        .ok_or_else(|| BrpError::resource_error("The app has no `Time<Virtual>` resource"))
}

fn is_stopped(time: &Time<Virtual>) -> bool {
    time.is_paused() || time.relative_speed() == 0.0
}

fn run(time: &mut Time<Virtual>) {
    if time.relative_speed() == 0.0 {
        time.set_relative_speed(1.0);
    }
    time.unpause();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BrpMessage, BrpSender, RemotePlugin};
    use bevy_app::{App, TaskPoolPlugin};
    use bevy_time::{TimePlugin, TimeUpdateStrategy};
    use core::time::Duration;

    const FRAME: f64 = 0.02;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            TimePlugin,
            RemotePlugin::default(),
        ))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            FRAME,
        )));
        app.finish();
        app.cleanup();
        for _ in 0..3 {
            app.update();
        }
        app
    }

    fn call(app: &mut App, method: &str) -> BrpTimeResponse {
        let (sender, receiver) = async_channel::bounded(1);
        let message = BrpMessage {
            method: method.into(),
            params: None,
            sender,
        };
        let requests = app.world().resource::<BrpSender>();
        requests.try_send(message).unwrap();
        app.update();
        serde_json::from_value(receiver.try_recv().unwrap().unwrap()).unwrap()
    }

    fn elapsed(app: &App) -> f64 {
        app.world().resource::<Time<Virtual>>().elapsed_secs_f64()
    }

    fn frames_since(app: &App, before: f64) -> i32 {
        ((elapsed(app) - before) / FRAME).round() as i32
    }

    #[test]
    fn time_stands_still_from_a_pause_to_a_resume() {
        let mut app = app();
        assert!(!call(&mut app, BRP_TIME_STATUS).paused);
        assert!(call(&mut app, BRP_TIME_PAUSE).paused);
        let before = elapsed(&app);
        app.update();
        assert!(call(&mut app, BRP_TIME_STATUS).paused);
        assert_eq!(frames_since(&app, before), 0);
        assert!(!call(&mut app, BRP_TIME_RESUME).paused);
        app.update();
        assert_eq!(frames_since(&app, before), 1);
    }

    #[test]
    fn a_step_runs_one_frame_and_stays_paused() {
        let mut app = app();
        call(&mut app, BRP_TIME_PAUSE);
        let before = elapsed(&app);
        for step in 1..=3 {
            assert!(call(&mut app, BRP_TIME_STEP).paused);
            app.update();
            app.update();
            assert_eq!(frames_since(&app, before), step);
        }
        assert!(call(&mut app, BRP_TIME_STATUS).paused);
    }

    #[test]
    fn a_step_of_an_app_that_runs_changes_nothing() {
        let mut app = app();
        assert!(!call(&mut app, BRP_TIME_STEP).paused);
        app.update();
        assert!(!call(&mut app, BRP_TIME_STATUS).paused);
    }

    #[test]
    fn an_app_with_a_speed_of_zero_is_paused() {
        let mut app = app();
        app.world_mut()
            .resource_mut::<Time<Virtual>>()
            .set_relative_speed(0.0);
        assert!(call(&mut app, BRP_TIME_STATUS).paused);
        let before = elapsed(&app);
        assert_eq!(call(&mut app, BRP_TIME_STEP).relative_speed, 0.0);
        app.update();
        app.update();
        assert_eq!(frames_since(&app, before), 1);
        assert_eq!(call(&mut app, BRP_TIME_RESUME).relative_speed, 1.0);
    }
}
