//! Writes the types an app registers to a file, without running the app.
//!
//! Tools that work on a project from the outside build it with the `schema_export` cargo feature
//! of `bevy`, start it with [`SCHEMA_EXPORT_VAR`] set, and read the file it leaves.

use alloc::collections::BTreeMap;
use core::error::Error;
use std::{
    env, fs,
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
    process,
};

use bevy_app::{App, Plugin};
use bevy_ecs::{
    reflect::{AppTypeRegistry, ReflectComponent},
    resource::Resource,
    world::World,
};
use bevy_log::error;

use crate::{
    builtin_methods::BrpJsonSchemaResponse,
    schemas::{json_schema::export_type, SchemaTypesMetadata},
};

/// The environment variable that names the file [`SchemaExportPlugin`] writes.
pub const SCHEMA_EXPORT_VAR: &str = "BEVY_SCHEMA_EXPORT";

/// Writes the schema of every registered type and exits the process when [`SCHEMA_EXPORT_VAR`] is
/// set. Without the variable the plugin does nothing.
///
/// The file holds the JSON of a `registry.schema` response. It is written when the app starts to
/// run, after every plugin was built and before [`Plugin::finish`], so no window opens and no
/// system runs. Types registered in [`Plugin::finish`] or later are missing from it.
///
/// `DefaultPlugins` and `MinimalPlugins` contain this plugin with the `schema_export` feature of
/// `bevy`. An app that uses neither can add it before its other plugins. No renderer is created
/// when it is added before `RenderPlugin`.
#[derive(Default)]
pub struct SchemaExportPlugin;

#[derive(Resource)]
struct SchemaExportPath(PathBuf);

impl Plugin for SchemaExportPlugin {
    fn build(&self, app: &mut App) {
        let Some(path) = env::var_os(SCHEMA_EXPORT_VAR).filter(|path| !path.is_empty()) else {
            return;
        };
        app.insert_resource(SchemaExportPath(path.into()));
        #[cfg(feature = "bevy_render")]
        app.insert_resource(bevy_render::settings::SkipRendererCreation);
    }

    fn ready(&self, app: &App) -> bool {
        let Some(SchemaExportPath(path)) = app.world().get_resource() else {
            return true;
        };
        match write_schema(app.world(), path) {
            Ok(()) => process::exit(0),
            Err(error) => {
                error!("could not write the types to {}: {error}", path.display());
                process::exit(1);
            }
        }
    }
}

/// Writes the schema of every type in the [`AppTypeRegistry`] of `world` to the file at `path`, as
/// the JSON of a `registry.schema` response.
///
/// A component that was not used yet is described as if it had been registered in `world`. A type
/// whose [`Default`] panics is left out.
pub fn write_schema(world: &World, path: &Path) -> Result<(), Box<dyn Error>> {
    let types = world
        .get_resource::<AppTypeRegistry>()
        .ok_or("the app has no type registry")?
        .read();
    let default_metadata = SchemaTypesMetadata::default();
    let metadata = world
        .get_resource::<SchemaTypesMetadata>()
        .unwrap_or(&default_metadata);

    let mut unused = World::new();
    for registration in types.iter() {
        if let Some(component) = registration.data::<ReflectComponent>()
            && world
                .components()
                .get_valid_id(registration.type_id())
                .is_none()
        {
            component.register_component(&mut unused);
        }
    }

    let mut schema = BTreeMap::new();
    for registration in types.iter() {
        let components = match world.components().get_valid_id(registration.type_id()) {
            Some(_) => world.components(),
            None => unused.components(),
        };
        let exported = catch_unwind(AssertUnwindSafe(|| {
            export_type(registration, metadata, components, &types)
        }));
        match exported {
            Ok((type_path, exported)) => {
                schema.insert(type_path.into_owned(), exported);
            }
            Err(_) => error!(
                "the default value of {} panicked, so the type is left out",
                registration.type_info().type_path()
            ),
        }
    }

    let answer = serde_json::to_vec(&BrpJsonSchemaResponse {
        id: "urn:bevy-remote:registry".into(),
        schema,
    })?;
    fs::write(path, answer)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schemas::index::SchemaRegistry;
    use bevy_app::Startup;
    use bevy_ecs::component::Component;
    use bevy_reflect::{prelude::ReflectDefault, Reflect};
    use serde_json::json;
    use std::process::Command;

    #[derive(Component, Reflect, Default)]
    #[reflect(Component, Default)]
    struct Needed;

    #[derive(Component, Reflect)]
    #[reflect(Component, Default)]
    #[require(Needed)]
    struct Crate {
        weight: f32,
    }

    impl Default for Crate {
        fn default() -> Self {
            Self { weight: 2.5 }
        }
    }

    #[derive(Component, Reflect)]
    #[reflect(Component, Default)]
    struct Broken;

    impl Default for Broken {
        fn default() -> Self {
            panic!("no default today")
        }
    }

    fn app() -> App {
        let mut app = App::new();
        app.register_type::<Needed>()
            .register_type::<Crate>()
            .register_type::<Broken>();
        app
    }

    fn answer_file(name: &str) -> PathBuf {
        env::temp_dir().join(format!("bevy_schema_{name}_{}.json", process::id()))
    }

    fn read_answer(path: &Path) -> SchemaRegistry {
        let answer = fs::read(path).unwrap();
        fs::remove_file(path).unwrap();
        let answer: BrpJsonSchemaResponse = serde_json::from_slice(&answer).unwrap();
        SchemaRegistry::from_schemas(answer.schema)
    }

    #[test]
    fn describes_components_that_were_not_used_yet() {
        let path = answer_file("unused");
        write_schema(app().world(), &path).unwrap();
        let answer = read_answer(&path);

        let schema = answer
            .iter()
            .find(|schema| schema.short_path() == "Crate")
            .unwrap();
        assert_eq!(schema.default_value(), Some(&json!({ "weight": 2.5 })));
        let required = &schema.component_info().unwrap().required_component_types;
        assert!(required.iter().any(|name| name.ends_with("Needed")));
    }

    #[test]
    fn leaves_out_a_type_whose_default_panics() {
        let path = answer_file("panics");
        write_schema(app().world(), &path).unwrap();
        let answer = read_answer(&path);

        assert!(answer.iter().any(|schema| schema.short_path() == "Needed"));
        assert!(!answer.iter().any(|schema| schema.short_path() == "Broken"));
    }

    #[test]
    fn app_writes_its_types_and_exits_before_startup() {
        const CHILD: &str = "BEVY_SCHEMA_EXPORT_TEST_CHILD";
        if env::var_os(CHILD).is_some() {
            app()
                .add_plugins(SchemaExportPlugin)
                .add_systems(Startup, || process::exit(3))
                .run();
            process::exit(4);
        }

        let path = answer_file("process");
        let output = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "schemas::export::tests::app_writes_its_types_and_exits_before_startup",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env(SCHEMA_EXPORT_VAR, &path)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0));
        let answer = read_answer(&path);
        assert!(answer.iter().any(|schema| schema.short_path() == "Crate"));
    }
}
