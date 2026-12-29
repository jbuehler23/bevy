//! This example demonstrates how to load a scene from a `.bsn` file.
use bevy::prelude::*;

fn main() {
    App::new()
        .add_plugins(DefaultPlugins)
        .add_systems(Startup, setup)
        .add_systems(Update, patrol)
        .run();
}

fn setup(mut commands: Commands) {
    // The file is a scene like any other: it can be patched here, or used as a child.
    commands.queue_spawn_scene(bsn! {
        :"scenes/bsn_file.bsn"
    });
}

/// Moves an entity along a list of points. A component needs no more than this to be used in a file.
#[derive(Component, Reflect, Default, Clone)]
#[reflect(Component, Default)]
struct Patrol {
    points: Vec<Vec3>,
    speed: f32,
    next: usize,
}

fn patrol(mut query: Query<(&mut Transform, &mut Patrol)>, time: Res<Time>) {
    for (mut transform, mut patrol) in &mut query {
        let Some(&target) = patrol.points.get(patrol.next) else {
            continue;
        };
        transform.translation = transform
            .translation
            .move_towards(target, patrol.speed * time.delta_secs());
        if transform.translation == target {
            patrol.next = (patrol.next + 1) % patrol.points.len();
        }
    }
}
