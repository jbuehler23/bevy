//! Lets scripts on the same machine use the editor over the Bevy Remote Protocol. See
//! [`EditorRemotePlugin`].

mod entities;
mod guard;
mod picture;
mod read;
mod run;

#[cfg(test)]
mod tests;

pub use entities::{entity_named, EntityScope};
pub use guard::{read_address, EditorRemoteAddress, EditorRemoteSettings};
pub use read::{EditorProblem, EditorProblems};
pub use run::RemoteRefusals;

use alloc::{boxed::Box, collections::BTreeMap, string::String, vec::Vec};
use core::mem;
use std::path::PathBuf;

use bevy_app::{App, Last, Plugin, PostStartup, PostUpdate, Update};
use bevy_ecs::{
    prelude::*,
    schedule::common_conditions::resource_exists,
    system::{In, IntoSystem},
};
use bevy_inspector::operations::ToggleCommandPalette;
use bevy_log::error;
use bevy_operations::prelude::*;
use bevy_remote::{
    http::RemoteHttpPlugin, BrpResponder, BrpResult, RemoteMethod, RemoteMethodHandler,
    RemoteMethods, RemotePlugin,
};
use serde_json::Value;

/// The largest request that is read, in bytes.
pub const MAX_REQUEST_SIZE: usize = 4 * 1024 * 1024;

/// How many connections can be open at once.
pub const MAX_CONNECTIONS: usize = 64;

/// Answers requests of the Bevy Remote Protocol from programs on the same machine, so that a script can
/// run the operations of the editor, read the open scenes and take pictures of them.
///
/// The server listens on a free port of 127.0.0.1. Its address and a random token are in the
/// [`EditorRemoteAddress`] file, which only the user can read and which is removed at exit. Every
/// request needs the header `Authorization: Bearer <token>`. Requests of web pages are refused.
///
/// `DefaultPlugins` does not add this. It does nothing while [`EditorRemoteSettings`] turns it off, or in
/// an app with a [`RemoteHttpPlugin`] of its own, which would answer requests without the token.
///
/// | Method | Parameters |
/// | --- | --- |
/// | `operations.list` | `search` |
/// | `operations.run` | `operation`, `parameters` |
/// | `operations.run_list` | `operations`, `label` |
/// | `editor.status` | |
/// | `editor.scene.tree` | `document`, `entity`, `depth` |
/// | `editor.scene.entity` | `document`, `entity` |
/// | `editor.scene.text` | `document`, `entity` |
/// | `editor.assets` | `search`, `type`, `limit` |
/// | `editor.types` | `search`, `type`, `limit` |
/// | `editor.problems` | |
/// | `editor.picture` | `position`, `target`, `size`, `handles`, `grid`, `outlines`, `markers`, `leave_out_hidden`, `wait` |
/// | `editor.window.picture` | `wait` |
///
/// `editor.picture` shows the scene in the active tab and `editor.window.picture` the whole window of
/// the editor with its panels and open menus. Both answer with a PNG in base64 and its size, whether it
/// is `complete`, and the files that are `still_loading` or `failed`. What is hidden in the editor is in
/// `editor.picture` unless `leave_out_hidden` is `true`.
///
/// An entity is the id that the methods return, such as `"12v0"`, which stays the same while its scene
/// is open, or its path of names, such as `"/Room/Lamp"`. `"/"` is the root of the scene.
///
/// The entries of `operations.run_list` are `{"operation", "parameters", "as"}`. They are one step of the
/// history, and either all of them happen or none. `"$name"` stands for the entity that the entry with
/// that `as` made, and `"$0"` for that of the first entry.
#[derive(Clone, Debug)]
pub struct EditorRemotePlugin {
    /// The file for the address and the token.
    pub address_file: PathBuf,
}

impl EditorRemotePlugin {
    /// A plugin that writes its address to `address_file`.
    pub fn new(address_file: impl Into<PathBuf>) -> Self {
        Self {
            address_file: address_file.into(),
        }
    }
}

impl Plugin for EditorRemotePlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<RemotePlugin>() {
            app.add_plugins(RemotePlugin::empty());
        }
        app.init_resource::<EditorRemoteSettings>()
            .init_resource::<EditorProblems>()
            .init_resource::<RemoteRefusals>()
            .init_resource::<EditorMethods>()
            .add_editor_method("operations.list", run::list_operations)
            .add_editor_method("operations.run", run::run_operation)
            .add_editor_method("operations.run_list", run::run_list)
            .add_editor_method("editor.status", read::status)
            .add_editor_method("editor.scene.tree", read::scene_tree)
            .add_editor_method("editor.scene.entity", read::scene_entity)
            .add_editor_method("editor.scene.text", read::scene_text)
            .add_editor_method("editor.assets", read::assets)
            .add_editor_method("editor.types", read::types)
            .add_editor_method("editor.problems", read::problems)
            .add_deferred_editor_method("editor.picture", picture::start_picture)
            .add_deferred_editor_method("editor.window.picture", picture::start_window_picture)
            .add_editor_problems(read::scene_problems)
            .add_editor_problems(read::recovery_problems)
            .refuse_remote_operation(
                ToggleCommandPalette::ID,
                "The command palette is for people. Use `operations.list`",
            )
            .add_systems(
                Update,
                run::exit_late.run_if(resource_exists::<run::LateExit>),
            );
        picture::build(app);
    }

    fn finish(&self, app: &mut App) {
        let settings = app.world().resource::<EditorRemoteSettings>();
        if !settings.enabled {
            return;
        }
        if app.is_plugin_added::<RemoteHttpPlugin>() {
            error!("scripts cannot use the editor, because the app has its own `RemoteHttpPlugin`");
            return;
        }
        let guard = guard::Guard::new(self.address_file.clone());
        RemoteHttpPlugin::default()
            .with_port(0)
            .with_render_port(None)
            .with_max_request_size(MAX_REQUEST_SIZE)
            .with_max_connections(MAX_CONNECTIONS)
            .with_request_check(guard.check())
            .build(app);
        app.insert_resource(guard)
            .add_systems(PostStartup, guard::write_address)
            .add_systems(PostUpdate, guard::follow_settings)
            .add_systems(Last, guard::remove_address_on_exit);
        offer_methods(app.world_mut());
    }
}

/// The methods that are not offered yet.
#[derive(Resource, Default)]
struct EditorMethods(BTreeMap<String, RemoteMethod>);

/// Offers the methods if the requests for them are checked.
fn offer_methods(world: &mut World) {
    if world.contains_resource::<guard::Guard>() {
        let added = mem::take(&mut world.resource_mut::<EditorMethods>().0);
        let mut methods = world.resource_mut::<RemoteMethods>();
        for (name, method) in added {
            methods.insert(name, method);
        }
    }
}

/// Extends [`App`] for what [`EditorRemotePlugin`] answers. It has to be added before.
pub trait EditorRemoteAppExt {
    /// Adds a method that answers at once, in place of one with the same name.
    fn add_editor_method<M>(
        &mut self,
        name: &str,
        method: impl IntoSystem<In<Option<Value>>, BrpResult, M>,
    ) -> &mut Self;

    /// Adds a method that can answer on a later frame, in place of one with the same name.
    fn add_deferred_editor_method<M>(
        &mut self,
        name: &str,
        method: impl IntoSystem<In<(Option<Value>, BrpResponder)>, (), M>,
    ) -> &mut Self;

    /// Adds a source of problems for the method `editor.problems`.
    fn add_editor_problems(&mut self, source: fn(&mut World) -> Vec<EditorProblem>) -> &mut Self;

    /// Refuses to run the operation `id` for scripts, because of `reason`.
    fn refuse_remote_operation(&mut self, id: &'static str, reason: impl Into<String>)
        -> &mut Self;
}

impl EditorRemoteAppExt for App {
    fn add_editor_method<M>(
        &mut self,
        name: &str,
        method: impl IntoSystem<In<Option<Value>>, BrpResult, M>,
    ) -> &mut Self {
        let handler = RemoteMethodHandler::Instant(Box::new(IntoSystem::into_system(method)));
        add_method(self, name, handler)
    }

    fn add_deferred_editor_method<M>(
        &mut self,
        name: &str,
        method: impl IntoSystem<In<(Option<Value>, BrpResponder)>, (), M>,
    ) -> &mut Self {
        let handler = RemoteMethodHandler::Deferred(Box::new(IntoSystem::into_system(method)));
        add_method(self, name, handler)
    }

    fn add_editor_problems(&mut self, source: fn(&mut World) -> Vec<EditorProblem>) -> &mut Self {
        let mut problems = self.world_mut().get_resource_or_init::<EditorProblems>();
        problems.0.push(source);
        self
    }

    fn refuse_remote_operation(
        &mut self,
        id: &'static str,
        reason: impl Into<String>,
    ) -> &mut Self {
        let mut refusals = self.world_mut().get_resource_or_init::<RemoteRefusals>();
        refusals.0.insert(id, reason.into());
        self
    }
}

fn add_method<'a>(app: &'a mut App, name: &str, handler: RemoteMethodHandler) -> &'a mut App {
    let world = app.world_mut();
    let method = handler.register(world);
    let mut methods = world.resource_mut::<EditorMethods>();
    methods.0.insert(name.into(), method);
    offer_methods(world);
    app
}
