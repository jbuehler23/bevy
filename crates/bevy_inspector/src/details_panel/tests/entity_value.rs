use super::*;
#[cfg(feature = "remote")]
use crate::details_panel::entity_value::show_entity_value;
use crate::details_panel::entity_value::ShownEntityValue;
use bevy_ecs::hierarchy::{ChildOf, Children};
use bevy_feathers::{theme::ThemeTextColor, tokens};
use bevy_operations::RunOperation;

const CHILD_OF: &str = "bevy_ecs::hierarchy::ChildOf";
const CHILDREN: &str = "bevy_ecs::hierarchy::Children";
const POINTER: &str = "bevy_inspector::details_panel::tests::entity_value::Pointer";

#[derive(Component, Reflect)]
#[reflect(Component)]
struct Pointer {
    target: Entity,
    maybe: Option<Entity>,
    choice: Choice,
}

#[derive(Reflect)]
enum Choice {
    Nowhere,
    To(Entity),
}

fn pointer_app() -> App {
    let mut app = test_app();
    app.register_type::<Pointer>()
        .register_type::<ChildOf>()
        .register_type::<Children>();
    app
}

fn value_of(app: &App, component: &str, path: &str) -> Entity {
    app.world()
        .resource::<DetailsIndex>()
        .widget(component, path)
        .unwrap_or_else(|| panic!("no widget for {component} {path}"))
}

fn text_of(app: &App, value: Entity) -> String {
    app.world().get::<Text>(value).unwrap().0.clone()
}

fn link_target(app: &App, value: Entity) -> Option<Entity> {
    app.world()
        .get::<RunOperation>(value)
        .and_then(|run| run.args.get_entity("entity"))
}

fn activate(app: &mut App, value: Entity) {
    app.world_mut().trigger(Activate { entity: value });
    app.update();
}

fn selected(app: &App) -> Option<Entity> {
    app.world()
        .resource::<InspectorSelection>()
        .0
        .as_ref()
        .map(|selection| selection.entity)
}

#[test]
fn child_of_links_to_the_named_parent_and_activating_it_selects_the_parent() {
    let mut app = pointer_app();
    let parent = app.world_mut().spawn(Name::new("Level")).id();
    inspect(&mut app, (Name::new("Crate"), ChildOf(parent)));
    let value = value_of(&app, CHILD_OF, "0");
    assert_eq!(text_of(&app, value), format!("Level ({parent})"));
    assert_eq!(link_target(&app, value), Some(parent));
    assert_eq!(
        app.world()
            .get::<ThemeTextColor>(value)
            .map(|color| color.0.clone()),
        Some(tokens::TEXT_ACCENT)
    );

    activate(&mut app, value);
    assert_eq!(selected(&app), Some(parent));
}

#[test]
fn children_entries_link_to_each_child() {
    let mut app = pointer_app();
    let parent = inspect(&mut app, Name::new("Level"));
    let children: Vec<Entity> = ["Crate", "Barrel", "Torch"]
        .into_iter()
        .map(|name| {
            app.world_mut()
                .spawn((Name::new(name), ChildOf(parent)))
                .id()
        })
        .collect();
    refresh(&mut app);
    let barrel = value_of(&app, CHILDREN, "0[1]");
    assert_eq!(text_of(&app, barrel), format!("Barrel ({})", children[1]));
    assert_eq!(link_target(&app, barrel), Some(children[1]));
    let torch = value_of(&app, CHILDREN, "0[2]");
    assert_eq!(link_target(&app, torch), Some(children[2]));

    activate(&mut app, barrel);
    assert_eq!(selected(&app), Some(children[1]));
}

#[test]
fn entity_fields_options_and_enum_variants_link_and_an_unnamed_target_shows_its_id() {
    let mut app = pointer_app();
    let named = app.world_mut().spawn(Name::new("Goal")).id();
    let unnamed = app.world_mut().spawn_empty().id();
    inspect(
        &mut app,
        Pointer {
            target: named,
            maybe: Some(unnamed),
            choice: Choice::To(named),
        },
    );
    let target = value_of(&app, POINTER, "target");
    assert_eq!(text_of(&app, target), format!("Goal ({named})"));
    assert_eq!(link_target(&app, target), Some(named));
    let maybe = value_of(&app, POINTER, "maybe.0");
    assert_eq!(text_of(&app, maybe), unnamed.to_string());
    assert_eq!(link_target(&app, maybe), Some(unnamed));
    let choice = value_of(&app, POINTER, "choice.0");
    assert_eq!(link_target(&app, choice), Some(named));

    let mut app = pointer_app();
    inspect(
        &mut app,
        Pointer {
            target: named,
            maybe: None,
            choice: Choice::Nowhere,
        },
    );
    let index = app.world().resource::<DetailsIndex>();
    assert!(index.widget(POINTER, "maybe.0").is_none());
    assert!(index.widget(POINTER, "choice.0").is_none());
}

#[test]
fn a_link_follows_its_target_being_renamed_and_despawned() {
    let mut app = pointer_app();
    let parent = app.world_mut().spawn(Name::new("Level")).id();
    inspect(&mut app, ChildOf(parent));
    let value = value_of(&app, CHILD_OF, "0");

    app.world_mut()
        .entity_mut(parent)
        .insert(Name::new("Dungeon"));
    refresh(&mut app);
    assert_eq!(value_of(&app, CHILD_OF, "0"), value);
    assert_eq!(text_of(&app, value), format!("Dungeon ({parent})"));
    assert_eq!(link_target(&app, value), Some(parent));

    app.world_mut().despawn(parent);
    let shown = Pointer {
        target: parent,
        maybe: None,
        choice: Choice::Nowhere,
    };
    let holder = inspect(&mut app, shown);
    assert_eq!(selected(&app), Some(holder));
    let value = value_of(&app, POINTER, "target");
    assert_eq!(text_of(&app, value), format!("{parent} (despawned)"));
    assert_eq!(link_target(&app, value), None);
    assert!(!app
        .world()
        .entity(value)
        .contains::<bevy_ui_widgets::Button>());
    assert_eq!(
        app.world()
            .get::<ThemeTextColor>(value)
            .map(|color| color.0.clone()),
        Some(tokens::TEXT_DIM)
    );
}

#[test]
fn a_target_that_is_selected_is_plain_and_becomes_a_link_when_selection_moves() {
    let mut app = pointer_app();
    let first = inspect(&mut app, Name::new("First"));
    app.world_mut().entity_mut(first).insert(Pointer {
        target: first,
        maybe: None,
        choice: Choice::Nowhere,
    });
    refresh(&mut app);
    let value = value_of(&app, POINTER, "target");
    assert_eq!(text_of(&app, value), format!("First ({first})"));
    assert_eq!(link_target(&app, value), None);
    assert_eq!(
        app.world()
            .get::<ThemeTextColor>(value)
            .map(|color| color.0.clone()),
        Some(tokens::TEXT_MAIN)
    );

    let second = app
        .world_mut()
        .spawn((
            Name::new("First"),
            Pointer {
                target: first,
                maybe: None,
                choice: Choice::Nowhere,
            },
        ))
        .id();
    app.world_mut().resource_mut::<InspectorSelection>().0 =
        Some(InspectableEntity::new(second, InspectorSource::Local));
    app.update();
    let moved = value_of(&app, POINTER, "target");
    assert_eq!(moved, value);
    assert_eq!(link_target(&app, moved), Some(first));
}

#[test]
fn a_target_in_the_inspectors_own_ui_is_plain_text() {
    let mut app = pointer_app();
    let panel = app.world_mut().spawn(InspectorUi).id();
    let widget = app.world_mut().spawn(ChildOf(panel)).id();
    inspect(
        &mut app,
        Pointer {
            target: widget,
            maybe: None,
            choice: Choice::Nowhere,
        },
    );
    let value = value_of(&app, POINTER, "target");
    assert_eq!(link_target(&app, value), None);
    assert_eq!(text_of(&app, value), widget.to_string());
}

#[test]
fn a_refresh_leaves_unchanged_entity_values_alone() {
    let mut app = pointer_app();
    let parent = app.world_mut().spawn(Name::new("Level")).id();
    inspect(&mut app, ChildOf(parent));
    let value = value_of(&app, CHILD_OF, "0");
    let written = |app: &App| {
        app.world()
            .entity(value)
            .get_ref::<ShownEntityValue>()
            .unwrap()
            .last_changed()
    };
    let before = written(&app);
    for _ in 0..3 {
        refresh(&mut app);
    }
    assert_eq!(value_of(&app, CHILD_OF, "0"), value);
    assert_eq!(written(&app), before);
    assert_eq!(link_target(&app, value), Some(parent));
}

#[cfg(feature = "remote")]
#[test]
fn an_entity_in_a_remote_value_is_plain_text() {
    let mut app = pointer_app();
    let target = app.world_mut().spawn(Name::new("Local Twin")).id();
    let value = app.world_mut().spawn(Text::default()).id();
    app.world_mut().resource_mut::<DetailsIndex>().selection = Some(InspectableEntity::new(
        target,
        InspectorSource::Remote(crate::remote::RemoteSource::new(
            "localhost",
            1,
            crate::WorldKind::Main,
        )),
    ));
    show_entity_value(app.world_mut(), value, target);
    assert_eq!(text_of(&app, value), target.to_string());
    assert_eq!(link_target(&app, value), None);
}
