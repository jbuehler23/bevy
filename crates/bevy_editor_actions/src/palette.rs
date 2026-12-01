use alloc::{borrow::Cow, boxed::Box, string::String, vec::Vec};

use bevy_app::App;
use bevy_ecs::{resource::Resource, world::World};

use crate::{ActionArgs, EditorAction, EditorActions};

/// An entry of a command palette: a label and the action it runs with fixed arguments.
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteEntry {
    /// The text shown and searched.
    pub label: String,
    /// The id of the action.
    pub action: Cow<'static, str>,
    /// The arguments to run it with.
    pub args: ActionArgs,
}

impl PaletteEntry {
    /// An entry labeled `label` that runs the action registered under `action` with no arguments.
    pub fn new(label: impl Into<String>, action: impl Into<Cow<'static, str>>) -> Self {
        Self {
            label: label.into(),
            action: action.into(),
            args: ActionArgs::new(),
        }
    }

    /// An entry labeled `label` that runs `A` with no arguments.
    pub fn of<A: EditorAction>(label: impl Into<String>) -> Self {
        Self::new(label, A::ID)
    }

    /// Sets the arguments the action runs with.
    pub fn with_args(mut self, args: ActionArgs) -> Self {
        self.args = args;
        self
    }
}

type PaletteProvider = Box<dyn Fn(&World) -> Vec<PaletteEntry> + Send + Sync>;

/// The entries a command palette lists besides the actions that need no arguments.
///
/// Static entries are fixed when added. A provider is called with the world each time the list is
/// built, so its entries can follow the state of the app.
#[derive(Resource, Default)]
pub struct ActionPalette {
    entries: Vec<PaletteEntry>,
    providers: Vec<PaletteProvider>,
}

impl ActionPalette {
    /// Adds a static entry.
    pub fn push(&mut self, entry: PaletteEntry) -> &mut Self {
        self.entries.push(entry);
        self
    }

    /// Adds a provider of entries.
    pub fn add_provider(
        &mut self,
        provider: impl Fn(&World) -> Vec<PaletteEntry> + Send + Sync + 'static,
    ) -> &mut Self {
        self.providers.push(Box::new(provider));
        self
    }

    /// The entries to list now: each registered action that has no required parameters, labeled
    /// with its label, then the static entries, then the entries of each provider.
    pub fn list(world: &World) -> Vec<PaletteEntry> {
        let mut entries: Vec<PaletteEntry> = world
            .get_resource::<EditorActions>()
            .into_iter()
            .flat_map(EditorActions::iter)
            .filter(|info| info.parameters().iter().all(|param| !param.is_required()))
            .map(|info| PaletteEntry::new(info.label(), info.id_cow().clone()))
            .collect();
        if let Some(palette) = world.get_resource::<Self>() {
            entries.extend(palette.entries.iter().cloned());
            for provider in &palette.providers {
                entries.extend(provider(world));
            }
        }
        entries
    }
}

/// Adds entries to the [`ActionPalette`] on an [`App`].
pub trait ActionPaletteAppExt {
    /// Adds a static entry.
    fn add_palette_entry(&mut self, entry: PaletteEntry) -> &mut Self;

    /// Adds a provider whose entries are built from the world each time the palette lists them.
    fn add_palette_provider(
        &mut self,
        provider: impl Fn(&World) -> Vec<PaletteEntry> + Send + Sync + 'static,
    ) -> &mut Self;
}

impl ActionPaletteAppExt for App {
    fn add_palette_entry(&mut self, entry: PaletteEntry) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<ActionPalette>()
            .push(entry);
        self
    }

    fn add_palette_provider(
        &mut self,
        provider: impl Fn(&World) -> Vec<PaletteEntry> + Send + Sync + 'static,
    ) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<ActionPalette>()
            .add_provider(provider);
        self
    }
}

#[cfg(test)]
mod tests {
    use alloc::{format, vec};

    use bevy_ecs::prelude::*;

    use super::*;
    use crate::{prelude::*, ActionInfo};

    #[derive(Resource)]
    struct Count(i64);

    fn noop(In(_): In<ActionArgs>) -> ActionResult {
        ActionResult::Finished
    }

    #[test]
    fn the_palette_lists_actions_without_required_parameters_then_its_entries() {
        let mut app = App::new();
        app.add_plugins(EditorActionsPlugin)
            .insert_resource(Count(1))
            .register_editor_action_with(ActionRegistration::new(
                ActionInfo::new("test.plain", "Plain"),
                noop,
            ))
            .register_editor_action_with(ActionRegistration::new(
                ActionInfo::new("test.optional", "Optional")
                    .with_parameters(vec![ActionParam::new("n", ActionValueKind::Int, "")]),
                noop,
            ))
            .register_editor_action_with(ActionRegistration::new(
                ActionInfo::new("test.required", "Required").with_parameters(vec![
                    ActionParam::new("n", ActionValueKind::Int, "").required(),
                ]),
                noop,
            ))
            .add_palette_entry(
                PaletteEntry::new("Required: Two", "test.required")
                    .with_args(ActionArgs::new().with("n", 2)),
            )
            .add_palette_provider(|world: &World| {
                let count = world.resource::<Count>().0;
                (0..count)
                    .map(|n| {
                        PaletteEntry::new(format!("Required: {n}"), "test.required")
                            .with_args(ActionArgs::new().with("n", n))
                    })
                    .collect()
            });
        let labels = |app: &App| -> Vec<String> {
            ActionPalette::list(app.world())
                .into_iter()
                .map(|entry| entry.label)
                .collect()
        };
        assert_eq!(
            labels(&app),
            ["Plain", "Optional", "Required: Two", "Required: 0"]
        );
        app.world_mut().resource_mut::<Count>().0 = 2;
        assert_eq!(
            labels(&app),
            [
                "Plain",
                "Optional",
                "Required: Two",
                "Required: 0",
                "Required: 1"
            ]
        );
    }
}
