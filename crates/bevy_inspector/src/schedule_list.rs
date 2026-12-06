//! A panel listing the schedules of the local world and the systems in them, and the plugin that
//! adds it.
//!
//! [`InspectorSchedulesPlugin`] registers [`InspectorPanel::schedules`] under
//! [`InspectorPanels::SCHEDULES`]. It is part of `DefaultPlugins` with the `inspector` cargo
//! feature, after the [`InspectorArchetypesPlugin`](crate::InspectorArchetypesPlugin), so the
//! panel joins the bottom group after the archetype list. An app that does not want it disables
//! the plugin.
//!
//! The panel is a tree with a row per schedule, in the order the app runs them, holding its
//! systems in run order, as read by [`schedule_record`]. A schedule row shows how many systems it
//! lists and how many conflicts they have. Two schedules whose labels print the same are told
//! apart by a number after the second. A system row shows its position in the run order, its
//! name, and dimmed the named sets it is in, the number of its conflicts in the accent color, and
//! when it last ran if that was not within the last few frames, or that it never ran. A system
//! whose run conditions keep it from running shows so. A system row with conflicts expands to a
//! row per conflicting system, with the data they conflict on.
//!
//! The filter box matches system names, set names and schedule labels fuzzily, and a schedule
//! whose label matches lists all its systems. Within a schedule, the systems with the query as a
//! whole word in their name or sets come first. "Hide engine" leaves out the engine's systems,
//! see [`schedules`](crate::schedules), and "Conflicts only" the systems without conflicts.
//! Schedules with no system left are hidden, and so are those that have not run yet, which the
//! count line counts. While the filter or "Conflicts only" narrows the list, the schedules with
//! matches are expanded. Each schedule lists at most [`InspectorScheduleList::max_rows`] systems,
//! and a system the list was asked to show is listed whatever the filter and the limit.
//!
//! The schedules are read by a system in [`Main`] that runs before [`Main::run_main`], where every
//! schedule but `Main` is in [`Schedules`] and the order of the main schedules is known. `Main`
//! holds the schedules the frame runs and is out of [`Schedules`] whenever a system runs, so it
//! is never listed. An app that does not run `Main` gets [`NO_MAIN_NOTE`] instead of a list.
//! While the panel is shown, it asks for a read on the pacing of [`ScheduleListSync`], and the
//! read happens at the start of the next frame. The records are cached, and a schedule's record
//! is only read again after the schedule is built again, which it is whenever systems are added
//! to it or removed, or when it is replaced. Reading a schedule costs as much as it has systems
//! and the sets they are in. Otherwise a read takes the last run of every system, one tick each.
//! Ages are told as of the last read, and after a read only the rows whose text changed are
//! rewritten, so an idle refresh costs as much as the rows shown. A hidden panel reads nothing.
//!
//! The list is read from the local world only. While the inspector reads a remote app, it shows
//! [`LOCAL_ONLY_NOTE`]. Without debug names it names systems after their position and shows
//! [`NAMES_NOTE`].

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::{fmt, hash::Hash, time::Duration};

use bevy_app::{App, Main, Plugin, PostUpdate, Propagate};
use bevy_camera::visibility::VisibilitySystems;
use bevy_ecs::{
    change_detection::{DetectChanges, Ref, Tick},
    component::Component,
    entity::Entity,
    event::EntityEvent,
    hierarchy::{ChildOf, Children},
    observer::On,
    query::{Has, QueryState, With},
    reflect::ReflectComponent,
    resource::Resource,
    schedule::{InternedScheduleLabel, IntoScheduleConfigs, ScheduleBuilt, Schedules, SystemKey},
    system::{Commands, IntoSystem, Query, Res, ResMut},
    template::template,
    world::{Mut, World},
};
use bevy_feathers::{
    constants::size,
    containers::subpane_body,
    controls::{
        FeathersCheckbox, FeathersTextInput, FeathersTextInputContainer, FeathersTreeItem,
        FeathersTreeItemChildren, FeathersTreeItemHeader, FeathersTreeView,
    },
    display::{caption, icon},
    theme::{SurfaceLevel, ThemeContext, ThemeTextColor, ThemedText},
    tokens,
};
use bevy_fuzzy::FuzzyPattern;
use bevy_log::warn;
use bevy_platform::collections::{HashMap, HashSet};
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_scene::{bsn, bsn_list, on, Scene, WorldSceneExt};
use bevy_text::{
    EditableText, EditableTextSystems, Justify, LineBreak, Placeholder, TextEdit, TextEditChange,
    TextFont, TextLayout, TextSpan,
};
use bevy_time::{Real, Time};
use bevy_ui::{
    px, widget::Text, AlignItems, Checked, Display, Expanded, FlexWrap, Node, Overflow, UiRect,
    UiSystems,
};
use bevy_ui_widgets::{
    tree_view_expand_self_update, tree_view_self_update, DockSystems, SelectedTreeItem, TreeItem,
    ValueChange,
};
use bevy_utils::{prelude::ShortName, DebugName};

use crate::{
    details_panel::{TickAge, TickLog},
    entity_tree::{row_label, rows_container, write_label, InspectorRowLabel, FILTER_ICON},
    observer_list::status_text,
    panel_visible,
    resource_list::sync_resource_filter_input,
    schedules::{
        app_order_key, has_run, last_runs, schedule_order, schedule_record, ScheduleRecord,
        SystemRecord,
    },
    shown_in_world, sync_when_shown, InspectorPanel, InspectorPanelAppExt, InspectorPanels,
    InspectorPlugin, InspectorSelection, InspectorSource, InspectorSources, PanelSync,
};

pub mod operations;

/// The default number of system rows a schedule shows. Its row says how many more match.
pub const MAX_SYSTEM_ROWS: usize = 250;

/// The line shown while the inspector reads a remote world.
pub const LOCAL_ONLY_NOTE: &str = "Schedules are listed for the local world only";

/// The line shown without debug names. Systems are then named after their position, and the
/// engine checkbox is hidden.
pub const NAMES_NOTE: &str = "System names and hiding engine systems need the debug cargo feature";

/// The line shown when the app does not run the [`Main`] schedule, where schedules are read.
pub const NO_MAIN_NOTE: &str =
    "Schedules are read in the Main schedule, which this app does not run";

/// The tree view that holds the schedule rows.
#[derive(Component, Debug, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
#[require(ScheduleListFilter)]
pub struct InspectorScheduleList {
    /// The number of system rows each schedule shows.
    pub max_rows: usize,
}

impl Default for InspectorScheduleList {
    fn default() -> Self {
        Self {
            max_rows: MAX_SYSTEM_ROWS,
        }
    }
}

/// A row of the schedule list, and the schedule it displays.
#[derive(Component, Debug, Clone, Copy)]
pub struct InspectorScheduleRow {
    /// The label of the schedule.
    pub schedule: InternedScheduleLabel,
}

/// A row of the schedule list showing a system.
#[derive(Component, Debug, Clone, Copy)]
pub struct InspectorSystemRow {
    /// The label of the schedule the system is in.
    pub schedule: InternedScheduleLabel,
    /// The key of the system in its schedule, which stays the same when the schedule is built
    /// again.
    pub system: SystemKey,
}

/// A row below a system row showing a system it conflicts with.
#[derive(Component, Debug, Clone, Copy)]
pub struct InspectorConflictRow {
    /// The label of the schedule both systems are in.
    pub schedule: InternedScheduleLabel,
    /// The key of the system of the row above.
    pub system: SystemKey,
    /// The key of the system it conflicts with.
    pub other: SystemKey,
}

/// Pacing of the schedule list synchronization pass.
pub type ScheduleListSync = PanelSync<InspectorScheduleList>;

#[derive(Component, Clone, Debug, PartialEq, Eq)]
struct ScheduleListFilter {
    query: String,
    hide_engine: bool,
    conflicts_only: bool,
}

impl Default for ScheduleListFilter {
    fn default() -> Self {
        Self {
            query: String::new(),
            hide_engine: true,
            conflicts_only: false,
        }
    }
}

impl ScheduleListFilter {
    fn narrows(&self) -> bool {
        !self.query.trim().is_empty() || self.conflicts_only
    }
}

#[derive(Component, Clone, Debug, PartialEq, Eq)]
struct ScheduleListPin {
    schedule: InternedScheduleLabel,
    system: SystemKey,
    name: String,
}

#[derive(Component, Default, Clone)]
struct ScheduleListFilterInput;

#[derive(Component, Default, Clone)]
struct ScheduleListEngineToggle;

#[derive(Component, Default, Clone)]
struct ScheduleListConflictsToggle;

#[derive(Component, Default, Clone)]
struct ScheduleListCount;

#[derive(Component, Default, Clone)]
struct ScheduleListNote;

#[derive(Component, Default, Clone)]
struct ScheduleRowLabel;

#[derive(Component, Default, Clone)]
struct RowPosition;

#[derive(Component, Default, Clone)]
struct SystemRowLabel;

#[derive(Component, Default, Clone)]
struct ConflictRowName;

#[derive(Component, Default, Clone)]
struct ConflictRowData;

#[derive(Component, Default, Clone)]
struct MoreRow;

#[derive(Component, Default, Clone)]
struct MoreRowLabel;

#[derive(Component, Clone, Debug, Default, PartialEq, Eq)]
struct ScheduleListCounts {
    systems: usize,
    schedules: usize,
    more: usize,
    filtered: usize,
    engine: usize,
    quiet: usize,
    conflicts: usize,
    not_run: usize,
    unshown: Option<String>,
}

fn plural(count: usize, one: &str, many: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        _ => format!("{count} {many}"),
    }
}

impl fmt::Display for ScheduleListCounts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} in {}",
            plural(self.systems, "system", "systems"),
            plural(self.schedules, "schedule", "schedules")
        )?;
        if self.more > 0 {
            write!(f, ", {} more", self.more)?;
        }
        if self.filtered > 0 {
            write!(f, ", {} filtered", self.filtered)?;
        }
        if self.engine > 0 {
            write!(f, ", {} engine hidden", self.engine)?;
        }
        if self.quiet > 0 {
            write!(f, ", {} without conflicts hidden", self.quiet)?;
        }
        write!(f, ", {}", plural(self.conflicts, "conflict", "conflicts"))?;
        if self.not_run > 0 {
            write!(
                f,
                ", {} not run yet",
                plural(self.not_run, "schedule", "schedules")
            )?;
        }
        if let Some(name) = &self.unshown {
            write!(f, ", {name} is no longer in its schedule")?;
        }
        Ok(())
    }
}

struct CachedSchedule {
    record: ScheduleRecord,
    slot: usize,
    display: String,
    index: HashMap<SystemKey, usize>,
    shape: (bool, usize),
}

enum Ran {
    Untracked,
    Never,
    Recently(String),
    LongAgo(String),
}

#[derive(Resource, Default)]
pub(crate) struct ScheduleCatalog {
    schedules: HashMap<InternedScheduleLabel, CachedSchedule>,
    slots: Vec<InternedScheduleLabel>,
    stale: HashSet<InternedScheduleLabel>,
    order: Vec<InternedScheduleLabel>,
    requested: bool,
    unanswered: u32,
    read_at: Option<(Tick, Duration)>,
    revision: u64,
    reads: u64,
}

impl ScheduleCatalog {
    fn get(&self, label: InternedScheduleLabel) -> Option<&CachedSchedule> {
        self.schedules.get(&label)
    }

    fn refresh(&mut self, world: &World) {
        let Some(schedules) = world.get_resource::<Schedules>() else {
            return;
        };
        let mut present: HashSet<InternedScheduleLabel> = HashSet::default();
        let mut changed = false;
        for (_, schedule) in schedules.iter() {
            let label = schedule.label();
            present.insert(label);
            let shape = (schedule.systems().is_ok(), schedule.systems_len());
            let stale = self.stale.remove(&label);
            if let Some(cached) = self.schedules.get_mut(&label)
                && !stale
                && cached.shape == shape
            {
                for (system, tick) in cached.record.systems.iter_mut().zip(last_runs(schedule)) {
                    system.last_run = tick;
                }
                continue;
            }
            let slot = match self.slots.iter().position(|known| *known == label) {
                Some(slot) => slot,
                None => {
                    self.slots.push(label);
                    self.slots.len() - 1
                }
            };
            let record = schedule_record(world, schedule);
            let index = record
                .systems
                .iter()
                .enumerate()
                .map(|(index, system)| (system.key, index))
                .collect();
            self.schedules.insert(
                label,
                CachedSchedule {
                    display: record.name.clone(),
                    record,
                    slot,
                    index,
                    shape,
                },
            );
            changed = true;
        }
        let before = self.schedules.len();
        self.schedules.retain(|label, _| present.contains(label));
        let order = schedule_order(world);
        if changed || self.schedules.len() != before || self.order != order {
            self.order = order;
            self.name_schedules();
            self.revision += 1;
        }
        let elapsed = world
            .get_resource::<Time<Real>>()
            .map(Time::elapsed)
            .unwrap_or_default();
        self.read_at = Some((world.read_change_tick(), elapsed));
        self.reads += 1;
    }

    fn name_schedules(&mut self) {
        let mut by_name: HashMap<String, Vec<(usize, InternedScheduleLabel)>> = HashMap::default();
        for (label, cached) in &self.schedules {
            by_name
                .entry(cached.record.name.clone())
                .or_default()
                .push((cached.slot, *label));
        }
        for (name, mut labels) in by_name {
            labels.sort_by_key(|(slot, _)| *slot);
            for (number, (_, label)) in labels.into_iter().enumerate() {
                if let Some(cached) = self.schedules.get_mut(&label) {
                    cached.display = match number {
                        0 => name.clone(),
                        number => format!("{name} #{}", number + 1),
                    };
                }
            }
        }
    }

    fn ran(&self, world: &World, last_run: Option<Tick>) -> Ran {
        let (Some(tick), Some((now, elapsed))) = (last_run, self.read_at) else {
            return Ran::Untracked;
        };
        if !has_run(tick, now) {
            return Ran::Never;
        }
        match world
            .get_resource::<TickLog>()
            .and_then(|log| log.age(tick, now, elapsed))
        {
            None => Ran::Untracked,
            Some(TickAge::ThisFrame) => Ran::Recently(TickAge::Frames(1).to_string()),
            Some(TickAge::Frames(frames)) => Ran::Recently(TickAge::Frames(frames + 1).to_string()),
            Some(age) => Ran::LongAgo(age.to_string()),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Expansion {
    schedules: HashSet<InternedScheduleLabel>,
    systems: HashSet<(InternedScheduleLabel, SystemKey)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Applied {
    filter: ScheduleListFilter,
    expansion: Expansion,
    pin: Option<ScheduleListPin>,
    revision: u64,
    local: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct PlannedSchedule {
    label: InternedScheduleLabel,
    matched: Vec<usize>,
    listed: usize,
    more: usize,
    conflicts: usize,
    expanded: bool,
    systems: Vec<PlannedSystem>,
}

#[derive(Clone, Debug, PartialEq)]
struct PlannedSystem {
    index: usize,
    key: SystemKey,
    matched: Vec<usize>,
    expanded: bool,
}

#[derive(Component, Default)]
struct ListedSchedules {
    applied: Option<Applied>,
    plan: Vec<PlannedSchedule>,
    reads: u64,
    note: Option<Option<String>>,
    expanded_before: Option<HashSet<InternedScheduleLabel>>,
}

#[derive(Component, Clone, Debug, PartialEq)]
struct ScheduleRowShown {
    label: InspectorRowLabel,
    listed: usize,
    more: usize,
    conflicts: usize,
}

#[derive(Component, Clone, Debug, PartialEq)]
struct SystemRowShown {
    position: usize,
    label: InspectorRowLabel,
    sets: String,
    conflicts: usize,
    age: Option<String>,
    last_run: Option<String>,
}

impl SystemRowShown {
    fn same_text(&self, other: &Self) -> bool {
        self.label == other.label
            && self.sets == other.sets
            && self.conflicts == other.conflicts
            && self.age == other.age
    }
}

#[derive(Component, Clone, Debug, PartialEq)]
struct ConflictRowShown {
    position: usize,
    name: String,
    data: String,
}

/// Registers the schedule list panel, its synchronization systems, the row context menu and its
/// operations. It adds [`InspectorPlugin`] if needed.
#[derive(Default)]
pub struct InspectorSchedulesPlugin;

impl Plugin for InspectorSchedulesPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(InspectorPlugin)
            .register_inspector_panel(InspectorPanels::SCHEDULES, InspectorPanel::schedules())
            .init_resource::<ScheduleListSync>()
            .init_resource::<ScheduleCatalog>()
            .add_observer(note_schedule_built)
            .add_systems(
                PostUpdate,
                (
                    schedule_list_visible.pipe(sync_when_shown::<InspectorScheduleList>),
                    sync_schedule_list.run_if(schedule_list_visible),
                )
                    .chain()
                    .ambiguous_with_all()
                    .after(DockSystems::Panels)
                    .before(UiSystems::Prepare)
                    .before(UiSystems::Stack)
                    .before(VisibilitySystems::VisibilityPropagate),
            )
            .add_systems(
                PostUpdate,
                sync_schedule_filter_controls
                    .ambiguous_with_all()
                    .after(sync_resource_filter_input)
                    .before(EditableTextSystems)
                    .before(UiSystems::Prepare),
            )
            .add_systems(
                Main,
                read_requested_schedules
                    .run_if(|catalog: Res<ScheduleCatalog>| catalog.requested)
                    .before(Main::run_main)
                    .ambiguous_with_all(),
            );
        operations::build(app);
    }
}

/// Returns `true` if a schedule list is showing.
pub fn schedule_list_visible(
    panels: Query<Entity, With<InspectorScheduleList>>,
    visibilities: Query<&bevy_camera::visibility::Visibility>,
    nodes: Query<&Node>,
    parents: Query<&ChildOf>,
) -> bool {
    panel_visible(panels, visibilities, nodes, parents)
}

/// The filter box, the "Hide engine" and "Conflicts only" controls, the count line, and the
/// scrolling tree of the local world's schedules and their systems.
pub fn schedule_list_body() -> impl Scene {
    bsn! {
        @subpane_body()
        Node {
            min_height: px(0),
        }
        Children [
            @FeathersTextInputContainer
            Node {
                flex_grow: 0.0,
                flex_shrink: 0.0,
                padding: UiRect {
                    left: px(8.0),
                },
            }
            Propagate::<ThemeContext>(ThemeContext(SurfaceLevel::Base))
            Children [
                @icon(FILTER_ICON)
                --
                ScheduleListFilterInput
                @FeathersTextInput
                TextFont {
                    font_size: size::SMALL_FONT,
                }
                template(|_| Ok(Placeholder::new("Filter...")))
                on(schedule_filter_changed)
            ]
            --
            Node {
                flex_grow: 0.0,
                flex_shrink: 0.0,
                align_items: AlignItems::Center,
                flex_wrap: FlexWrap::Wrap,
                column_gap: px(8),
                row_gap: px(2),
                padding: UiRect::axes(px(8), px(2)),
            }
            Children [
                ScheduleListEngineToggle
                @FeathersCheckbox {
                    @caption: bsn! { @caption("Hide engine") }
                }
                Node {
                    flex_shrink: 0.0,
                }
                on(schedule_toggle_changed)
                --
                ScheduleListConflictsToggle
                @FeathersCheckbox {
                    @caption: bsn! { @caption("Conflicts only") }
                }
                Node {
                    flex_shrink: 0.0,
                }
                on(schedule_toggle_changed)
            ]
            --
            ScheduleListCount
            @status_text()
            Node {
                padding: UiRect::axes(px(8), px(2)),
            }
            --
            ScheduleListNote
            @status_text()
            Node {
                display: Display::None,
                padding: UiRect::axes(px(8), px(2)),
            }
            --
            InspectorScheduleList
            @FeathersTreeView
            Node {
                flex_grow: 1.0,
                min_height: px(0),
            }
            on(tree_view_self_update)
            on(tree_view_expand_self_update)
        ]
    }
}

fn note_schedule_built(built: On<ScheduleBuilt>, mut catalog: ResMut<ScheduleCatalog>) {
    catalog.stale.insert(built.label);
}

fn list_beside(
    control: Entity,
    parents: &Query<&ChildOf>,
    children: &Query<&Children>,
    lists: &Query<&mut ScheduleListFilter, With<InspectorScheduleList>>,
) -> Option<Entity> {
    parents.iter_ancestors(control).find_map(|ancestor| {
        children
            .get(ancestor)
            .ok()?
            .iter()
            .copied()
            .find(|child| lists.contains(*child))
    })
}

fn schedule_filter_changed(
    change: On<TextEditChange>,
    inputs: Query<&EditableText, With<ScheduleListFilterInput>>,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
    mut lists: Query<&mut ScheduleListFilter, With<InspectorScheduleList>>,
) {
    let Ok(input) = inputs.get(change.event_target()) else {
        return;
    };
    let Some(list) = list_beside(change.event_target(), &parents, &children, &lists) else {
        return;
    };
    let query = input.value();
    if let Ok(mut filter) = lists.get_mut(list)
        && filter.query != query
    {
        filter.query = query.to_string();
    }
}

fn schedule_toggle_changed(
    change: On<ValueChange<bool>>,
    toggles: Query<(
        Has<ScheduleListEngineToggle>,
        Has<ScheduleListConflictsToggle>,
    )>,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
    mut lists: Query<&mut ScheduleListFilter, With<InspectorScheduleList>>,
) {
    let Ok((engine, conflicts)) = toggles.get(change.source) else {
        return;
    };
    let Some(list) = list_beside(change.source, &parents, &children, &lists) else {
        return;
    };
    let Ok(mut filter) = lists.get_mut(list) else {
        return;
    };
    if engine && filter.hide_engine != change.value {
        filter.hide_engine = change.value;
    }
    if conflicts && filter.conflicts_only != change.value {
        filter.conflicts_only = change.value;
    }
}

fn sync_schedule_filter_controls(
    lists: Query<(Entity, Ref<ScheduleListFilter>)>,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
    mut inputs: Query<&mut EditableText, With<ScheduleListFilterInput>>,
    toggles: Query<(
        Has<Checked>,
        Has<ScheduleListEngineToggle>,
        Has<ScheduleListConflictsToggle>,
    )>,
    mut commands: Commands,
) {
    for (list, filter) in &lists {
        if !filter.is_changed() {
            continue;
        }
        let Ok(body) = parents.get(list).map(ChildOf::parent) else {
            continue;
        };
        for control in children.iter_descendants(body) {
            if let Ok(mut input) = inputs.get_mut(control)
                && input.value() != filter.query
            {
                if filter.query.is_empty() {
                    input.clear();
                } else {
                    input.queue_edit(TextEdit::SelectAll);
                    input.queue_edit(TextEdit::Insert(filter.query.as_str().into()));
                }
            }
            let Ok((checked, engine, conflicts)) = toggles.get(control) else {
                continue;
            };
            let wanted = match (engine, conflicts) {
                (true, _) => filter.hide_engine,
                (_, true) => filter.conflicts_only,
                _ => continue,
            };
            if checked != wanted {
                if wanted {
                    commands.entity(control).insert(Checked);
                } else {
                    commands.entity(control).remove::<Checked>();
                }
            }
        }
    }
}

fn haystack(system: &SystemRecord) -> String {
    let mut text = system.name.clone();
    for set in &system.sets {
        text.push(' ');
        text.push_str(set);
    }
    text
}

struct Candidate {
    index: usize,
    matched: Vec<usize>,
    whole_word: bool,
}

fn plan_rows(
    catalog: &ScheduleCatalog,
    filter: &ScheduleListFilter,
    expansion: &Expansion,
    expand: impl Fn(InternedScheduleLabel) -> bool,
    pin: Option<&ScheduleListPin>,
    max_rows: usize,
) -> (Vec<PlannedSchedule>, ScheduleListCounts) {
    let text = filter.query.trim();
    let pattern = FuzzyPattern::new(text);
    let word =
        (!text.is_empty() && !text.contains(char::is_whitespace)).then(|| text.to_lowercase());
    let mut schedules: Vec<&CachedSchedule> = catalog.schedules.values().collect();
    schedules
        .sort_by_cached_key(|cached| (app_order_key(&catalog.order, &cached.record), cached.slot));
    let pinned = pin.and_then(|pin| {
        let cached = catalog.get(pin.schedule)?;
        Some((pin.schedule, *cached.index.get(&pin.system)?))
    });

    let mut counts = ScheduleListCounts {
        unshown: pin.filter(|_| pinned.is_none()).map(|pin| pin.name.clone()),
        ..Default::default()
    };
    let mut planned = Vec::new();
    for cached in schedules {
        let record = &cached.record;
        if !record.built {
            counts.not_run += 1;
            continue;
        }
        let pinned_index = pinned
            .filter(|(label, _)| *label == record.label)
            .map(|(_, index)| index);
        let schedule_match = match pattern.is_empty() {
            true => None,
            false => pattern.match_str(&record.name),
        };
        let mut candidates = Vec::new();
        for (index, system) in record.systems.iter().enumerate() {
            if filter.hide_engine && system.engine {
                counts.engine += 1;
                continue;
            }
            if filter.conflicts_only && record.conflicts_of(index).next().is_none() {
                counts.quiet += 1;
                continue;
            }
            let mut candidate = Candidate {
                index,
                matched: Vec::new(),
                whole_word: false,
            };
            if !pattern.is_empty() && schedule_match.is_none() {
                let haystack = haystack(system);
                let Some(found) = pattern.match_str(&haystack) else {
                    counts.filtered += 1;
                    continue;
                };
                let name_len = system.name.chars().count();
                candidate.matched = found
                    .indices
                    .into_iter()
                    .filter(|index| *index < name_len)
                    .collect();
                candidate.whole_word = word
                    .as_ref()
                    .is_some_and(|word| haystack.to_lowercase().contains(word));
            }
            candidates.push(candidate);
        }
        if candidates.is_empty() && pinned_index.is_none() {
            continue;
        }
        candidates.sort_by_key(|candidate| !candidate.whole_word);
        let mut shown: HashSet<usize> =
            candidates.iter().map(|candidate| candidate.index).collect();
        let mut rest = candidates.split_off(candidates.len().min(max_rows));
        if let Some(index) = pinned_index
            && !candidates.iter().any(|candidate| candidate.index == index)
        {
            let candidate = match rest.iter().position(|candidate| candidate.index == index) {
                Some(position) => rest.remove(position),
                None => Candidate {
                    index,
                    matched: Vec::new(),
                    whole_word: false,
                },
            };
            shown.insert(index);
            candidates.push(candidate);
        }
        let conflicts = record
            .conflicts
            .iter()
            .filter(|conflict| shown.contains(&conflict.first) || shown.contains(&conflict.second))
            .count();
        let listed = candidates.len();
        let more = rest.len();
        counts.schedules += 1;
        counts.systems += listed;
        counts.more += more;
        counts.conflicts += conflicts;
        let expanded = expand(record.label)
            || expansion.schedules.contains(&record.label)
            || pinned_index.is_some();
        let systems = match expanded {
            false => Vec::new(),
            true => candidates
                .into_iter()
                .map(|candidate| {
                    let key = record.systems[candidate.index].key;
                    PlannedSystem {
                        expanded: expansion.systems.contains(&(record.label, key)),
                        index: candidate.index,
                        key,
                        matched: candidate.matched,
                    }
                })
                .collect(),
        };
        planned.push(PlannedSchedule {
            label: record.label,
            matched: schedule_match
                .map(|found| found.indices)
                .unwrap_or_default(),
            listed,
            more,
            conflicts,
            expanded,
            systems,
        });
    }
    (planned, counts)
}

fn sync_schedule_list(
    world: &mut World,
    lists: &mut QueryState<(Entity, &InspectorScheduleList, &ScheduleListFilter)>,
) {
    let due = ScheduleListSync::tick(world);
    let shown: Vec<(Entity, usize, ScheduleListFilter)> = lists
        .iter(world)
        .filter(|(list, ..)| shown_in_world(world, *list))
        .map(|(list, settings, filter)| (list, settings.max_rows, filter.clone()))
        .collect();
    if shown.is_empty() {
        return;
    }
    let local = world
        .resource::<InspectorSources>()
        .sources
        .contains(&InspectorSource::Local);
    let remote = !local
        || world
            .resource::<InspectorSelection>()
            .0
            .as_ref()
            .is_some_and(|selection| selection.source != InspectorSource::Local);
    if due && local {
        let mut catalog = world.resource_mut::<ScheduleCatalog>();
        if catalog.requested {
            catalog.unanswered = catalog.unanswered.saturating_add(1);
        } else {
            catalog.requested = true;
        }
    }
    let (revision, reads, unanswered) = {
        let catalog = world.resource::<ScheduleCatalog>();
        (catalog.revision, catalog.reads, catalog.unanswered)
    };
    let note = note_text(remote, DebugName::ENABLED, local && unanswered >= 2);

    for (list, max_rows, filter) in shown {
        let mut expansion = expanded_rows(world, list);
        let mut listed = world
            .entity_mut(list)
            .take::<ListedSchedules>()
            .unwrap_or_default();
        let previous = listed
            .applied
            .as_ref()
            .map(|applied| applied.filter.clone());
        let mut expand_all = false;
        if previous.as_ref() != Some(&filter) {
            if previous.is_some() {
                world.entity_mut(list).remove::<ScheduleListPin>();
            }
            let was = previous.as_ref().is_some_and(ScheduleListFilter::narrows);
            if filter.narrows() {
                if !was {
                    listed.expanded_before = Some(expansion.schedules.clone());
                }
                expand_all = true;
            } else if was && let Some(before) = listed.expanded_before.take() {
                expansion
                    .systems
                    .retain(|(label, _)| before.contains(label));
                expansion.schedules = before;
                restore_expansion(world, list, &expansion.schedules);
            }
        }
        let current = Applied {
            filter: filter.clone(),
            expansion,
            pin: world.get::<ScheduleListPin>(list).cloned(),
            revision,
            local,
        };
        let replan = expand_all || listed.applied.as_ref() != Some(&current);
        if replan {
            let planned_before: HashSet<InternedScheduleLabel> =
                listed.plan.iter().map(|planned| planned.label).collect();
            let narrows = filter.narrows();
            let expand = |label| expand_all || (narrows && !planned_before.contains(&label));
            let (plan, counts) = match local {
                true => plan_rows(
                    world.resource::<ScheduleCatalog>(),
                    &filter,
                    &current.expansion,
                    expand,
                    current.pin.as_ref(),
                    max_rows,
                ),
                false => (Vec::new(), ScheduleListCounts::default()),
            };
            listed.plan = plan;
            show_counts(world, list, &counts);
            world.entity_mut(list).insert(counts);
        }
        if listed.note.as_ref() != Some(&note) {
            show_note(world, list, note.as_deref());
            listed.note = Some(note.clone());
        }
        let mut applied = current;
        if replan || listed.reads != reads {
            listed.reads = reads;
            world.resource_scope(|world, catalog: Mut<ScheduleCatalog>| {
                write_rows(world, list, &catalog, &listed.plan);
            });
            applied.expansion = expanded_rows(world, list);
        }
        listed.applied = Some(applied);
        world.entity_mut(list).insert(listed);
    }
}

fn read_requested_schedules(world: &mut World) {
    world.resource_scope(|world, mut catalog: Mut<ScheduleCatalog>| {
        catalog.requested = false;
        catalog.unanswered = 0;
        catalog.refresh(world);
    });
}

fn note_text(remote: bool, names: bool, no_main: bool) -> Option<String> {
    let lines: Vec<&str> = [
        (remote, LOCAL_ONLY_NOTE),
        (no_main, NO_MAIN_NOTE),
        (!names, NAMES_NOTE),
    ]
    .into_iter()
    .filter_map(|(shown, line)| shown.then_some(line))
    .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn expanded_rows(world: &World, list: Entity) -> Expansion {
    let mut expansion = Expansion::default();
    for schedule_row in children_with::<InspectorScheduleRow>(world, rows_container(world, list)) {
        if world.get::<Expanded>(schedule_row).is_none() {
            continue;
        }
        let label = world
            .get::<InspectorScheduleRow>(schedule_row)
            .unwrap()
            .schedule;
        expansion.schedules.insert(label);
        let Some(container) = child_with::<FeathersTreeItemChildren>(world, schedule_row) else {
            continue;
        };
        for system_row in children_with::<InspectorSystemRow>(world, container) {
            if world.get::<Expanded>(system_row).is_some() {
                let row = world.get::<InspectorSystemRow>(system_row).unwrap();
                expansion.systems.insert((label, row.system));
            }
        }
    }
    expansion
}

fn restore_expansion(world: &mut World, list: Entity, expanded: &HashSet<InternedScheduleLabel>) {
    let rows: Vec<Entity> =
        children_with::<InspectorScheduleRow>(world, rows_container(world, list)).collect();
    for row in rows {
        let label = world.get::<InspectorScheduleRow>(row).unwrap().schedule;
        let mut row = world.entity_mut(row);
        match (expanded.contains(&label), row.contains::<Expanded>()) {
            (true, false) => {
                row.insert(Expanded);
            }
            (false, true) => {
                row.remove::<Expanded>();
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum SystemSlot {
    System(SystemKey),
    More,
}

fn write_rows(
    world: &mut World,
    list: Entity,
    catalog: &ScheduleCatalog,
    plan: &[PlannedSchedule],
) {
    let container = rows_container(world, list);
    let labels: Vec<InternedScheduleLabel> = plan.iter().map(|planned| planned.label).collect();
    let rows = sync_children(
        world,
        container,
        &labels,
        |world, row| Some(world.get::<InspectorScheduleRow>(row)?.schedule),
        |world, label| {
            let row = spawn_row(world, schedule_row())?;
            world
                .entity_mut(row)
                .insert(InspectorScheduleRow { schedule: label });
            Some(row)
        },
    );
    for (planned, row) in plan.iter().zip(rows) {
        let Some(cached) = catalog.get(planned.label) else {
            continue;
        };
        if planned.expanded && world.get::<Expanded>(row).is_none() {
            world.entity_mut(row).insert(Expanded);
        }
        let shown = ScheduleRowShown {
            label: InspectorRowLabel {
                text: cached.display.clone(),
                matched: planned.matched.clone(),
            },
            listed: planned.listed,
            more: planned.more,
            conflicts: planned.conflicts,
        };
        if world.get::<ScheduleRowShown>(row) != Some(&shown) {
            write_schedule_label(world, row, &shown);
            world.entity_mut(row).insert(shown);
        }
        let Some(children) = child_with::<FeathersTreeItemChildren>(world, row) else {
            continue;
        };
        let mut slots: Vec<SystemSlot> = planned
            .systems
            .iter()
            .map(|system| SystemSlot::System(system.key))
            .collect();
        if planned.more > 0 && !planned.systems.is_empty() {
            slots.push(SystemSlot::More);
        }
        let system_rows = sync_children(
            world,
            children,
            &slots,
            |world, row| match world.get::<InspectorSystemRow>(row) {
                Some(system) => Some(SystemSlot::System(system.system)),
                None => world.get::<MoreRow>(row).map(|_| SystemSlot::More),
            },
            |world, slot| match slot {
                SystemSlot::System(system) => {
                    let row = spawn_row(world, system_row())?;
                    world.entity_mut(row).insert(InspectorSystemRow {
                        schedule: planned.label,
                        system,
                    });
                    Some(row)
                }
                SystemSlot::More => {
                    let row = spawn_row(world, more_row())?;
                    world.entity_mut(row).insert(MoreRow);
                    Some(row)
                }
            },
        );
        for (slot, row) in slots.iter().zip(system_rows) {
            match slot {
                SystemSlot::More => {
                    set_text::<MoreRowLabel>(world, row, format!("{} more", planned.more));
                }
                SystemSlot::System(key) => {
                    let Some(system) = planned.systems.iter().find(|s| s.key == *key) else {
                        continue;
                    };
                    write_system_row(world, row, catalog, cached, system);
                }
            }
        }
    }
    let gone = world
        .get::<SelectedTreeItem>(list)
        .and_then(|selected| selected.0)
        .is_some_and(|row| world.get_entity(row).is_err());
    if gone && let Some(mut selected) = world.get_mut::<SelectedTreeItem>(list) {
        selected.0 = None;
    }
}

fn write_system_row(
    world: &mut World,
    row: Entity,
    catalog: &ScheduleCatalog,
    cached: &CachedSchedule,
    planned: &PlannedSystem,
) {
    let record = &cached.record;
    let index = planned.index;
    let Some(system) = record.systems.get(index) else {
        return;
    };
    let conflicts: Vec<(usize, &[String])> = record
        .conflicts_of(index)
        .filter_map(|conflict| Some((conflict.other(index)?, conflict.data.as_slice())))
        .collect();
    let (age, last_run) = match catalog.ran(world, system.last_run) {
        Ran::Untracked => (None, None),
        Ran::Never => (Some("never ran".to_string()), Some("never".to_string())),
        Ran::Recently(age) => (None, Some(age)),
        Ran::LongAgo(age) => (Some(format!("ran {age}")), Some(age)),
    };
    let shown = SystemRowShown {
        position: index + 1,
        label: InspectorRowLabel {
            text: system.name.clone(),
            matched: planned.matched.clone(),
        },
        sets: system.sets.join(", "),
        conflicts: conflicts.len(),
        age,
        last_run,
    };
    let old = world.get::<SystemRowShown>(row).cloned();
    if old.as_ref() != Some(&shown) {
        if old
            .as_ref()
            .is_none_or(|old| old.position != shown.position)
        {
            set_text::<RowPosition>(world, row, shown.position.to_string());
        }
        if old.as_ref().is_none_or(|old| !old.same_text(&shown))
            && let Some(label) = descendant_with::<SystemRowLabel>(world, row)
        {
            write_system_label(world, label, &shown);
        }
        if let Some(mut item) = world.get_mut::<TreeItem>(row)
            && item.expandable != !conflicts.is_empty()
        {
            item.expandable = !conflicts.is_empty();
        }
        world.entity_mut(row).insert(shown);
    }
    let Some(children) = child_with::<FeathersTreeItemChildren>(world, row) else {
        return;
    };
    let mut others: Vec<usize> = match planned.expanded {
        true => conflicts.iter().map(|(other, _)| *other).collect(),
        false => Vec::new(),
    };
    others.sort_unstable();
    let keys: Vec<SystemKey> = others
        .iter()
        .map(|other| record.systems[*other].key)
        .collect();
    let conflict_rows = sync_children(
        world,
        children,
        &keys,
        |world, row| Some(world.get::<InspectorConflictRow>(row)?.other),
        |world, other| {
            let row = spawn_row(world, conflict_row())?;
            world.entity_mut(row).insert(InspectorConflictRow {
                schedule: record.label,
                system: system.key,
                other,
            });
            Some(row)
        },
    );
    for (other, conflict_row) in others.iter().zip(conflict_rows) {
        let Some(other_system) = record.systems.get(*other) else {
            continue;
        };
        let data = conflicts
            .iter()
            .find(|(candidate, _)| candidate == other)
            .map_or(&[][..], |(_, data)| *data);
        let shown = ConflictRowShown {
            position: other + 1,
            name: other_system.name.clone(),
            data: data_text(data),
        };
        if world.get::<ConflictRowShown>(conflict_row) == Some(&shown) {
            continue;
        }
        set_text::<RowPosition>(world, conflict_row, shown.position.to_string());
        set_text::<ConflictRowName>(world, conflict_row, shown.name.clone());
        set_text::<ConflictRowData>(world, conflict_row, shown.data.clone());
        world.entity_mut(conflict_row).insert(shown);
    }
}

fn data_text(data: &[String]) -> String {
    match data {
        [] => "on the whole world".to_string(),
        data => {
            let names: Vec<String> = data
                .iter()
                .map(|path| ShortName(path).to_string())
                .collect();
            format!("on {}", names.join(", "))
        }
    }
}

fn span(text: String, color: bevy_feathers::theme::ThemeToken) -> impl bevy_ecs::bundle::Bundle {
    (TextSpan::new(text), ThemedText, ThemeTextColor(color))
}

fn write_schedule_label(world: &mut World, row: Entity, shown: &ScheduleRowShown) {
    let Some(label) = descendant_with::<ScheduleRowLabel>(world, row) else {
        return;
    };
    write_label(world, label, shown.label.clone());
    let mut detail = format!("   {}", plural(shown.listed, "system", "systems"));
    if shown.more > 0 {
        detail.push_str(&format!(", {} more", shown.more));
    }
    if shown.conflicts > 0 {
        detail.push_str(", ");
    }
    let mut entity = world.entity_mut(label);
    entity.with_child(span(detail, tokens::LISTROW_TEXT_DISABLED));
    if shown.conflicts > 0 {
        entity.with_child(span(
            plural(shown.conflicts, "conflict", "conflicts"),
            tokens::TEXT_ACCENT,
        ));
    }
}

fn write_system_label(world: &mut World, label: Entity, shown: &SystemRowShown) {
    write_label(world, label, shown.label.clone());
    let mut entity = world.entity_mut(label);
    if !shown.sets.is_empty() {
        entity.with_child(span(
            format!("   in {}", shown.sets),
            tokens::LISTROW_TEXT_DISABLED,
        ));
    }
    if shown.conflicts > 0 {
        entity.with_child(span(
            format!("   {}", plural(shown.conflicts, "conflict", "conflicts")),
            tokens::TEXT_ACCENT,
        ));
    }
    if let Some(age) = &shown.age {
        entity.with_child(span(format!("   {age}"), tokens::LISTROW_TEXT_DISABLED));
    }
}

fn sync_children<K: Copy + Eq + Hash>(
    world: &mut World,
    container: Entity,
    keys: &[K],
    key_of: impl Fn(&World, Entity) -> Option<K>,
    mut spawn: impl FnMut(&mut World, K) -> Option<Entity>,
) -> Vec<Entity> {
    let wanted: HashSet<K> = keys.iter().copied().collect();
    let mut existing: HashMap<K, Entity> = HashMap::default();
    let children: Vec<Entity> = world
        .get::<Children>(container)
        .map(|children| children.to_vec())
        .unwrap_or_default();
    for child in children {
        let Some(key) = key_of(world, child) else {
            continue;
        };
        if wanted.contains(&key) && !existing.contains_key(&key) {
            existing.insert(key, child);
        } else if let Ok(child) = world.get_entity_mut(child) {
            child.despawn();
        }
    }
    let mut rows = Vec::with_capacity(keys.len());
    for key in keys {
        let row = match existing.get(key) {
            Some(row) => *row,
            None => {
                let Some(row) = spawn(world, *key) else {
                    continue;
                };
                world.entity_mut(row).insert(ChildOf(container));
                row
            }
        };
        rows.push(row);
    }
    let positions: HashMap<Entity, usize> = rows
        .iter()
        .enumerate()
        .map(|(position, row)| (*row, position))
        .collect();
    if let Some(mut children) = world.get_mut::<Children>(container)
        && children.iter().zip(&rows).any(|(child, row)| child != row)
    {
        children.sort_by_key(|row| positions.get(row).copied().unwrap_or(usize::MAX));
    }
    rows
}

fn spawn_row(world: &mut World, scene: impl Scene) -> Option<Entity> {
    match world.spawn_scene(scene) {
        Ok(row) => {
            let row = row.id();
            if let Some(header) = child_with::<FeathersTreeItemHeader>(world, row)
                && let Some(mut node) = world.get_mut::<Node>(header)
            {
                node.align_items = AlignItems::FlexStart;
            }
            Some(row)
        }
        Err(error) => {
            warn!("failed to spawn an inspector schedule row: {error}");
            None
        }
    }
}

fn set_text<C: Component>(world: &mut World, root: Entity, text: String) {
    if let Some(entity) = descendant_with::<C>(world, root)
        && let Some(mut label) = world.get_mut::<Text>(entity)
        && label.0 != text
    {
        label.0 = text;
    }
}

fn show_counts(world: &mut World, list: Entity, counts: &ScheduleListCounts) {
    if world.get::<ScheduleListCounts>(list) == Some(counts) {
        return;
    }
    let Some(body) = world.get::<ChildOf>(list).map(ChildOf::parent) else {
        return;
    };
    set_text::<ScheduleListCount>(world, body, counts.to_string());
}

fn show_note(world: &mut World, list: Entity, text: Option<&str>) {
    let Some(body) = world.get::<ChildOf>(list).map(ChildOf::parent) else {
        return;
    };
    if let Some(toggle) = descendant_with::<ScheduleListEngineToggle>(world, body)
        && let Some(mut node) = world.get_mut::<Node>(toggle)
    {
        let display = match DebugName::ENABLED {
            true => Display::Flex,
            false => Display::None,
        };
        if node.display != display {
            node.display = display;
        }
    }
    let Some(note) = descendant_with::<ScheduleListNote>(world, body) else {
        return;
    };
    let display = match text {
        Some(_) => Display::Flex,
        None => Display::None,
    };
    if let Some(mut node) = world.get_mut::<Node>(note)
        && node.display != display
    {
        node.display = display;
    }
    if let Some(text) = text
        && let Some(mut caption) = world.get_mut::<Text>(note)
        && caption.0 != text
    {
        caption.0 = text.to_string();
    }
}

fn child_with<C: Component>(world: &World, entity: Entity) -> Option<Entity> {
    world
        .get::<Children>(entity)?
        .iter()
        .copied()
        .find(|child| world.get::<C>(*child).is_some())
}

fn children_with<C: Component>(world: &World, entity: Entity) -> impl Iterator<Item = Entity> + '_ {
    world
        .get::<Children>(entity)
        .into_iter()
        .flat_map(|children| children.iter().copied())
        .filter(|child| world.get::<C>(*child).is_some())
}

fn descendant_with<C: Component>(world: &World, root: Entity) -> Option<Entity> {
    let mut stack = alloc::vec![root];
    while let Some(entity) = stack.pop() {
        if world.get::<C>(entity).is_some() {
            return Some(entity);
        }
        if let Some(children) = world.get::<Children>(entity) {
            stack.extend(children.iter().rev().copied());
        }
    }
    None
}

fn wrapping_label() -> impl Scene {
    bsn! {
        @row_label(String::new())
        Node {
            flex_grow: 1.0,
            flex_basis: px(0),
            min_width: px(0),
        }
        TextLayout {
            linebreak: LineBreak::WordOrCharacter,
        }
    }
}

fn position_caption() -> impl Scene {
    bsn! {
        RowPosition
        @caption(String::new())
        ThemeTextColor(tokens::LISTROW_TEXT_DISABLED)
        Node {
            min_width: px(28),
            flex_shrink: 0.0,
        }
        TextLayout {
            justify: Justify::Right,
            linebreak: LineBreak::NoWrap,
        }
    }
}

fn schedule_row() -> impl Scene {
    bsn! {
        @FeathersTreeItem {
            @expandable: true,
            @label: bsn_list! {
                ScheduleRowLabel
                @wrapping_label()
                ThemeTextColor(tokens::LISTROW_TEXT)
            },
        }
    }
}

fn system_row() -> impl Scene {
    bsn! {
        @FeathersTreeItem {
            @label: bsn_list! {
                @position_caption()
                --
                SystemRowLabel
                @wrapping_label()
                ThemeTextColor(tokens::LISTROW_TEXT)
                Node {
                    margin: UiRect::left(px(4)),
                }
            },
        }
    }
}

fn conflict_row() -> impl Scene {
    bsn! {
        @FeathersTreeItem {
            @label: bsn_list! {
                @position_caption()
                --
                ConflictRowName
                @caption(String::new())
                ThemeTextColor(tokens::LISTROW_TEXT)
                Node {
                    margin: UiRect::left(px(4)),
                    flex_shrink: 0.0,
                }
                TextLayout {
                    linebreak: LineBreak::NoWrap,
                }
                --
                ConflictRowData
                @caption(String::new())
                ThemeTextColor(tokens::LISTROW_TEXT_DISABLED)
                Node {
                    flex_grow: 1.0,
                    flex_basis: px(0),
                    min_width: px(0),
                    overflow: Overflow::clip(),
                }
                TextLayout {
                    linebreak: LineBreak::WordOrCharacter,
                }
            },
        }
    }
}

fn more_row() -> impl Scene {
    bsn! {
        @FeathersTreeItem {
            @label: bsn_list! {
                MoreRowLabel
                @caption(String::new())
                ThemeTextColor(tokens::LISTROW_TEXT_DISABLED)
                Node {
                    margin: UiRect::left(px(32)),
                }
            },
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
