use alloc::sync::Arc;
use core::sync::atomic::{AtomicUsize, Ordering};

use bevy_app::App;
use bevy_ecs::prelude::*;
use bevy_render::{render_resource::PipelineCache, Render, RenderApp, RenderSystems};

/// The number of pipelines that the renderer still prepares. It is there if the app draws anything.
#[derive(Resource, Clone, Default)]
pub(crate) struct WaitingPipelines(pub(crate) Arc<AtomicUsize>);

impl WaitingPipelines {
    pub(crate) fn count(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

/// Keeps [`WaitingPipelines`] up to date.
pub(crate) fn count_pipelines(app: &mut App) {
    if app.world().contains_resource::<WaitingPipelines>() {
        return;
    }
    if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
        let waiting = WaitingPipelines::default();
        render_app
            .insert_resource(waiting.clone())
            .add_systems(Render, count.in_set(RenderSystems::Cleanup));
        app.insert_resource(waiting);
    }
}

fn count(cache: Res<PipelineCache>, waiting: Res<WaitingPipelines>) {
    let count = cache.waiting_pipelines().count();
    waiting.0.store(count, Ordering::Relaxed);
}
