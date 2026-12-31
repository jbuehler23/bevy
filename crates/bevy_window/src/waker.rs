use bevy_ecs::resource::Resource;
use bevy_platform::sync::Arc;

/// Wakes the event loop from any thread, so that an app that waits for events updates soon.
///
/// It is there if what runs the event loop inserts it, as `bevy_winit` does.
#[derive(Resource, Clone)]
pub struct EventLoopWaker(Arc<dyn Fn() + Send + Sync>);

impl EventLoopWaker {
    /// Creates a waker that calls `wake`.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(wake))
    }

    /// Wakes the event loop.
    pub fn wake(&self) {
        (self.0)();
    }
}
