use super::*;
use crate::details_panel::{
    relationships::{RelationshipWidgets, SECTION_KEY},
    MAX_ITEMS,
};
use bevy_ecs::{
    hierarchy::{ChildOf, Children},
    relationship::RelationshipHookMode,
};
use bevy_feathers::{controls::FeathersDisclosureToggle, theme::ThemeTextColor, tokens};
use bevy_operations::RunOperation;

#[derive(Component)]
#[relationship(relationship_target = TargetedBy)]
struct Targets(Entity);

#[derive(Component)]
#[relationship_target(relationship = Targets)]
struct TargetedBy(Vec<Entity>);

#[derive(Component)]
#[relationship(relationship_target = WatchedBy, allow_self_referential)]
struct Watches(Entity);

#[derive(Component)]
#[relationship_target(relationship = Watches)]
struct WatchedBy(Vec<Entity>);

#[derive(Component)]
#[component(storage = "SparseSet")]
#[relationship(relationship_target = FollowedBy)]
struct Follows(Entity);

#[derive(Component)]
#[relationship_target(relationship = Follows)]
struct FollowedBy(Vec<Entity>);

fn relationship_app() -> App {
    let mut app = test_app();
    app.register_type::<ChildOf>().register_type::<Children>();
    app
}

fn key_of<C: Component>(app: &mut App) -> String {
    let id = app.world_mut().register_component::<C>();
    ComponentKey::of(app.world(), id).0.to_string()
}

fn widgets(app: &App) -> &RelationshipWidgets {
    app.world().resource::<RelationshipWidgets>()
}

fn link(app: &App, key: &str, index: Option<usize>) -> Entity {
    widgets(app)
        .link(key, index)
        .unwrap_or_else(|| panic!("no relationship link for {key} {index:?}"))
}

fn text_of(app: &App, entity: Entity) -> String {
    app.world().get::<Text>(entity).unwrap().0.clone()
}

fn link_target(app: &App, value: Entity) -> Option<Entity> {
    app.world()
        .get::<RunOperation>(value)
        .and_then(|run| run.args.get_entity("entity"))
}

fn section(app: &App) -> Option<Entity> {
    app.world().resource::<DetailsIndex>().group(SECTION_KEY)
}

fn selected(app: &App) -> Option<Entity> {
    app.world()
        .resource::<InspectorSelection>()
        .0
        .as_ref()
        .map(|selection| selection.entity)
}

fn select_local(app: &mut App, entity: Entity) {
    select(
        app,
        Some(InspectableEntity::new(entity, InspectorSource::Local)),
    );
}

#[test]
fn children_and_a_custom_relationship_without_reflection_show_their_targets() {
    let mut app = relationship_app();
    let goblin = app.world_mut().spawn(Name::new("Goblin")).id();
    let hero = inspect(&mut app, (Name::new("Hero"), Targets(goblin)));
    let children: Vec<Entity> = ["Sword", "Shield"]
        .into_iter()
        .map(|name| app.world_mut().spawn((Name::new(name), ChildOf(hero))).id())
        .collect();
    refresh(&mut app);

    let targets = key_of::<Targets>(&mut app);
    let children_key = key_of::<Children>(&mut app);
    assert_eq!(link_target(&app, link(&app, &targets, None)), Some(goblin));
    for (index, child) in children.iter().enumerate() {
        let value = link(&app, &children_key, Some(index));
        assert_eq!(link_target(&app, value), Some(*child));
    }
    let (_, count, more) = widgets(&app).block(&children_key).unwrap();
    assert_eq!(text_of(&app, count), "(2)");
    assert!(more.is_none());
    let body = body_children(&mut app);
    let entity_section = app
        .world()
        .resource::<DetailsIndex>()
        .group(crate::details_panel::entity_section::SECTION_KEY);
    assert_eq!(body[0], entity_section.unwrap());
    assert_eq!(body[1], section(&app).unwrap());

    select_local(&mut app, goblin);
    let targeted_by = key_of::<TargetedBy>(&mut app);
    assert_eq!(
        link_target(&app, link(&app, &targeted_by, Some(0))),
        Some(hero)
    );
    assert!(widgets(&app).link(&targets, None).is_none());

    select_local(&mut app, children[0]);
    let child_of = key_of::<ChildOf>(&mut app);
    assert_eq!(link_target(&app, link(&app, &child_of, None)), Some(hero));
}

#[test]
fn activating_a_relationship_target_selects_it() {
    let mut app = relationship_app();
    let goblin = app.world_mut().spawn(Name::new("Goblin")).id();
    inspect(&mut app, Targets(goblin));
    let targets = key_of::<Targets>(&mut app);
    let value = link(&app, &targets, None);
    assert_eq!(text_of(&app, value), format!("Goblin ({goblin})"));
    assert_eq!(link_target(&app, value), Some(goblin));

    app.world_mut().trigger(Activate { entity: value });
    app.update();
    assert_eq!(selected(&app), Some(goblin));
}

#[test]
fn a_despawned_target_reads_dim_and_is_not_a_link() {
    let mut app = relationship_app();
    let ghost = app.world_mut().spawn_empty().id();
    app.world_mut().despawn(ghost);
    app.world_mut().register_component::<TargetedBy>();
    app.world_mut().spawn((InspectorUi, InspectorDetailsBody));
    let holder = app.world_mut().spawn_empty().id();
    app.world_mut()
        .entity_mut(holder)
        .insert_with_relationship_hook_mode(Targets(ghost), RelationshipHookMode::Skip);
    select_local(&mut app, holder);

    let targets = key_of::<Targets>(&mut app);
    let value = link(&app, &targets, None);
    assert_eq!(text_of(&app, value), format!("{ghost} (despawned)"));
    assert!(app.world().get::<RunOperation>(value).is_none());
    assert_eq!(
        app.world()
            .get::<ThemeTextColor>(value)
            .map(|color| color.0.clone()),
        Some(tokens::TEXT_DIM)
    );
}

#[test]
fn a_self_target_is_plain_text_on_both_sides() {
    let mut app = relationship_app();
    let watcher = inspect(&mut app, Name::new("Mirror"));
    app.world_mut().entity_mut(watcher).insert(Watches(watcher));
    refresh(&mut app);

    let watches = key_of::<Watches>(&mut app);
    let watched_by = key_of::<WatchedBy>(&mut app);
    for value in [link(&app, &watches, None), link(&app, &watched_by, Some(0))] {
        assert_eq!(text_of(&app, value), format!("Mirror ({watcher})"));
        assert_eq!(link_target(&app, value), None);
    }
}

#[test]
fn a_sparse_set_relationship_shows_its_target() {
    let mut app = relationship_app();
    let leader = app.world_mut().spawn(Name::new("Leader")).id();
    inspect(&mut app, (Name::new("Follower"), Follows(leader)));
    let follows = key_of::<Follows>(&mut app);
    assert_eq!(link_target(&app, link(&app, &follows, None)), Some(leader));

    select_local(&mut app, leader);
    let followed_by = key_of::<FollowedBy>(&mut app);
    assert!(text_of(&app, link(&app, &followed_by, Some(0))).starts_with("Follower"));
}

#[test]
fn the_card_disappears_when_the_last_relationship_goes() {
    let mut app = relationship_app();
    let goblin = app.world_mut().spawn_empty().id();
    let hero = inspect(&mut app, (Name::new("Hero"), Targets(goblin)));
    let card = section(&app).unwrap();

    app.world_mut().entity_mut(hero).remove::<Targets>();
    refresh(&mut app);
    assert!(section(&app).is_none());
    assert!(app.world().get_entity(card).is_err());

    let unrelated = inspect(&mut app, Name::new("Alone"));
    assert_eq!(selected(&app), Some(unrelated));
    assert!(section(&app).is_none());
}

#[test]
fn a_collection_over_the_cap_shows_a_count_of_the_rest() {
    let mut app = relationship_app();
    let parent = inspect(&mut app, Name::new("Crowd"));
    let children: Vec<Entity> = (0..MAX_ITEMS + 4)
        .map(|_| app.world_mut().spawn(ChildOf(parent)).id())
        .collect();
    refresh(&mut app);

    let key = key_of::<Children>(&mut app);
    let last = MAX_ITEMS - 1;
    assert_eq!(
        link_target(&app, link(&app, &key, Some(last))),
        Some(children[last])
    );
    assert!(widgets(&app).link(&key, Some(MAX_ITEMS)).is_none());
    let (_, count, more) = widgets(&app).block(&key).unwrap();
    assert_eq!(text_of(&app, count), format!("({})", MAX_ITEMS + 4));
    assert_eq!(text_of(&app, more.unwrap()), "4 more");
}

#[test]
fn a_growing_collection_keeps_its_card_and_block() {
    let mut app = relationship_app();
    let parent = inspect(&mut app, Name::new("Shelf"));
    let first = app.world_mut().spawn(ChildOf(parent)).id();
    refresh(&mut app);
    let key = key_of::<Children>(&mut app);
    let card = section(&app).unwrap();
    let (block, count, _) = widgets(&app).block(&key).unwrap();
    let first_value = link(&app, &key, Some(0));

    let added: Vec<Entity> = (0..3)
        .map(|_| {
            let child = app.world_mut().spawn(ChildOf(parent)).id();
            refresh(&mut app);
            child
        })
        .collect();
    assert_eq!(section(&app), Some(card));
    assert_eq!(widgets(&app).block(&key).unwrap().0, block);
    assert_eq!(text_of(&app, count), "(4)");
    assert_eq!(link(&app, &key, Some(0)), first_value);
    assert_eq!(link_target(&app, first_value), Some(first));
    assert_eq!(link_target(&app, link(&app, &key, Some(3))), Some(added[2]));

    app.world_mut().despawn(added[2]);
    refresh(&mut app);
    assert_eq!(widgets(&app).block(&key).unwrap().0, block);
    assert_eq!(text_of(&app, count), "(3)");
    assert!(widgets(&app).link(&key, Some(3)).is_none());
}

#[test]
fn a_collapsed_block_stays_collapsed_while_its_count_changes() {
    let mut app = relationship_app();
    let parent = inspect(&mut app, Name::new("Shelf"));
    app.world_mut().spawn(ChildOf(parent));
    refresh(&mut app);
    let key = key_of::<Children>(&mut app);
    let (block, count, _) = widgets(&app).block(&key).unwrap();
    let toggle = descendant_with::<FeathersDisclosureToggle>(app.world(), block).unwrap();
    trigger_change(&mut app, toggle, false);

    let late = app.world_mut().spawn(ChildOf(parent)).id();
    refresh(&mut app);
    assert_eq!(widgets(&app).block(&key).unwrap().0, block);
    assert_eq!(text_of(&app, count), "(2)");
    assert!(!app.world().entity(toggle).contains::<Checked>());
    let body = descendant_with::<InspectorFieldGroupBody>(app.world(), block).unwrap();
    assert_eq!(
        app.world().get::<Node>(body).unwrap().display,
        Display::None
    );

    trigger_change(&mut app, toggle, true);
    assert_eq!(
        app.world().get::<Node>(body).unwrap().display,
        Display::Flex
    );
    assert_eq!(link_target(&app, link(&app, &key, Some(1))), Some(late));
}

#[test]
fn an_idle_refresh_rewrites_no_relationship_row() {
    let mut app = relationship_app();
    let goblin = app.world_mut().spawn(Name::new("Goblin")).id();
    let hero = inspect(&mut app, (Name::new("Hero"), Targets(goblin)));
    app.world_mut().spawn((Name::new("Sword"), ChildOf(hero)));
    settle(&mut app);

    let card = section(&app).unwrap();
    let written = |app: &App| {
        widgets(app)
            .values()
            .into_iter()
            .map(|entity| {
                let text = app.world().entity(entity).get_ref::<Text>().unwrap();
                (entity, text.last_changed())
            })
            .collect::<Vec<_>>()
    };
    let before = written(&app);
    assert_eq!(before.len(), 3);
    for _ in 0..3 {
        refresh(&mut app);
    }
    assert_eq!(section(&app), Some(card));
    assert_eq!(written(&app), before);
}

#[cfg(feature = "remote")]
#[test]
fn a_remote_selection_has_no_relationships_card() {
    use crate::{
        remote::{world::RemoteWorlds, RemoteSource},
        WorldKind,
    };

    let mut app = relationship_app();
    app.world_mut().spawn((InspectorUi, InspectorDetailsBody));
    app.insert_resource(InspectorSources::remote_main("localhost", 1));
    app.update();
    let parent = Entity::from_raw_u32(7).unwrap();
    let child = Entity::from_raw_u32(8).unwrap();
    {
        let mut worlds = app.world_mut().resource_mut::<RemoteWorlds>();
        let mirror = worlds.get_mut(WorldKind::Main);
        mirror.spawn(parent).unwrap();
        mirror.spawn(child).unwrap();
        mirror.write(
            child,
            crate::remote::world::TreeComponents {
                name: Some("remote child".to_string()),
                parent: Some(parent),
                ..Default::default()
            },
        );
    }
    let source = InspectorSource::Remote(RemoteSource::new("localhost", 1, WorldKind::Main));
    select(&mut app, Some(InspectableEntity::new(child, source)));

    let mirror = crate::world_to_inspect(app.world(), &source);
    assert!(mirror.get::<ChildOf>(child).is_some());
    assert!(section(&app).is_none());
    assert!(widgets(&app).values().is_empty());
}
