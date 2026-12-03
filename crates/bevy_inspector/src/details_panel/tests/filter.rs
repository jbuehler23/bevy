use super::*;
use crate::details_panel::rows::spawn_child_scene;
use crate::details_panel::{
    details_body,
    entity_section::SECTION_KEY,
    filter::{take_filter_change, DetailsFilter, DetailsFilterInput},
    sync_details_panel,
};
use crate::entity_tree::InspectorRowLabel;
use bevy_app::PostUpdate;
use bevy_camera::visibility::Visibility;
use bevy_ecs::schedule::IntoScheduleConfigs;
use bevy_editor_actions::EditorActionsWorldExt;
use bevy_input::keyboard::{Key, KeyCode};
use bevy_input_focus::{
    tab_navigation::{handle_tab_navigation, TabGroup},
    FocusCause, InputDispatchPlugin, InputFocusVisible,
};
use bevy_ui::widget::Text;
use bevy_window::{PrimaryWindow, Window};

fn filter_app() -> App {
    let mut app = test_app();
    app.register_type::<Changing>()
        .register_type::<Items>()
        .register_type::<Stage>();
    app
}

fn set_filter(app: &mut App, query: &str) {
    app.world_mut().resource_mut::<DetailsFilter>().0 = query.into();
    app.update();
}

fn group(app: &App, key: &str) -> Entity {
    app.world()
        .resource::<DetailsIndex>()
        .group(key)
        .unwrap_or_else(|| panic!("no card for {key}"))
}

fn visible(app: &App, key: &str) -> bool {
    app.world().get::<Node>(group(app, key)).unwrap().display != Display::None
}

fn title_label(app: &App, key: &str) -> Option<InspectorRowLabel> {
    let world = app.world();
    let title =
        descendant_with::<super::super::sync::InspectorDetailsName>(world, group(app, key))?;
    world.get::<InspectorRowLabel>(title).cloned()
}

fn status(app: &mut App) -> Option<String> {
    let mut lines = app
        .world_mut()
        .query_filtered::<(&Text, &Node), With<super::super::filter::DetailsFilterStatus>>();
    let (text, node) = lines.iter(app.world()).next()?;
    (node.display != Display::None).then(|| text.0.clone())
}

fn spawn_panel(app: &mut App) -> Entity {
    let root = app.world_mut().spawn((InspectorUi, TabGroup::new(0))).id();
    let panel = spawn_child_scene(app.world_mut(), root, details_body()).unwrap();
    app.update();
    panel
}

fn panel_app() -> App {
    let mut app = filter_app();
    spawn_panel(&mut app);
    app
}

fn filtered_app() -> (App, Entity) {
    let mut app = panel_app();
    let entity = app
        .world_mut()
        .spawn((Changing::default(), Items::default(), Stage::A(1.0)))
        .id();
    select(
        &mut app,
        Some(InspectableEntity::new(entity, InspectorSource::Local)),
    );
    (app, entity)
}

fn within(app: &App, entity: Entity, ancestor: Entity) -> bool {
    core::iter::successors(Some(entity), |entity| {
        app.world().get::<ChildOf>(*entity).map(ChildOf::parent)
    })
    .any(|entity| entity == ancestor)
}

fn filter_input(app: &mut App) -> Entity {
    app.world_mut()
        .query_filtered::<Entity, With<DetailsFilterInput>>()
        .single(app.world())
        .unwrap()
}

const CHANGING: &str = "bevy_inspector::details_panel::tests::Changing";
const ITEMS: &str = "bevy_inspector::details_panel::tests::Items";
const STAGE: &str = "bevy_inspector::details_panel::tests::Stage";

#[test]
fn typing_narrows_the_cards_and_clearing_restores_them() {
    let (mut app, _) = filtered_app();
    assert_eq!(status(&mut app), None);

    set_filter(&mut app, "stage");
    assert!(visible(&app, STAGE));
    assert!(!visible(&app, CHANGING));
    assert!(!visible(&app, ITEMS));
    assert!(!visible(&app, SECTION_KEY));
    assert_eq!(
        title_label(&app, STAGE).map(|label| label.matched),
        Some(vec![0, 1, 2, 3, 4])
    );
    assert_eq!(status(&mut app).as_deref(), Some("1 of 3 components"));

    set_filter(&mut app, "");
    for key in [CHANGING, ITEMS, STAGE, SECTION_KEY] {
        assert!(visible(&app, key), "{key} stays hidden");
    }
    assert_eq!(
        title_label(&app, STAGE).map(|label| label.matched),
        Some(Vec::new())
    );
    assert_eq!(status(&mut app), None);
}

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default, @DisplayName("Health Bar"))]
struct Vitality {
    amount: f32,
}

const VITALITY: &str = "bevy_inspector::details_panel::tests::filter::Vitality";

#[test]
fn a_crate_name_matches_no_card_and_a_type_name_finds_a_renamed_one() {
    let (mut app, entity) = filtered_app();
    app.register_type::<Vitality>();
    app.world_mut()
        .entity_mut(entity)
        .insert(Vitality::default());
    refresh(&mut app);

    for query in ["bevy", "inspector", "tests", "details_panel"] {
        set_filter(&mut app, query);
        for key in [CHANGING, ITEMS, STAGE, VITALITY, SECTION_KEY] {
            assert!(!visible(&app, key), "{query:?} shows {key}");
        }
    }

    set_filter(&mut app, "vitality");
    assert!(visible(&app, VITALITY));
    assert_eq!(title_label(&app, VITALITY).map(|label| label.matched), None);
    set_filter(&mut app, "health");
    assert!(visible(&app, VITALITY));
    assert!(!visible(&app, STAGE));
}

#[test]
fn the_entity_card_shows_while_its_title_matches() {
    let (mut app, _) = filtered_app();
    set_filter(&mut app, "entity");
    assert!(visible(&app, SECTION_KEY));
    assert!(!visible(&app, STAGE));
    assert_eq!(status(&mut app), None);
    set_filter(&mut app, "stage");
    assert!(!visible(&app, SECTION_KEY));
}

#[test]
fn a_filter_matching_nothing_says_so() {
    let (mut app, _) = filtered_app();
    set_filter(&mut app, "qqqq");
    for key in [CHANGING, ITEMS, STAGE, SECTION_KEY] {
        assert!(!visible(&app, key));
    }
    assert_eq!(status(&mut app).as_deref(), Some("No component matches"));
}

#[test]
fn filtering_keeps_every_card_and_its_expansion() {
    let (mut app, _) = filtered_app();
    app.world_mut()
        .resource_mut::<DetailsCollapsed>()
        .set_collapsed(&ComponentKey::from(ITEMS), true);
    refresh(&mut app);
    let cards: Vec<Entity> = [CHANGING, ITEMS, STAGE, SECTION_KEY]
        .into_iter()
        .map(|key| group(&app, key))
        .collect();
    let fields = app.world().resource::<DetailsIndex>().fields.len();

    set_filter(&mut app, "stage");
    refresh(&mut app);
    set_filter(&mut app, "");

    let after: Vec<Entity> = [CHANGING, ITEMS, STAGE, SECTION_KEY]
        .into_iter()
        .map(|key| group(&app, key))
        .collect();
    assert_eq!(after, cards);
    assert!(cards
        .iter()
        .all(|card| app.world().get_entity(*card).is_ok()));
    assert_eq!(app.world().resource::<DetailsIndex>().fields.len(), fields);
    let index = app.world().resource::<DetailsIndex>();
    assert!(!index.groups[ITEMS].expanded);
    assert!(index.groups[CHANGING].expanded);
    assert!(app
        .world()
        .resource::<DetailsCollapsed>()
        .is_collapsed(&ComponentKey::from(ITEMS)));
}

#[test]
fn the_filter_carries_over_to_a_new_selection() {
    let (mut app, _) = filtered_app();
    set_filter(&mut app, "items");
    let next = app
        .world_mut()
        .spawn((Items::default(), Stage::B(2.0)))
        .id();
    select(
        &mut app,
        Some(InspectableEntity::new(next, InspectorSource::Local)),
    );
    assert_eq!(app.world().resource::<DetailsFilter>().0, "items");
    assert!(visible(&app, ITEMS));
    assert!(!visible(&app, STAGE));
    assert_eq!(status(&mut app).as_deref(), Some("1 of 2 components"));
}

#[test]
fn an_idle_refresh_rewrites_no_filtered_card() {
    let (mut app, _) = filtered_app();
    set_filter(&mut app, "stage");
    settle(&mut app);

    let written = |app: &App| {
        [CHANGING, ITEMS, STAGE, SECTION_KEY]
            .into_iter()
            .map(|key| {
                let card = group(app, key);
                let world = app.world();
                let title =
                    descendant_with::<super::super::sync::InspectorDetailsName>(world, card)
                        .unwrap();
                (
                    world.entity(card).get_ref::<Node>().unwrap().last_changed(),
                    world
                        .entity(title)
                        .get_ref::<Text>()
                        .unwrap()
                        .last_changed(),
                )
            })
            .collect::<Vec<_>>()
    };
    let before = written(&app);
    for _ in 0..3 {
        refresh(&mut app);
    }
    assert_eq!(written(&app), before);
}

#[test]
fn the_filter_input_and_the_filter_stay_in_step() {
    let mut app = filter_app();
    app.add_plugins(bevy_text::TextPlugin);
    let input = app
        .world_mut()
        .spawn((DetailsFilterInput, EditableText::default()))
        .observe(super::super::filter::details_filter_changed)
        .id();
    app.update();

    set_filter(&mut app, "trans");
    assert_eq!(
        app.world().get::<EditableText>(input).unwrap().value(),
        "trans"
    );

    app.world_mut()
        .get_mut::<EditableText>(input)
        .unwrap()
        .queue_edit(TextEdit::Insert("f".into()));
    app.update();
    assert_eq!(app.world().resource::<DetailsFilter>().0, "transf");
}

#[cfg(feature = "remote")]
#[test]
fn a_remote_selection_is_filtered_too() {
    use crate::{
        remote::{world::RemoteWorlds, RemoteSource},
        WorldKind,
    };

    let mut app = test_app();
    spawn_panel(&mut app);
    app.insert_resource(InspectorSources::remote_main("localhost", 1));
    app.update();
    let remote = Entity::from_raw_u32(7).unwrap();
    {
        let mut worlds = app.world_mut().resource_mut::<RemoteWorlds>();
        let mirror = worlds.get_mut(WorldKind::Main);
        mirror.spawn(remote).unwrap();
        mirror.write(
            remote,
            crate::remote::world::TreeComponents {
                name: Some("remote".to_string()),
                ..Default::default()
            },
        );
    }
    let source = InspectorSource::Remote(RemoteSource::new("localhost", 1, WorldKind::Main));
    select(&mut app, Some(InspectableEntity::new(remote, source)));
    let name = Name::type_path();
    assert!(visible(&app, name));

    set_filter(&mut app, "qqqq");
    assert!(!visible(&app, name));
    set_filter(&mut app, "name");
    assert!(visible(&app, name));
}

#[test]
fn collapse_all_while_filtered_leaves_the_hidden_cards_alone() {
    let (mut app, _) = filtered_app();
    set_filter(&mut app, "stage");
    app.world_mut()
        .run_editor_action::<crate::actions::CollapseAllComponents>()
        .unwrap();
    refresh(&mut app);
    set_filter(&mut app, "");

    let collapsed = app.world().resource::<DetailsCollapsed>();
    assert!(collapsed.is_collapsed(&ComponentKey::from(STAGE)));
    assert!(!collapsed.is_collapsed(&ComponentKey::from(CHANGING)));
    assert!(!collapsed.is_collapsed(&ComponentKey::from(ITEMS)));
}

#[test]
fn the_no_selection_message_shows_below_the_filter_box() {
    let mut app = filter_app();
    let panel = spawn_panel(&mut app);
    set_filter(&mut app, "stage");

    let parts = app.world().get::<Children>(panel).unwrap().to_vec();
    let input = filter_input(&mut app);
    assert!(within(&app, input, parts[0]));
    let body = find_body(app.world_mut()).unwrap();
    assert!(within(&app, body, parts[2]));
    assert_eq!(
        body_message(&mut app).as_deref(),
        Some("No entity selected")
    );
    assert_eq!(status(&mut app), None);
}

#[test]
fn a_typed_filter_settles_without_a_panel() {
    let mut app = filter_app();
    app.world_mut().resource_mut::<DetailsFilter>().0 = "stage".into();
    sync_details_panel(app.world_mut());
    assert!(!take_filter_change(app.world_mut()));
    sync_details_panel(app.world_mut());
    assert!(!take_filter_change(app.world_mut()));
}

fn tab_app() -> (App, Entity) {
    let (mut app, entity) = filtered_app();
    app.add_plugins((
        bevy_input::InputPlugin,
        bevy_text::TextPlugin,
        InputDispatchPlugin,
    ))
    .add_message::<bevy_window::Ime>()
    .add_message::<bevy_picking::events::PointerRelease>()
    .init_resource::<bevy_picking::events::PointerState>()
    .init_resource::<InputFocusVisible>();
    app.add_systems(
        PostUpdate,
        crate::overlay::tests::inherit_visibility.after(sync_details_panel),
    );
    app.world_mut()
        .spawn((Window::default(), PrimaryWindow))
        .observe(handle_tab_navigation);
    app.update();
    (app, entity)
}

#[test]
fn tab_from_the_filter_box_skips_hidden_cards() {
    let (mut app, _) = tab_app();
    set_filter(&mut app, "stage");
    app.update();
    let input = filter_input(&mut app);
    app.world_mut()
        .resource_mut::<InputFocus>()
        .set(input, FocusCause::Navigated);

    crate::overlay::tests::send_key(&mut app, &[], KeyCode::Tab, Key::Tab);
    let focused = app.world().resource::<InputFocus>().get().unwrap();
    assert_ne!(focused, input);
    assert!(
        within(&app, focused, group(&app, STAGE)),
        "focus moved to {focused} outside the shown card"
    );
    for key in [CHANGING, ITEMS, SECTION_KEY] {
        assert_eq!(
            app.world().get::<Visibility>(group(&app, key)),
            Some(&Visibility::Hidden)
        );
    }
}

#[test]
fn focus_inside_a_card_that_hides_is_released() {
    let (mut app, _) = filtered_app();
    let card = group(&app, CHANGING);
    let toggle =
        descendant_with::<bevy_feathers::controls::FeathersDisclosureToggle>(app.world(), card)
            .unwrap();
    app.world_mut()
        .resource_mut::<InputFocus>()
        .set(toggle, FocusCause::Navigated);

    set_filter(&mut app, "stage");
    assert_eq!(app.world().resource::<InputFocus>().get(), None);

    let stage = descendant_with::<bevy_feathers::controls::FeathersDisclosureToggle>(
        app.world(),
        group(&app, STAGE),
    )
    .unwrap();
    app.world_mut()
        .resource_mut::<InputFocus>()
        .set(stage, FocusCause::Navigated);
    refresh(&mut app);
    assert_eq!(app.world().resource::<InputFocus>().get(), Some(stage));
}
