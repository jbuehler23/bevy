use bevy_annotations::{ReadOnly, Tooltip};
use bevy_ecs::component::Component;
use bevy_inspector::details_panel::{CopyTypePath, COMPONENT_CONTEXT_MENU};
use bevy_operations::{
    args::OperationArgs, menu::OperationContextMenus, operation::OperationOutcome,
    run::OperationsWorldExt,
};
use bevy_scene_document::{undo_scene_edit, SceneHistory};
use bevy_ui::{widget::Text, Display, Node};

use super::{
    fields::{describe, door_app, settle},
    *,
};
use crate::{
    scene::components::{addable_components, AddComponent, AddComponentButton, RemoveComponent},
    scene::operations::whole_selection,
    EditorMenuEntry,
};

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
#[require(Shelf)]
pub(super) struct Table {
    legs: u8,
}

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default, @Tooltip("Holds books"))]
pub(super) struct Shelf;

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default, @Tooltip("Lights a room"))]
struct Candle;

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default, @ReadOnly)]
struct Trace;

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct Row<T: TypePath + Default + Send + Sync + 'static>(
    #[reflect(ignore)] core::marker::PhantomData<T>,
);

#[derive(Resource, Reflect, Default)]
#[reflect(Resource, Default)]
struct Rules;

const TEXT: &str = "#Hall\n// Bright.\nLamp { power: 0.5 }\n";

pub(super) fn furnish(app: &mut App) {
    let types = describe(|types| {
        types.register::<Table>();
        types.register::<Shelf>();
        types.register::<Row<u8>>();
        types.register::<Rules>();
        types.register::<Lamp>();
        types.register::<ChildOf>();
        types.register::<Children>();
    });
    app.world_mut().insert_resource(types);
    settle(app);
}

pub(super) fn names(app: &mut App, entity: Entity) -> Vec<String> {
    let components = addable_components(app.world_mut(), &[entity]);
    components.into_iter().map(|listed| listed.name).collect()
}

fn args<C: TypePath>(entity: Entity) -> OperationArgs {
    OperationArgs::new()
        .with("entity", entity)
        .with("component", String::from(C::type_path()))
}

#[test]
fn components_of_the_project_and_the_app_can_be_added() {
    let (mut app, hall) = door_app("#Hall\n");
    app.world_mut().insert_resource(SceneTypes::default());
    assert!(names(&mut app, hall).contains(&"Lamp".into()));
    furnish(&mut app);
    assert_eq!(names(&mut app, hall), ["Row<u8>", "Shelf", "Table", "Lamp"]);
    let table = addable_components(app.world_mut(), &[hall]).remove(2);
    assert_eq!(table.type_path, Table::type_path());
    assert_eq!(table.requires, ["Shelf"]);

    let (mut app, hall) = door_app(TEXT);
    furnish(&mut app);
    assert_eq!(names(&mut app, hall), ["Row<u8>", "Shelf", "Table"]);
}

#[test]
fn components_that_tools_should_not_edit_are_not_listed() {
    let (mut app, hall) = door_app("#Hall\n");
    app.world_mut().insert_resource(SceneTypes::default());
    app.register_type::<Trace>()
        .register_type::<Candle>()
        .register_type::<bevy_scene::SceneOrigin>();
    let own = names(&mut app, hall);
    assert!(own.contains(&"Candle".into()));
    assert!(!own.contains(&"Trace".into()) && !own.contains(&"SceneOrigin".into()));

    let (mut app, hall) = door_app("#Hall\n");
    let types = describe(|types| {
        types.register::<Trace>();
        types.register::<Shelf>();
        types.register::<bevy_scene::SceneOrigin>();
    });
    app.world_mut().insert_resource(types);
    settle(&mut app);
    assert_eq!(names(&mut app, hall), ["Shelf"]);
}

#[test]
fn components_are_listed_with_what_they_are_for() {
    let (mut app, hall) = door_app("#Hall\n");
    app.world_mut().insert_resource(SceneTypes::default());
    app.register_type::<Candle>();
    let described = |app: &mut App, name: &str| {
        let components = addable_components(app.world_mut(), &[hall]).into_iter();
        let mut named = components.filter(|component| component.name == name);
        named.next().unwrap().description
    };
    assert_eq!(described(&mut app, "Candle").unwrap(), "Lights a room");
    furnish(&mut app);
    assert_eq!(described(&mut app, "Shelf").unwrap(), "Holds books");
    assert_eq!(described(&mut app, "Table"), None);

    select(&mut app, hall);
    let world = app.world_mut();
    world.run_operation::<AddComponent>().unwrap();
    world.flush();
    app.update();
    let world = app.world_mut();
    let mut texts = world.query::<(&Text, &ChildOf)>();
    let with_tooltip: Vec<_> = texts
        .iter(world)
        .filter(|(_, row)| {
            world
                .get::<bevy_ui_widgets::Tooltip>(row.parent())
                .is_some()
        })
        .map(|(text, _)| text.0.as_str())
        .collect();
    assert!(with_tooltip.contains(&"Shelf"));
    assert!(!with_tooltip.contains(&"Table"));
}

#[test]
fn a_component_is_added_edited_removed_and_undone() {
    let (mut app, hall) = door_app(TEXT);
    furnish(&mut app);
    let world = app.world_mut();
    let added = world.run_operation_with::<AddComponent>(args::<Table>(hall));
    assert_eq!(added.unwrap(), OperationOutcome::Finished);
    let again = world.run_operation_with::<AddComponent>(args::<Table>(hall));
    assert_eq!(again.unwrap(), OperationOutcome::Canceled);
    settle(&mut app);
    let with_table = format!("{TEXT}Table\n");
    assert_eq!(text(&app, hall), with_table);

    let legs = FieldValue::Number(NumericValue::I64(4));
    edit(&mut app, hall, Table::type_path(), "legs", legs);
    let edited = format!("{TEXT}Table {{ legs: 4 }}\n");
    assert_eq!(text(&app, hall), edited);

    let world = app.world_mut();
    let removed = world.run_operation_with::<RemoveComponent>(args::<Table>(hall));
    assert_eq!(removed.unwrap(), OperationOutcome::Finished);
    assert_eq!(text(&app, hall), TEXT);
    let world = app.world_mut();
    assert!(world
        .run_operation_with::<RemoveComponent>(args::<Table>(hall))
        .is_err());

    let history = app.world().get::<SceneHistory>(hall).unwrap();
    let steps: Vec<_> = history.steps().0.collect();
    assert_eq!(
        steps,
        [
            "Add Table to Hall",
            "Edit Table of Hall",
            "Remove Table from Hall"
        ]
    );
    for expected in [&edited, &with_table, TEXT] {
        assert!(undo_scene_edit(app.world_mut(), hall).is_some());
        assert_eq!(text(&app, hall), expected);
    }
}

#[test]
fn a_component_of_the_app_is_removed_from_its_menu() {
    let (mut app, hall) = door_app(TEXT);
    let menus = app.world().resource::<OperationContextMenus>();
    assert_eq!(
        menus.entries(COMPONENT_CONTEXT_MENU),
        [
            EditorMenuEntry::operation::<CopyTypePath>(),
            EditorMenuEntry::operation::<RemoveComponent>().with_args(whole_selection())
        ]
    );
    let world = app.world_mut();
    let args_of_name = args::<Name>(hall);
    assert!(world
        .run_operation_with::<RemoveComponent>(args_of_name)
        .is_err());
    let removed = world.run_operation_with::<RemoveComponent>(args::<Lamp>(hall));
    assert_eq!(removed.unwrap(), OperationOutcome::Finished);
    assert_eq!(text(&app, hall), "#Hall\n");
}

#[test]
fn the_button_shows_only_for_entities_of_a_scene() {
    let (mut app, hall) = door_app(TEXT);
    let display = |app: &mut App| {
        settle(app);
        let mut buttons = app
            .world_mut()
            .query_filtered::<&Node, With<AddComponentButton>>();
        buttons.single(app.world()).unwrap().display
    };
    assert_eq!(display(&mut app), Display::Flex);
    app.world_mut()
        .resource_mut::<bevy_inspector::InspectorSelection>()
        .0 = None;
    assert_eq!(display(&mut app), Display::None);
    select(&mut app, hall);
    assert_eq!(display(&mut app), Display::Flex);
}
