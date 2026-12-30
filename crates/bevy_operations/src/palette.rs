//! The entries a command palette lists.

use alloc::{borrow::Cow, boxed::Box, string::String, vec::Vec};

use bevy_app::App;
use bevy_ecs::{resource::Resource, world::World};

use crate::{args::OperationArgs, operation::Operation, registry::Operations};

/// An entry of a command palette: a label and the operation it runs with fixed arguments.
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteEntry {
    /// The text shown and searched.
    pub label: String,
    /// The id of the operation.
    pub operation: Cow<'static, str>,
    /// The arguments to run it with.
    pub args: OperationArgs,
    /// The text shown instead of the operation's description.
    pub description: Option<String>,
    /// The text of the tooltip of the entry, or `None` for no tooltip.
    pub tooltip: Option<String>,
}

impl PaletteEntry {
    /// An entry labeled `label` that runs the operation registered under `operation` with no arguments.
    pub fn new(label: impl Into<String>, operation: impl Into<Cow<'static, str>>) -> Self {
        Self {
            label: label.into(),
            operation: operation.into(),
            args: OperationArgs::new(),
            description: None,
            tooltip: None,
        }
    }

    /// An entry labeled `label` that runs `A` with no arguments.
    pub fn of<A: Operation>(label: impl Into<String>) -> Self {
        Self::new(label, A::ID)
    }

    /// Sets the arguments the operation runs with.
    pub fn with_args(mut self, args: OperationArgs) -> Self {
        self.args = args;
        self
    }

    /// Sets the text shown instead of the operation's description.
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Sets the text of the tooltip.
    pub fn with_tooltip(mut self, tooltip: impl Into<String>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }
}

type PaletteProvider = Box<dyn Fn(&World) -> Vec<PaletteEntry> + Send + Sync>;

/// The entries a command palette lists besides the operations that need no arguments.
///
/// Static entries are fixed when added. A provider is called with the world each time the list is
/// built, so its entries can follow the state of the app.
#[derive(Resource, Default)]
pub struct OperationPalette {
    entries: Vec<PaletteEntry>,
    providers: Vec<PaletteProvider>,
}

impl OperationPalette {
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

    /// The entries to list now: each registered operation that has no required parameters, labeled
    /// with its label, then the static entries, then the entries of each provider.
    pub fn list(world: &World) -> Vec<PaletteEntry> {
        let mut entries: Vec<PaletteEntry> = world
            .get_resource::<Operations>()
            .into_iter()
            .flat_map(Operations::iter)
            .filter(|info| info.parameters().iter().all(|param| !param.is_required()))
            .map(|info| PaletteEntry::new(info.label(), info.id.clone()))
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

/// Adds entries to the [`OperationPalette`] on an [`App`].
pub trait OperationPaletteAppExt {
    /// Adds a static entry.
    fn add_palette_entry(&mut self, entry: PaletteEntry) -> &mut Self;

    /// Adds a provider whose entries are built from the world each time the palette lists them.
    fn add_palette_provider(
        &mut self,
        provider: impl Fn(&World) -> Vec<PaletteEntry> + Send + Sync + 'static,
    ) -> &mut Self;
}

impl OperationPaletteAppExt for App {
    fn add_palette_entry(&mut self, entry: PaletteEntry) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<OperationPalette>()
            .push(entry);
        self
    }

    fn add_palette_provider(
        &mut self,
        provider: impl Fn(&World) -> Vec<PaletteEntry> + Send + Sync + 'static,
    ) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<OperationPalette>()
            .add_provider(provider);
        self
    }
}

#[cfg(test)]
mod tests {
    use alloc::{format, vec};

    use bevy_ecs::prelude::*;

    use super::*;
    use crate::prelude::*;

    #[derive(Resource)]
    struct Count(i64);

    fn noop(_: InRef<OperationArgs>) -> OperationOutcome {
        OperationOutcome::Finished
    }

    #[test]
    fn the_palette_lists_operations_without_required_parameters_then_its_entries() {
        let mut app = App::new();
        app.add_plugins(OperationsPlugin)
            .insert_resource(Count(1))
            .register_operation_with(OperationRegistration::new(
                OperationInfo::new("test.plain", "Plain"),
                noop,
            ))
            .register_operation_with(OperationRegistration::new(
                OperationInfo::new("test.optional", "Optional")
                    .with_parameters(vec![OperationParam::new::<i64>("n", "").optional()]),
                noop,
            ))
            .register_operation_with(OperationRegistration::new(
                OperationInfo::new("test.required", "Required")
                    .with_parameters(vec![OperationParam::new::<i64>("n", "")]),
                noop,
            ))
            .add_palette_entry(
                PaletteEntry::new("Required: Two", "test.required")
                    .with_args(OperationArgs::new().with("n", 2_i64)),
            )
            .add_palette_provider(|world: &World| {
                let count = world.resource::<Count>().0;
                (0..count)
                    .map(|n| {
                        PaletteEntry::new(format!("Required: {n}"), "test.required")
                            .with_args(OperationArgs::new().with("n", n))
                    })
                    .collect()
            });
        let labels = |app: &App| -> Vec<String> {
            OperationPalette::list(app.world())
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
