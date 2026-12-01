#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(
    html_logo_url = "https://bevy.org/assets/icon.png",
    html_favicon_url = "https://bevy.org/assets/icon.png"
)]

//! Named editor actions that buttons, menus and other tools can run.
//!
//! An action is a type implementing [`EditorAction`], or an [`ActionInfo`] registered with
//! systems at runtime. It has an id, a label, declared parameters, a run system, an optional
//! availability system, which receives the same arguments as the run, and an optional reason
//! system that says why the action is unavailable. Registered
//! actions live in the [`EditorActions`] resource and run by type or by id from a
//! [`World`](bevy_ecs::world::World) or from [`Commands`](bevy_ecs::system::Commands). Each run
//! triggers [`ActionRan`].
//!
//! With the `ui` feature, a `RunAction` component binds a widget to an action and gives it a
//! tooltip built from the action, with its parts in an `ActionTooltip`, and
//! `ActionContextMenu` gives a widget a context menu whose items run actions. The entries of each
//! context menu live in `ActionContextMenus` under a context name, so any crate can add to them.
//!
//! With the `keys` feature, an `ActionKeymap` binds key chords to actions, and the bindings of the
//! contexts in `ActiveActionContexts` run their actions when their chord is pressed.
//!
//! With the `settings` feature, `KeyBindingSettingsPlugin` saves the bindings that differ from the
//! defaults with `bevy_settings`. An app that does not add it saves nothing.
//!
//! [`ActionPalette`] holds the entries a command palette lists besides the actions that need no
//! arguments.
//!
//! ```
//! use bevy_app::App;
//! use bevy_ecs::prelude::*;
//! use bevy_editor_actions::{prelude::*, ActionError};
//!
//! #[derive(Resource, Default)]
//! struct Zoom(f64);
//!
//! struct ZoomIn;
//!
//! impl EditorAction for ZoomIn {
//!     const ID: &'static str = "viewport.zoom.in";
//!     const LABEL: &'static str = "Zoom In";
//!     const PARAMETERS: &'static [ActionParam] =
//!         &[ActionParam::new("step", ActionValueKind::Float, "How far to zoom")];
//!
//!     fn run() -> impl ActionSystem {
//!         action_system(|In(args): In<ActionArgs>, mut zoom: ResMut<Zoom>| {
//!             zoom.0 += args.get_f64("step").unwrap_or(1.0);
//!             ActionResult::Finished
//!         })
//!     }
//!
//!     fn availability() -> impl AvailabilitySystem {
//!         availability_system(|In(args): In<ActionArgs>, zoom: Res<Zoom>| {
//!             zoom.0 + args.get_f64("step").unwrap_or(1.0) <= 4.0
//!         })
//!     }
//! }
//!
//! let mut app = App::new();
//! app.add_plugins(EditorActionsPlugin)
//!     .init_resource::<Zoom>()
//!     .register_editor_action::<ZoomIn>();
//!
//! let world = app.world_mut();
//! let result = world.run_editor_action_with::<ZoomIn>(ActionArgs::new().with("step", 4));
//! assert_eq!(result.unwrap(), ActionResult::Finished);
//! assert!(matches!(
//!     world.run_editor_action_by_id("viewport.zoom.in"),
//!     Err(ActionError::Unavailable(_))
//! ));
//! ```

extern crate alloc;

mod action;
mod args;
#[cfg(feature = "keys")]
mod keys;
#[cfg(feature = "ui")]
mod menu;
mod palette;
mod registry;
mod run;
#[cfg(feature = "settings")]
mod settings;
#[cfg(feature = "ui")]
mod ui;

#[cfg(test)]
mod tests;

pub use action::*;
pub use args::*;
#[cfg(feature = "keys")]
pub use keys::{
    ActionContextSystems, ActionKeymap, ActionKeymapAppExt, ActionKeymapSystems,
    ActiveActionContexts, ChordKey, KeyBinding, KeyBindingOverride, KeyChord, KeyChordParseError,
    KeyModifiers, TextInputFocus,
};
#[cfg(feature = "ui")]
pub use menu::{
    action_menu_items, ActionContextMenu, ActionContextMenuAppExt, ActionContextMenus,
    ActionMenuEntry, ActionMenuItem, ShowActionContextMenu,
};
pub use palette::{ActionPalette, ActionPaletteAppExt, PaletteEntry};
pub use registry::{ActionInfo, EditorActions};
pub use run::*;
#[cfg(feature = "settings")]
pub use settings::{
    KeyBindingSettingsPlugin, RemovedKeyBinding, ReplacedKeyBinding, SavedActionArg,
    SavedActionValue, SavedKeyBindings,
};
#[cfg(feature = "ui")]
pub use ui::{ActionTooltip, ActionTooltipOptions, NoActionTooltip, RunAction, RunActionSystems};

/// The types and functions needed to declare, register and run actions.
pub mod prelude {
    pub use crate::{
        action_system, availability_system, reason_system, ActionArgs, ActionParam,
        ActionRegistration, ActionResult, ActionSystem, ActionValueKind, AvailabilitySystem,
        EditorAction, EditorActionsAppExt, EditorActionsCommandsExt, EditorActionsPlugin,
        EditorActionsWorldExt, ReasonSystem,
    };
    #[cfg(feature = "ui")]
    pub use crate::{ActionContextMenu, ActionContextMenuAppExt, ActionMenuEntry, RunAction};
    #[cfg(feature = "keys")]
    pub use crate::{ActionKeymapAppExt, KeyBinding, KeyChord};
}

use bevy_app::{App, Plugin};
use registry::ActionEntry;

/// Adds the [`EditorActions`] registry and the [`ActionPalette`], with the `keys` feature the
/// `ActionKeymap`, and with the `ui` feature the `RunAction` binding, its tooltips and the context
/// menus of `ActionContextMenus`.

#[derive(Default)]
pub struct EditorActionsPlugin;

impl Plugin for EditorActionsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<EditorActions>()
            .init_resource::<ActionPalette>();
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
