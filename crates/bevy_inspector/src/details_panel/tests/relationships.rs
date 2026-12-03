use super::*;
use crate::details_panel::{relationships::SECTION_KEY, MAX_ITEMS};
use bevy_ecs::{
    hierarchy::{ChildOf, Children},
    relationship::RelationshipHookMode,
};
use bevy_editor_actions::RunAction;
use bevy_feathers::{theme::ThemeTextColor, tokens};

#[derive(Component)]
#[relationship(relationship_target = TargetedBy)]
struct Targets(Entity);

#[derive(Component)]
#[relationship_target(relationship = Targets)]
struct TargetedBy(Vec<Entity>);

fn relationship_app() -> App {
    let mut app = test_app();
    app.register_type::<ChildOf>().register_type::<Children>();
    app
}

fn key_of<C: Component>(app: &mut App) -> String {
    let id = app.world_mut().register_component::<C>();
    ComponentKey::of(app.world(), id).0.to_string()
}

fn shown(app: &App, path: &str) -> Option<FieldValue> {
    app.world()
        .resource::<DetailsIndex>()
        .fields
        .get(&(SECTION_KEY.into(), path.to_string()))
        .map(|widget| widget.value.clone())
}

fn widget(app: &App, path: &str) -> Entity {
    app.world()
        .resource::<DetailsIndex>()
        .widget(SECTION_KEY, path)
        .unwrap_or_else(|| panic!("no relationship row for {path}"))
}

fn section(app: &App) -> Option<Entity> {
    app.world().resource::<DetailsIndex>().group(SECTION_KEY)
}

fn section_labels(app: &App) -> Vec<String> {
    app.world().resource::<DetailsIndex>().groups[SECTION_KEY]
        .layout
        .iter()
        .map(|row| row.label.clone())
        .collect()
}

fn selected(app: &App) -> Option<Entity> {
    app.world()
        .resource::<InspectorSelection>()
        .0
        .as_ref()
        .map(|selection| selection.entity)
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
    assert_eq!(shown(&app, &targets), Some(FieldValue::Entity(goblin)));
    assert_eq!(
        shown(&app, &children_key),
        Some(FieldValue::Label(String::new()))
    );
    for (index, child) in children.iter().enumerate() {
        assert_eq!(
            shown(&app, &format!("{children_key}[{index}]")),
            Some(FieldValue::Entity(*child))
        );
    }
    assert!(section_labels(&app).contains(&"Children (2)".to_string()));
    let body = body_children(&mut app);
    let entity_section = app
        .world()
        .resource::<DetailsIndex>()
        .group(crate::details_panel::entity_section::SECTION_KEY);
    assert_eq!(body[0], entity_section.unwrap());
    assert_eq!(body[1], section(&app).unwrap());

    select(
        &mut app,
        Some(InspectableEntity::new(goblin, InspectorSource::Local)),
    );
    let targeted_by = key_of::<TargetedBy>(&mut app);
    assert_eq!(
        shown(&app, &format!("{targeted_by}[0]")),
        Some(FieldValue::Entity(hero))
    );
    assert!(shown(&app, &targets).is_none());

    select(
        &mut app,
        Some(InspectableEntity::new(children[0], InspectorSource::Local)),
    );
    let child_of = key_of::<ChildOf>(&mut app);
    assert_eq!(shown(&app, &child_of), Some(FieldValue::Entity(hero)));
    assert_eq!(section_labels(&app), ["ChildOf"]);
}

#[test]
fn activating_a_relationship_target_selects_it() {
    let mut app = relationship_app();
    let goblin = app.world_mut().spawn(Name::new("Goblin")).id();
    inspect(&mut app, Targets(goblin));
    let targets = key_of::<Targets>(&mut app);
    let value = widget(&app, &targets);
    assert_eq!(
        app.world().get::<Text>(value).unwrap().0,
        format!("Goblin ({goblin})")
    );
    assert_eq!(
        app.world()
            .get::<RunAction>(value)
            .and_then(|run| run.args.get_entity("entity")),
        Some(goblin)
    );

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
    select(
        &mut app,
        Some(InspectableEntity::new(holder, InspectorSource::Local)),
    );

    let targets = key_of::<Targets>(&mut app);
    let value = widget(&app, &targets);
    assert_eq!(
        app.world().get::<Text>(value).unwrap().0,
        format!("{ghost} (despawned)")
    );
    assert!(app.world().get::<RunAction>(value).is_none());
    assert_eq!(
        app.world()
            .get::<ThemeTextColor>(value)
            .map(|color| color.0.clone()),
        Some(tokens::TEXT_DIM)
    );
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
    assert!(!app
        .world()
        .resource::<DetailsIndex>()
        .fields
        .keys()
        .any(|(component, _)| &*component.0 == SECTION_KEY));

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
        shown(&app, &format!("{key}[{last}]")),
        Some(FieldValue::Entity(children[last]))
    );
    assert!(shown(&app, &format!("{key}[{MAX_ITEMS}]")).is_none());
    assert_eq!(
        shown(&app, &format!("{key}[more]")),
        Some(FieldValue::Label("4 more".into()))
    );
    assert_eq!(
        section_labels(&app)[0],
        format!("Children ({})", MAX_ITEMS + 4)
    );
}

#[test]
fn an_idle_refresh_rewrites_no_relationship_row() {
    let mut app = relationship_app();
    let goblin = app.world_mut().spawn(Name::new("Goblin")).id();
    let hero = inspect(&mut app, (Name::new("Hero"), Targets(goblin)));
    app.world_mut().spawn((Name::new("Sword"), ChildOf(hero)));
    settle(&mut app);

    let card = section(&app).unwrap();
    let written = |app: &mut App| {
        let mut widgets: Vec<(Entity, Tick)> = app
            .world()
            .resource::<DetailsIndex>()
            .fields
            .iter()
            .filter(|((component, _), _)| &*component.0 == SECTION_KEY)
            .map(|(_, widget)| widget.entity)
            .filter_map(|entity| {
                let entity_ref = app.world().entity(entity);
                let text = entity_ref.get_ref::<Text>()?;
                Some((entity, text.last_changed()))
            })
            .collect();
        widgets.sort_by_key(|(entity, _)| *entity);
        widgets
    };
    let before = written(&mut app);
    assert_eq!(before.len(), 2);
    for _ in 0..3 {
        refresh(&mut app);
    }
    assert_eq!(section(&app), Some(card));
    assert_eq!(written(&mut app), before);
}
