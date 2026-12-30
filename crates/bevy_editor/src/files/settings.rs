use bevy_app::{App, PostUpdate};
use bevy_ecs::prelude::*;
use bevy_reflect::{std_traits::ReflectDefault, Reflect};
use bevy_settings::{ReflectSettingsGroup, SaveSettingsDeferred, SettingsGroup};

use super::{FilesScope, FilesView, ProjectFiles};

/// How the Project Files panel was left, saved between runs.
#[derive(Resource, SettingsGroup, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Resource, SettingsGroup, Default, Clone, Debug, PartialEq)]
#[settings_group(group = "files", file = "editor")]
pub(super) struct FilesPanelSettings {
    pub view: FilesView,
    /// Kept while the panel knows only the asset folder.
    pub scope: FilesScope,
}

pub(super) fn add_settings(app: &mut App) {
    app.init_resource::<FilesPanelSettings>()
        .register_type::<FilesPanelSettings>()
        .add_systems(
            PostUpdate,
            save_settings.run_if(resource_changed::<ProjectFiles>),
        );
}

/// Shows the files as the settings say. They are loaded once every plugin is built.
pub(super) fn restore_settings(world: &mut World) {
    let settings = *world.resource::<FilesPanelSettings>();
    let mut files = world.resource_mut::<ProjectFiles>();
    files.view = settings.view;
    files.set_scope(settings.scope);
}

fn save_settings(
    files: Res<ProjectFiles>,
    mut settings: ResMut<FilesPanelSettings>,
    mut commands: Commands,
) {
    let scope = match files.project {
        Some(_) => files.scope,
        None => settings.scope,
    };
    let view = files.view;
    if settings.set_if_neq(FilesPanelSettings { view, scope }) {
        commands.queue(SaveSettingsDeferred::default());
    }
}
