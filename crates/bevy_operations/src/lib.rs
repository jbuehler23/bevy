#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(
    html_logo_url = "https://bevy.org/assets/icon.png",
    html_favicon_url = "https://bevy.org/assets/icon.png"
)]

//! The editor's named operations: the commands that menus, buttons, the command palette and
//! shortcuts run.
//!
//! An operation has an id, a label, a description, declared parameters, an availability check
//! with a reason for when it is unavailable, and an undo declaration, [`OperationUndo`], that says
//! whether an undo step should reverse it. Operations are meant for the editor and for editor
//! extensions: an extension registers its operations the same way the editor registers its own,
//! and gets menu entries, tooltips and palette entries for them.
//!
//! Operations sit above input and are not an input system. They do not read devices or map them
//! to intents. Binding keys to operations belongs to the input manager. The `keys` feature has a
//! small keymap for the editor's shortcuts.
//!
//! An operation is a type implementing [`Operation`], or an [`OperationInfo`] registered with
//! systems at runtime. Registered operations live in the [`Operations`] resource and run by type
//! or by id from a [`World`](bevy_ecs::world::World) or from
//! [`Commands`](bevy_ecs::system::Commands). Each run triggers [`OperationRan`].
//!
//! With the `ui` feature, a `RunOperation` component binds a widget to an operation and gives it
//! a tooltip built from the operation, with its parts in an `OperationTooltip`, and
//! `OperationContextMenu` gives a widget a context menu whose items run operations. The entries of
//! each context menu live in `OperationContextMenus` under a context name, so any crate can add to
//! them.
//!
//! With the `keys` feature, an `OperationKeymap` binds key chords to operations, and the bindings
//! of the contexts in `ActiveOperationContexts` run their operations when their chord is pressed.
//!
//! With the `settings` feature, `KeyBindingSettingsPlugin` saves the bindings that differ from the
//! defaults with `bevy_settings`. An app that does not add it saves nothing.
//!
//! [`OperationPalette`] holds the entries a command palette lists besides the operations that
//! need no arguments.
//!
//! A terrain extension that registers an operation and binds a button to it:
//!
//! ```
//! use bevy_app::App;
//! use bevy_ecs::prelude::*;
//! use bevy_operations::{prelude::*, OperationError, Operations};
//!
//! #[derive(Resource, Default)]
//! struct Brush {
//!     radius: f64,
//! }
//!
//! struct GrowBrush;
//!
//! impl Operation for GrowBrush {
//!     const ID: &'static str = "terrain.brush.grow";
//!     const LABEL: &'static str = "Grow Brush";
//!     const DESCRIPTION: &'static str = "Makes the terrain brush larger";
//!     const UNDO: OperationUndo = OperationUndo::Skipped;
//!
//!     fn run() -> impl OperationSystem {
//!         operation_system(|In(_): In<OperationArgs>, mut brush: ResMut<Brush>| {
//!             brush.radius += 1.0;
//!             OperationResult::Finished
//!         })
//!     }
//!
//!     fn availability() -> impl AvailabilitySystem {
//!         availability_system(|_: In<OperationArgs>, brush: Res<Brush>| brush.radius < 1.0)
//!     }
//! }
//!
//! let mut app = App::new();
//! app.add_plugins(OperationsPlugin)
//!     .init_resource::<Brush>()
//!     .register_operation::<GrowBrush>();
//!
//! #[cfg(feature = "ui")]
//! app.world_mut()
//!     .spawn((bevy_ui_widgets::Button, RunOperation::new::<GrowBrush>()));
//!
//! let world = app.world_mut();
//! assert_eq!(world.run_operation::<GrowBrush>().unwrap(), OperationResult::Finished);
//! assert!(matches!(
//!     world.run_operation_by_id("terrain.brush.grow"),
//!     Err(OperationError::Unavailable(_))
//! ));
//! let info = world.resource::<Operations>().get(GrowBrush::ID).unwrap();
//! assert_eq!(info.undo(), OperationUndo::Skipped);
//! ```

extern crate alloc;

mod args;
#[cfg(feature = "keys")]
mod keys;
#[cfg(feature = "ui")]
mod menu;
mod operation;
mod palette;
mod registry;
mod run;
#[cfg(feature = "settings")]
mod settings;
#[cfg(feature = "ui")]
mod ui;

#[cfg(test)]
mod tests;

pub use args::*;
#[cfg(feature = "keys")]
pub use keys::{
    ActiveOperationContexts, ChordKey, KeyBinding, KeyBindingOverride, KeyChord,
    KeyChordParseError, KeyModifiers, OperationContextSystems, OperationKeymap,
    OperationKeymapAppExt, OperationKeymapSystems, TextInputFocus,
};
#[cfg(feature = "ui")]
pub use menu::{
    operation_menu_items, OperationContextMenu, OperationContextMenuAppExt, OperationContextMenus,
    OperationMenuEntry, OperationMenuItem, ShowOperationContextMenu,
};
pub use operation::*;
pub use palette::{OperationPalette, OperationPaletteAppExt, PaletteEntry};
pub use registry::{OperationInfo, Operations};
pub use run::*;
#[cfg(feature = "settings")]
pub use settings::{
    KeyBindingSettingsPlugin, RemovedKeyBinding, ReplacedKeyBinding, SavedKeyBindings,
    SavedOperationArg, SavedOperationValue,
};
#[cfg(feature = "ui")]
pub use ui::{
    NoOperationTooltip, OperationTooltip, OperationTooltipOptions, RunOperation,
    RunOperationSystems,
};

/// The types and functions needed to declare, register and run operations.
pub mod prelude {
    pub use crate::{
        availability_system, operation_system, reason_system, AvailabilitySystem, Operation,
        OperationArgs, OperationParam, OperationRegistration, OperationResult, OperationSystem,
        OperationUndo, OperationValueKind, OperationsAppExt, OperationsCommandsExt,
        OperationsPlugin, OperationsWorldExt, ReasonSystem,
    };
    #[cfg(feature = "keys")]
    pub use crate::{KeyBinding, KeyChord, OperationKeymapAppExt};
    #[cfg(feature = "ui")]
    pub use crate::{
        OperationContextMenu, OperationContextMenuAppExt, OperationMenuEntry, RunOperation,
    };
}

use bevy_app::{App, Plugin};
use registry::OperationEntry;

/// Adds the [`Operations`] registry and the [`OperationPalette`], with the `keys` feature the
/// `OperationKeymap`, and with the `ui` feature the `RunOperation` binding, its tooltips and the context
/// menus of `OperationContextMenus`.

#[derive(Default)]
pub struct OperationsPlugin;

impl Plugin for OperationsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Operations>()
            .init_resource::<OperationPalette>();
        #[cfg(feature = "keys")]
        keys::build(app);
        #[cfg(feature = "ui")]
        {
            ui::build(app);
            menu::build(app);
        }
        #[cfg(all(feature = "ui", feature = "keys"))]
        keys::build_text_focus(app);
    }
}
