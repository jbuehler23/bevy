//! Shows the running game in the panels in place of the scene.

pub mod compare;
mod controls;
pub mod operations;
pub mod origin;
mod same;
mod sent;

#[cfg(test)]
mod tests;

use alloc::sync::Arc;
use bevy::{
    editor::{
        scene_document::{scene_root, SceneNode, SceneProblems, SceneTypes},
        write_handle_drag, DocumentActivated,
    },
    inspector::{
        details_panel::{sync_details_panel, ComponentNote, ComponentNotes, DetailsPanelSync},
        entity_tree::TreeReveal,
        remote::{
            sync_remote_sources, sync_remote_worlds, RemoteApp, RemoteApps, RemoteConnectionState,
            RemoteConnections, RemoteSource, RemoteValues, RemoteWorlds,
        },
        InspectableEntity, InspectorAlsoSelected, InspectorSelection, InspectorSource,
        InspectorSources, WorldKind,
    },
    prelude::*,
    scene::SceneOrigin,
    transform::components::Transform,
};
use std::time::{Duration, Instant};

use super::{link::pause_problem, Play};
use crate::{
    scene::active_scene,
    types::{describe_scene_types, Activity, ProjectTypes},
};
use compare::{compare, Compared};

/// The text above the entities of the game in the entity tree.
const LABEL: &str = "Running Game";
/// How long a comparison is kept while nothing is known to have changed.
const COMPARISON_LIMIT: Duration = Duration::from_millis(500);

pub fn build(app: &mut App) {
    app.init_resource::<GameView>()
        .init_resource::<GameComparison>()
        .init_resource::<RemoteApps>()
        .add_observer(return_from_other_tab)
        .add_systems(Update, keep_program_types.after(describe_scene_types))
        .add_systems(
            PostUpdate,
            (
                follow_view.before(sync_remote_sources),
                compare_selected
                    .run_if(is_comparison_outdated)
                    .after(sync_remote_worlds)
                    .before(sync_details_panel),
            ),
        );
    operations::build(app);
    controls::build(app);
}

/// Whether the panels show the running game, and what was selected before.
#[derive(Resource, Default)]
pub struct GameView {
    source: Option<RemoteSource>,
    /// The entities that are selected again with the scene.
    scene_selection: Vec<Entity>,
    /// The entity of the scene whose counterpart is selected once the game is known to have one.
    wanted: Option<Entity>,
}

impl GameView {
    pub fn is_shown(&self) -> bool {
        self.source.is_some()
    }
}

/// The selected entity of the game next to the one in the scene.
#[derive(Resource, Default)]
pub struct GameComparison(Option<ComparedEntity>);

struct ComparedEntity {
    game: Entity,
    /// The entity of the scene in the active tab, or why there is no certain one.
    scene: Result<Entity, String>,
    /// The type path of each component, and the fields that differ or why it is not compared.
    components: Vec<(String, Result<Compared, String>)>,
}

/// Why the game cannot be shown.
pub fn show_problem(play: &Play) -> Option<&'static str> {
    pause_problem(play).or_else(|| {
        let address = play.link.as_ref().and_then(|link| link.address());
        address.is_none().then_some("The game does not answer")
    })
}

/// Shows the game, and selects the counterpart of the selected entity once it is known.
pub fn show_game(world: &mut World) -> Result<(), String> {
    let play = world.resource::<Play>();
    if let Some(problem) = show_problem(play) {
        return Err(problem.to_owned());
    }
    if world.resource::<GameView>().is_shown() {
        return Ok(());
    }
    let address = play.link.as_ref().and_then(|link| link.address());
    let (port, token) = address.ok_or("The game does not answer")?;
    let app = RemoteApp {
        label: LABEL.to_owned(),
        token: Some(token.to_owned()),
        types: world.resource::<ProjectTypes>().types.clone(),
    };
    write_handle_drag(world);
    let source = RemoteSource::localhost(port);
    world.resource_mut::<RemoteApps>().insert(source, app);
    let scene_selection = scene_selection(world);
    *world.resource_mut::<GameView>() = GameView {
        source: Some(source),
        wanted: scene_selection.last().copied(),
        scene_selection,
    };
    *world.resource_mut::<InspectorSources>() = InspectorSources::remote_main("127.0.0.1", port);
    select(world, InspectorSource::Local, Vec::new());
    Ok(())
}

/// Shows the scene again. With `follows` the counterpart of what is selected in the game gets selected if
/// there is a certain one, and otherwise what was selected in the scene before.
pub fn show_scene(world: &mut World, follows: bool) {
    let counterpart = selected_in_game(world)
        .filter(|_| follows)
        .and_then(|entity| scene_entity(world, entity).ok());
    let view = std::mem::take(&mut *world.resource_mut::<GameView>());
    let Some(source) = view.source else {
        return;
    };
    *world.resource_mut::<InspectorSources>() = InspectorSources::local();
    world.resource_mut::<RemoteApps>().remove(&source);
    *world.resource_mut::<GameComparison>() = GameComparison::default();
    show_notes(world, ComponentNotes::default());
    let mut selected = view.scene_selection;
    let active = active_scene(world);
    selected.retain(|entity| active.is_some() && scene_root(world, *entity) == active);
    if let Some(counterpart) = counterpart
        && selected.last() != Some(&counterpart)
    {
        selected = vec![counterpart];
    }
    select(world, InspectorSource::Local, selected);
}

fn select(world: &mut World, source: InspectorSource, entities: Vec<Entity>) {
    world.resource_mut::<TreeReveal>().0 = entities.last().copied();
    world.resource_scope(|world, mut also: Mut<InspectorAlsoSelected>| {
        let entities = entities.into_iter();
        also.select(
            &mut world.resource_mut::<InspectorSelection>(),
            entities.map(|entity| InspectableEntity::new(entity, source)),
        );
    });
}

/// The selected entities of the scene in the active tab, the primary one last.
fn scene_selection(world: &World) -> Vec<Entity> {
    let selection = world.resource::<InspectorSelection>();
    let active = active_scene(world);
    world
        .resource::<InspectorAlsoSelected>()
        .all(selection)
        .filter(|selected| selected.source == InspectorSource::Local)
        .map(|selected| selected.entity)
        .filter(|entity| active.is_some() && scene_root(world, *entity) == active)
        .collect()
}

/// The selected entity of the game.
pub fn selected_in_game(world: &World) -> Option<Entity> {
    let source = InspectorSource::Remote(world.resource::<GameView>().source?);
    let selected = world.resource::<InspectorSelection>().0.as_ref()?;
    (selected.source == source).then_some(selected.entity)
}

/// The copy of the entities of the game.
fn game(world: &World) -> &World {
    world
        .resource::<RemoteWorlds>()
        .get(WorldKind::Main)
        .world()
}

/// The entity in the active tab that `entity` of the game was spawned from, or why there is no certain one.
fn scene_entity(world: &World, entity: Entity) -> Result<Entity, String> {
    let launch = world.resource::<Play>().launch.as_ref();
    let launch = launch.ok_or("No game is running")?;
    launch.played.scene_entity(world, game(world), entity)
}

/// Shows the scene of a tab that is chosen while the game is shown. The tab that is left gets its selection
/// back, for the next time it is chosen.
fn return_from_other_tab(
    _: On<DocumentActivated>,
    mut view: ResMut<GameView>,
    mut sources: If<ResMut<InspectorSources>>,
    mut selection: If<ResMut<InspectorSelection>>,
    mut also: If<ResMut<InspectorAlsoSelected>>,
    mut apps: ResMut<RemoteApps>,
    mut comparison: ResMut<GameComparison>,
    mut commands: Commands,
) {
    if !view.is_shown() {
        return;
    }
    let view = std::mem::take(&mut *view);
    if let Some(source) = view.source {
        apps.remove(&source);
    }
    **sources = InspectorSources::local();
    *comparison = GameComparison::default();
    let selected = view.scene_selection.into_iter();
    let selected = selected.map(|entity| InspectableEntity::new(entity, InspectorSource::Local));
    also.select(&mut selection, selected);
    commands.queue(|world: &mut World| show_notes(world, ComponentNotes::default()));
}

/// Shows the scene again when the game ends or no longer answers. Something that is selected in the scene
/// while the game is shown is selected in the game instead.
fn follow_view(world: &mut World) {
    let Some(source) = world.resource::<GameView>().source else {
        return;
    };
    let connection = world.resource::<RemoteConnections>().get(WorldKind::Main);
    let failure = match &connection.state {
        RemoteConnectionState::Failed(error) if connection.source() == Some(&source) => {
            Some(error.clone())
        }
        _ => None,
    };
    let play = world.resource::<Play>();
    let problem = show_problem(play).map(str::to_owned).or(failure);
    if let Some(problem) = problem {
        info!("the panels show the scene again: {problem}");
        show_scene(world, false);
        return;
    }
    let selection = world.resource::<InspectorSelection>().0.as_ref();
    match selection.map(|selected| selected.source) {
        Some(InspectorSource::Local) => {
            let selected = scene_selection(world);
            let mut view = world.resource_mut::<GameView>();
            if let Some(primary) = selected.last() {
                view.wanted = Some(*primary);
                view.scene_selection = selected;
            }
        }
        Some(_) => {
            world.resource_mut::<GameView>().wanted = None;
            return;
        }
        None => {}
    }
    let Some(wanted) = world.resource::<GameView>().wanted else {
        return;
    };
    let launch = world.resource::<Play>().launch.as_ref();
    let found = launch.and_then(|launch| launch.played.game_entity(world, game(world), wanted));
    if let Some(found) = found {
        world.resource_mut::<GameView>().wanted = None;
        select(world, InspectorSource::Remote(source), vec![found]);
    }
}

fn is_comparison_outdated(
    view: Res<GameView>,
    values: Option<Res<RemoteValues>>,
    selection: Res<InspectorSelection>,
    types: Option<Res<SceneTypes>>,
    nodes: Query<(), Or<(Changed<SceneNode>, Changed<SceneProblems>)>>,
    mut last: Local<Option<Instant>>,
) -> bool {
    let is_changed = view.is_changed()
        || values.is_some_and(|values| values.is_changed())
        || selection.is_changed()
        || types.is_some_and(|types| types.is_changed())
        || !nodes.is_empty();
    let is_old = last.is_none_or(|last| last.elapsed() > COMPARISON_LIMIT);
    let is_outdated = view.is_shown() && (is_changed || is_old);
    if is_outdated {
        *last = Some(Instant::now());
    }
    is_outdated
}

/// Compares the selected entity of the game with the scene and marks the components that differ.
fn compare_selected(world: &mut World) {
    let compared = compare_entity(world);
    let mut notes = ComponentNotes::default();
    if let Some(compared) = &compared
        && let Some(source) = world.resource::<GameView>().source
    {
        let source = InspectorSource::Remote(source);
        notes.entity = Some(InspectableEntity::new(compared.game, source));
        for (type_path, result) in &compared.components {
            if let Ok(compared) = result
                && let Some(text) = compared.label()
            {
                let note = ComponentNote {
                    text: text.to_owned(),
                    description: compared.describe(),
                    fields: compared.paths(),
                };
                notes.notes.insert(type_path.as_str().into(), note);
            }
        }
    }
    world.resource_mut::<GameComparison>().0 = compared;
    show_notes(world, notes);
}

fn show_notes(world: &mut World, notes: ComponentNotes) {
    if *world.resource::<ComponentNotes>() != notes {
        world.insert_resource(notes);
        world.resource_mut::<DetailsPanelSync>().set_dirty();
    }
}

fn compare_entity(world: &World) -> Option<ComparedEntity> {
    let entity = selected_in_game(world)?;
    let source = world.resource::<GameView>().source?;
    let values = world.resource::<RemoteValues>();
    if values.entity() != Some((source, entity)) {
        return None;
    }
    let scene = scene_entity(world, entity);
    let mut components = Vec::new();
    if let Ok(found) = scene {
        let apps = world.resource::<RemoteApps>();
        let types = apps.get(&source).and_then(|app| app.types.clone());
        let launch = world.resource::<Play>().launch.as_ref()?;
        let played = &launch.played;
        let origin = game(world).get::<SceneOrigin>(entity)?;
        let at_start = played.at_start(world, found, origin, has_program_types(world))?;
        for component in values.components() {
            let result = if component.type_path == Transform::type_path()
                && !played.has_same_parent(world, game(world), entity, found)
            {
                Err("The entity has another parent in the game than in the scene".to_owned())
            } else {
                compare(world, found, component, types.as_deref(), &at_start)
            };
            components.push((component.type_path.clone(), result));
        }
    }
    Some(ComparedEntity {
        game: entity,
        scene,
        components,
    })
}

/// Notes the types of the program that runs, as long as the project is known to have the same ones.
fn keep_program_types(types: Res<ProjectTypes>, mut play: ResMut<Play>) {
    let Some(now) = &types.types else {
        return;
    };
    let Some(launch) = &mut play.bypass_change_detection().launch else {
        return;
    };
    let is_same = match &launch.types {
        Some(known) => types.is_changed() && !Arc::ptr_eq(known, now) && known == now,
        None => {
            let program = launch.program.as_ref();
            types.activity == Activity::Ready
                && program.is_some_and(|program| !program.is_replaced())
        }
    };
    if is_same {
        launch.types = Some(now.clone());
    }
}

/// Whether the types that the editor knows are those of the program that runs.
fn has_program_types(world: &World) -> bool {
    let launch = world.resource::<Play>().launch.as_ref();
    let program = launch.and_then(|launch| launch.types.as_ref());
    let now = world.resource::<ProjectTypes>().types.as_ref();
    program
        .zip(now)
        .is_some_and(|(program, now)| Arc::ptr_eq(program, now))
}
