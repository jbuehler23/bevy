use super::*;
use crate::details_panel::{
    details_body, DetailsFilter, DetailsFilterInput, EmptyState, InspectorFieldGroupToggle,
};
use bevy_feathers::controls::FeathersDisclosureToggle;
use bevy_math::Vec3;
use bevy_scene::WorldSceneExt;

#[derive(Component, Reflect, Debug, Default)]
#[reflect(Component, Default)]
struct Engine {
    offset: Vec3,
    wheel: Wheel,
    fuel: f32,
}

#[derive(Reflect, Debug, Default)]
struct Wheel {
    radius: f32,
    grip: Grip,
}

#[derive(Reflect, Debug, Default)]
struct Grip {
    dry: f32,
    wet: f32,
}

#[derive(Component, Reflect, Debug, Default)]
#[reflect(Component, Default)]
struct Radio {
    volume: f32,
}

fn engine_app() -> App {
    let mut app = test_app();
    app.add_plugins(bevy_text::TextPlugin);
    app.register_type::<Engine>().register_type::<Radio>();
    inspect(&mut app, (Engine::default(), Radio::default()));
    settle(&mut app);
    app
}

fn filter(app: &mut App, query: &str) {
    app.world_mut().resource_mut::<DetailsFilter>().0 = query.to_string();
    app.update();
}

/// The paths of the rows of a component, or `None` if it is not shown.
fn shown<C: TypePath>(app: &App) -> Option<Vec<String>> {
    let index = app.world().resource::<DetailsIndex>();
    let group = index.groups.get(C::type_path())?;
    let rows = group.layout.iter().map(|row| row.path.clone());
    Some(rows.collect())
}

fn is_expanded<C: TypePath>(app: &App) -> bool {
    let index = app.world().resource::<DetailsIndex>();
    index.groups[C::type_path()].state.is_expanded()
}

fn toggle<C: TypePath>(app: &mut App, expanded: bool) {
    let world = app.world();
    let group = world.resource::<DetailsIndex>().group(C::type_path());
    let toggle = descendant_with::<FeathersDisclosureToggle>(world, group.unwrap()).unwrap();
    trigger_change(app, toggle, expanded);
}

fn block_toggles(app: &mut App) -> Vec<(Entity, bool)> {
    let world = app.world_mut();
    let mut toggles = world.query::<(Entity, &InspectorFieldGroupToggle)>();
    let toggles = toggles.iter(world).map(|(toggle, body)| (toggle, body.0));
    let toggles = toggles.collect::<Vec<_>>();
    let is_open = |body: Entity| world.get::<Node>(body).unwrap().display == Display::Flex;
    let toggles = toggles.into_iter();
    toggles
        .map(|(toggle, body)| (toggle, is_open(body)))
        .collect()
}

#[test]
fn a_filter_leaves_matching_components_and_fields() {
    let mut app = engine_app();
    let all = shown::<Engine>(&app).unwrap();

    filter(&mut app, "engine");
    assert_eq!(shown::<Engine>(&app), Some(all.clone()));
    assert_eq!(shown::<Radio>(&app), None);

    filter(&mut app, "wet");
    let rows = ["wheel", "wheel.grip", "wheel.grip.wet"].map(String::from);
    assert_eq!(shown::<Engine>(&app), Some(rows.into()));
    assert_eq!(shown::<Radio>(&app), None);

    filter(&mut app, "grip");
    let rows = ["wheel", "wheel.grip", "wheel.grip.dry", "wheel.grip.wet"];
    assert_eq!(shown::<Engine>(&app), Some(rows.map(String::from).into()));

    filter(&mut app, "offset");
    let rows = ["offset", "offset.x", "offset.y", "offset.z"];
    assert_eq!(shown::<Engine>(&app), Some(rows.map(String::from).into()));

    filter(&mut app, "  ");
    assert_eq!(shown::<Engine>(&app), Some(all));
    assert!(shown::<Radio>(&app).is_some());
}

#[test]
fn nothing_that_matches_is_said_until_the_filter_is_cleared() {
    let mut app = engine_app();
    filter(&mut app, "zzz");
    let empty = |app: &App| app.world().resource::<DetailsIndex>().empty;
    assert_eq!(empty(&app), Some(EmptyState::NothingMatches));
    settle(&mut app);
    assert_eq!(empty(&app), Some(EmptyState::NothingMatches));
    filter(&mut app, "");
    assert_eq!(empty(&app), None);
    assert!(shown::<Engine>(&app).is_some());
}

#[test]
fn components_open_while_filtering_and_go_back_afterwards() {
    let mut app = engine_app();
    toggle::<Engine>(&mut app, false);
    assert!(!is_expanded::<Engine>(&app));
    let chosen = app.world().resource::<DetailsCollapsed>().chosen.clone();

    filter(&mut app, "fuel");
    assert!(is_expanded::<Engine>(&app));
    toggle::<Engine>(&mut app, false);
    assert!(!is_expanded::<Engine>(&app));
    filter(&mut app, "wheel");
    assert!(is_expanded::<Engine>(&app));
    assert_eq!(app.world().resource::<DetailsCollapsed>().chosen, chosen);

    filter(&mut app, "");
    assert!(!is_expanded::<Engine>(&app));
    assert!(is_expanded::<Radio>(&app));
}

#[test]
fn a_component_with_many_rows_is_collapsed_again_after_filtering() {
    let mut app = test_app();
    app.register_type::<Engine>();
    app.world_mut().resource_mut::<DetailsCollapsed>().row_limit = 3;
    inspect(&mut app, Engine::default());
    settle(&mut app);
    assert!(!is_expanded::<Engine>(&app));
    filter(&mut app, "fuel");
    assert!(is_expanded::<Engine>(&app));
    settle(&mut app);
    filter(&mut app, "");
    assert!(!is_expanded::<Engine>(&app));
}

#[test]
fn closed_blocks_open_while_filtering_and_close_again() {
    let mut app = engine_app();
    let toggles = block_toggles(&mut app);
    assert!(toggles.iter().all(|(_, is_open)| *is_open));
    let count = toggles.len();
    let closed = toggles[0].0;
    trigger_change(&mut app, closed, false);
    let open = |app: &mut App| {
        let toggles = block_toggles(app).into_iter();
        toggles.filter(|(_, is_open)| *is_open).count()
    };
    assert_eq!(open(&mut app), count - 1);

    filter(&mut app, "engine");
    assert_eq!(open(&mut app), count);
    filter(&mut app, "");
    assert_eq!(open(&mut app), count - 1);
}

#[test]
fn typing_into_the_field_filters_the_panel() {
    let mut app = engine_app();
    let world = app.world_mut();
    let bodies = world
        .query_filtered::<Entity, With<InspectorDetailsBody>>()
        .iter(world)
        .collect::<Vec<_>>();
    for body in bodies {
        world.despawn(body);
    }
    world.spawn_scene(details_body()).unwrap();
    settle(&mut app);
    let world = app.world_mut();
    let mut inputs = world.query_filtered::<Entity, With<DetailsFilterInput>>();
    let input = inputs.single(world).unwrap();
    type_text(&mut app, input, "volume");
    settle(&mut app);
    assert_eq!(app.world().resource::<DetailsFilter>().0, "volume");
    assert_eq!(shown::<Engine>(&app), None);
    assert_eq!(shown::<Radio>(&app), Some(vec!["volume".to_string()]));

    filter(&mut app, "");
    settle(&mut app);
    assert_eq!(input_text(&app, input), "");
    assert!(shown::<Engine>(&app).is_some());
}
