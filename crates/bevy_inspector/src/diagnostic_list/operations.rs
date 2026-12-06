//! The row tooltips and the row context menu of the diagnostic list, and its operations.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::{App, PostUpdate};
use bevy_clipboard::Clipboard;
use bevy_diagnostic::{DiagnosticPath, DiagnosticsStore};
use bevy_ecs::{
    component::Component,
    entity::Entity,
    observer::On,
    query::{Changed, QueryState},
    resource::Resource,
    schedule::IntoScheduleConfigs,
    system::{Commands, In, Query, Res, ResMut},
    world::World,
};
use bevy_feathers::{
    controls::{FeathersTooltipContent, FeathersTreeItemHeader},
    theme::ThemedText,
};
use bevy_log::warn;
use bevy_operations::{
    availability_system, operation_menu_items, operation_system, reason_system, AvailabilitySystem,
    Operation, OperationArgs, OperationContextMenuAppExt, OperationContextMenus,
    OperationMenuEntry, OperationParam, OperationResult, OperationSystem, OperationUndo,
    OperationValueKind, Operations, OperationsAppExt, ReasonSystem, ShowOperationContextMenu,
};
use bevy_scene::{bsn, Scene};
use bevy_text::{LineBreak, TextLayout};
use bevy_ui::{widget::Text, UiSystems};
use bevy_ui_widgets::{ContextMenuRequest, HasContextMenu, HideTooltip, ShowTooltip, Tooltip};

use super::{
    descendant_with, sync_diagnostic_list, DiagnosticListSync, DiagnosticRowShown,
    InspectorDiagnosticRow, GRAPH_SAMPLES,
};
use crate::diagnostics::{format_measurement, set_diagnostic_enabled, DiagnosticRecord};

/// The context menu of a row of the diagnostic list. Its target argument is `path`, the path of
/// the diagnostic. An entry for [`ToggleDiagnostic`] without a label of its own reads "Enable" or
/// "Disable" by the diagnostic's state.
pub const DIAGNOSTIC_CONTEXT: &str = "inspector.diagnostic";

const PATH_PARAM: OperationParam = OperationParam::new(
    "path",
    OperationValueKind::String,
    "The path of a diagnostic, such as frame_time",
)
.required();

/// The header line of a diagnostic row, which opens the [`DIAGNOSTIC_CONTEXT`] menu.
#[derive(Component, Debug, Clone)]
#[require(HasContextMenu)]
pub struct DiagnosticRowMenu {
    /// The path of the diagnostic.
    pub path: DiagnosticPath,
}

pub(super) fn build(app: &mut App) {
    app.register_operation::<ToggleDiagnostic>()
        .register_operation::<CopyDiagnosticPath>()
        .add_context_menu_entry(
            DIAGNOSTIC_CONTEXT,
            OperationMenuEntry::operation::<ToggleDiagnostic>(),
        )
        .add_context_menu_entry(
            DIAGNOSTIC_CONTEXT,
            OperationMenuEntry::operation::<CopyDiagnosticPath>(),
        )
        .init_resource::<ShownDiagnosticTooltip>()
        .add_observer(open_diagnostic_row_menu)
        .add_observer(fill_shown_tooltip)
        .add_observer(forget_hidden_tooltip)
        .add_systems(
            PostUpdate,
            (
                describe_diagnostic_rows,
                refresh_shown_tooltip
                    .run_if(|sync: Res<DiagnosticListSync>| sync.timer.just_finished()),
            )
                .chain()
                .ambiguous_with_all()
                .after(sync_diagnostic_list)
                .before(UiSystems::Prepare),
        );
}

/// The target arguments of the diagnostic at `path`.
pub fn diagnostic_args(path: &DiagnosticPath) -> OperationArgs {
    OperationArgs::new().with("path", path.as_str().to_string())
}

fn diagnostic_arg<'w>(
    world: &'w World,
    args: &OperationArgs,
) -> Result<&'w bevy_diagnostic::Diagnostic, &'static str> {
    let path = args.get_str("path").ok_or("No path given")?;
    world
        .get_resource::<DiagnosticsStore>()
        .ok_or("The app has no diagnostics")?
        .iter()
        .find(|diagnostic| diagnostic.path().as_str() == path)
        .ok_or("No diagnostic has this path")
}

#[derive(Resource, Default)]
struct ShownDiagnosticTooltip(Option<Entity>);

fn describe_diagnostic_rows(
    world: &mut World,
    rows: &mut QueryState<(Entity, &InspectorDiagnosticRow), Changed<DiagnosticRowShown>>,
) {
    let changed: Vec<(Entity, DiagnosticPath)> = rows
        .iter(world)
        .map(|(row, diagnostic)| (row, diagnostic.path.clone()))
        .collect();
    let shown = world.resource::<ShownDiagnosticTooltip>().0;
    for (row, path) in changed {
        let Some(header) = descendant_with::<FeathersTreeItemHeader>(world, row) else {
            continue;
        };
        let lines = tooltip_lines(world, &path, shown == Some(header));
        set_tooltip(world, header, lines);
        if world.get::<DiagnosticRowMenu>(header).is_none() {
            world.entity_mut(header).insert(DiagnosticRowMenu { path });
        }
    }
}

fn fill_shown_tooltip(show: On<ShowTooltip>, mut commands: Commands) {
    let header = show.entity;
    commands.queue(move |world: &mut World| {
        let Some(path) = world
            .get::<DiagnosticRowMenu>(header)
            .map(|menu| menu.path.clone())
        else {
            return;
        };
        world.resource_mut::<ShownDiagnosticTooltip>().0 = Some(header);
        let lines = tooltip_lines(world, &path, true);
        set_tooltip(world, header, lines);
    });
}

fn forget_hidden_tooltip(hide: On<HideTooltip>, mut shown: ResMut<ShownDiagnosticTooltip>) {
    if shown.0 == Some(hide.entity) {
        shown.0 = None;
    }
}

fn refresh_shown_tooltip(world: &mut World) {
    let Some(header) = world.resource::<ShownDiagnosticTooltip>().0 else {
        return;
    };
    let Some(path) = world
        .get::<DiagnosticRowMenu>(header)
        .map(|menu| menu.path.clone())
    else {
        world.resource_mut::<ShownDiagnosticTooltip>().0 = None;
        return;
    };
    let lines = tooltip_lines(world, &path, true);
    set_tooltip(world, header, lines);
}

fn tooltip_lines(world: &World, path: &DiagnosticPath, shown: bool) -> Vec<String> {
    let Some(record) = world
        .get_resource::<DiagnosticsStore>()
        .and_then(|store| store.get(path))
        .map(|diagnostic| DiagnosticRecord::read(diagnostic, 0))
    else {
        return Vec::new();
    };
    let mut lines = alloc::vec![record.path.as_str().to_string()];
    if !record.suffix.is_empty() {
        lines.push(format!("Suffix: {}", record.suffix));
    }
    if shown {
        let number = |value| format_measurement(value, &record.suffix);
        lines.push(format!("Value: {}", number(record.value)));
        lines.push(format!("Smoothed: {}", number(record.smoothed)));
        lines.push(format!("Average: {}", number(record.average)));
        lines.push(format!(
            "Min: {}, max: {}",
            number(record.min),
            number(record.max)
        ));
        let mut history = format!("History: {} measurements", record.history_len);
        if let Some(duration) = record.duration {
            history.push_str(&format!(" over {:.1} s", duration.as_secs_f64()));
        }
        lines.push(history);
    }
    lines.push(format!(
        "Keeps up to {} measurements, and the graph shows the last {GRAPH_SAMPLES} scaled to min and max",
        record.max_history_len
    ));
    if !record.enabled {
        lines.push("Disabled: it takes no new measurements".to_string());
    }
    lines
}

fn set_tooltip(world: &mut World, header: Entity, lines: Vec<String>) {
    let text = lines.join("\n");
    if world
        .get::<Tooltip>(header)
        .is_some_and(|tooltip| tooltip.text == text)
    {
        return;
    }
    world.entity_mut(header).insert((
        Tooltip::new(text).with_show_on_focus(false),
        FeathersTooltipContent::new(move || {
            lines
                .iter()
                .map(|line| tooltip_line(line.clone()))
                .collect::<Vec<_>>()
        }),
    ));
}

fn tooltip_line(text: String) -> impl Scene {
    bsn! {
        Text(text)
        ThemedText
        TextLayout {
            linebreak: LineBreak::WordOrCharacter,
        }
    }
}

fn open_diagnostic_row_menu(
    request: On<ContextMenuRequest>,
    headers: Query<&DiagnosticRowMenu>,
    store: Option<Res<DiagnosticsStore>>,
    menus: Res<OperationContextMenus>,
    operations: Res<Operations>,
    mut commands: Commands,
) {
    let Ok(menu) = headers.get(request.entity) else {
        return;
    };
    let enabled = store
        .as_ref()
        .and_then(|store| store.get(&menu.path))
        .is_none_or(|diagnostic| diagnostic.is_enabled);
    let entries = toggle_labeled(menus.entries(DIAGNOSTIC_CONTEXT), enabled);
    let items = operation_menu_items(&entries, &operations, &diagnostic_args(&menu.path));
    if items.is_empty() {
        return;
    }
    commands.trigger(ShowOperationContextMenu {
        request: request.event().clone(),
        items,
    });
}

fn toggle_labeled(entries: &[OperationMenuEntry], enabled: bool) -> Vec<OperationMenuEntry> {
    entries
        .iter()
        .map(|entry| match entry {
            OperationMenuEntry::Operation {
                id, label: None, ..
            } if id == ToggleDiagnostic::ID => entry.clone().with_label(match enabled {
                true => "Disable",
                false => "Enable",
            }),
            OperationMenuEntry::Submenu { title, entries } => {
                OperationMenuEntry::submenu(title.clone(), toggle_labeled(entries, enabled))
            }
            other => other.clone(),
        })
        .collect()
}

/// Disables the diagnostic of the `path` argument when it is enabled, and enables it when it is
/// disabled. A disabled diagnostic takes no new measurements and keeps the ones it has.
pub struct ToggleDiagnostic;

impl Operation for ToggleDiagnostic {
    const ID: &'static str = "inspector.diagnostic.toggle";
    const LABEL: &'static str = "Enable or Disable Diagnostic";
    const DESCRIPTION: &'static str = "Enables a disabled diagnostic or disables an enabled one";
    const PARAMETERS: &'static [OperationParam] = &[PATH_PARAM];
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(toggle_diagnostic)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(|In(args): In<OperationArgs>, world: &World| {
            diagnostic_arg(world, &args).is_ok()
        })
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(|In(args): In<OperationArgs>, world: &World| {
            diagnostic_arg(world, &args).err().map(Into::into)
        })
    }
}

fn toggle_diagnostic(In(args): In<OperationArgs>, world: &mut World) -> OperationResult {
    let Ok((path, enabled)) = diagnostic_arg(world, &args)
        .map(|diagnostic| (diagnostic.path().clone(), diagnostic.is_enabled))
    else {
        return OperationResult::Canceled;
    };
    set_diagnostic_enabled(world, &path, !enabled);
    if let Some(mut sync) = world.get_resource_mut::<DiagnosticListSync>() {
        sync.set_dirty();
    }
    OperationResult::Finished
}

/// Copies the path of the diagnostic of the `path` argument to the clipboard. Unavailable without
/// a [`Clipboard`].
pub struct CopyDiagnosticPath;

impl Operation for CopyDiagnosticPath {
    const ID: &'static str = "inspector.diagnostic.copy_path";
    const LABEL: &'static str = "Copy Path";
    const DESCRIPTION: &'static str = "Copies the path of a diagnostic";
    const PARAMETERS: &'static [OperationParam] = &[PATH_PARAM];
    const UNDO: OperationUndo = OperationUndo::Skipped;

    fn run() -> impl OperationSystem {
        operation_system(copy_diagnostic_path)
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(|In(args): In<OperationArgs>, world: &World| {
            copy_blocker(world, &args).is_none()
        })
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(|In(args): In<OperationArgs>, world: &World| {
            copy_blocker(world, &args).map(Into::into)
        })
    }
}

fn copy_blocker(world: &World, args: &OperationArgs) -> Option<&'static str> {
    if let Err(reason) = diagnostic_arg(world, args) {
        return Some(reason);
    }
    (!world.contains_resource::<Clipboard>()).then_some("No clipboard")
}

fn copy_diagnostic_path(In(args): In<OperationArgs>, world: &mut World) -> OperationResult {
    if copy_blocker(world, &args).is_some() {
        return OperationResult::Canceled;
    }
    let Ok(path) = diagnostic_arg(world, &args).map(|diagnostic| diagnostic.path().to_string())
    else {
        return OperationResult::Canceled;
    };
    match world.resource_mut::<Clipboard>().set_text(path) {
        Ok(()) => OperationResult::Finished,
        Err(error) => {
            warn!("failed to copy the path of a diagnostic: {error:?}");
            OperationResult::Canceled
        }
    }
}
