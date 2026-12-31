//! An extension of the Bevy editor. It adds an entry to the Debug menu.
//!
//! Pack it for an editor and start that editor with the file:
//!
//! ```bash
//! bevy extension pack --editor path/to/bevy-editor
//! path/to/bevy-editor --extension target/{{project-name}}-0.1.0.bext path/to/project
//! ```

use bevy::{
    editor::{EditorMenuAppExt, EditorMenuEntry, EditorMenus},
    operations::prelude::*,
    prelude::*,
};

struct ExtensionPlugin;

bevy::editor_extension!(ExtensionPlugin);

impl Plugin for ExtensionPlugin {
    fn build(&self, app: &mut App) {
        app.register_operation::<SayHello>()
            .add_editor_menu_entry(EditorMenus::DEBUG, EditorMenuEntry::operation::<SayHello>());
    }
}

struct SayHello;

impl Operation for SayHello {
    const ID: &'static str = "{{crate_name}}.say_hello";
    const LABEL: &'static str = "Say Hello";
    const DESCRIPTION: &'static str = "Writes a greeting to the log";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>| {
            info!("Hello from {{project-name}}");
            OperationOutcome::Finished
        })
    }
}
