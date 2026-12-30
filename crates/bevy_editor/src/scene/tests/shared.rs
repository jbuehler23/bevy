use bevy_inspector::details_panel::{
    CollapseState, DetailsCollapsed, FieldMark, FieldMarkEdit, InspectorAngle, InspectorField,
    ItemChange, ItemEdit, ItemKey,
};
use bevy_math::{DVec3, Quat};
use bevy_operations::{operation::OperationOutcome, run::OperationsWorldExt, ui::RunOperation};
use bevy_scene_document::undo_scene_edit;
use bevy_ui_widgets::ValueChange;

use super::{
    components::{furnish, Shelf, Table},
    fields::settle,
    operations::{of, steps, undo},
    *,
};
use crate::{
    scene::{
        components::{addable_components, AddComponent, AddComponentButton, RemoveComponent},
        operations::whole_selection,
    },
    viewport::tests::{all_selected, select_all},
};

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct Route {
    stops: Vec<u32>,
}

const YARD: &str = "#Yard
Children [
    #Left
    Lamp { power: 1.0 }
    Transform {
        // Near the gate.
        translation: Vec3 { x: 1.0, z: 4.0 },
    }
    --
    #Right
    Lamp { power: 2.0, label: \"R\" }
    Transform { translation: Vec3 { x: 2.0, z: 5.0 } }
    --
    #Dark
    Transform
    Route { stops: [1] }
]
";

fn yard_app() -> (App, Entity, [Entity; 3]) {
    let mut app = app_with(|app| {
        app.add_plugins(EditorScenePlugin)
            .register_type::<Name>()
            .register_type::<Children>()
            .register_type::<Lamp>()
            .register_type::<Table>()
            .register_type::<Shelf>()
            .register_type::<Route>()
            .register_type::<Transform>();
    });
    app.world_mut()
        .resource_mut::<DetailsCollapsed>()
        .by_default = CollapseState::Expanded;
    let yard = several::open_room(&mut app, YARD, "yard.bsn");
    let entities = several::named(&app, yard, ["Left", "Right", "Dark"]);
    (app, yard, entities)
}

fn choose(app: &mut App, entities: &[Entity]) {
    select_all(app, entities);
    settle(app);
}

fn widget(app: &mut App, path: &str) -> Entity {
    let world = app.world_mut();
    let mut fields = world.query::<(Entity, &InspectorField)>();
    let field = fields.iter(world).find(|(_, field)| field.path == path);
    field.unwrap_or_else(|| panic!("no field `{path}`")).0
}

fn drag<T: Clone + Send + Sync + 'static>(app: &mut App, source: Entity, values: &[T]) {
    for (index, value) in values.iter().enumerate() {
        app.world_mut().trigger(ValueChange {
            source,
            value: value.clone(),
            is_final: index + 1 == values.len(),
        });
        settle(app);
    }
}

#[test]
fn dragging_one_axis_changes_only_that_of_each_entity_in_one_step() {
    let (mut app, yard, [left, right, _]) = yard_app();
    choose(&mut app, &[left, right]);
    let input = widget(&mut app, "translation.x");
    drag(&mut app, input, &[3.0_f32, 6.0, 7.5]);

    let changed = YARD
        .replace("x: 1.0, z: 4.0", "x: 7.5, z: 4.0")
        .replace("x: 2.0, z: 5.0", "x: 7.5, z: 5.0");
    assert_eq!(text(&app, yard), changed);
    assert_eq!(steps(&app, yard), ["Edit Transform of 2 Entities"]);
    assert_eq!(all_selected(&app), [left, right]);

    undo(&mut app);
    assert_eq!(text(&app, yard), YARD);
}

#[test]
fn turning_one_axis_keeps_the_other_angles_of_each_entity() {
    let (mut app, yard, [left, right, _]) = yard_app();
    let turn = |x| FieldValue::Rotation(DVec3::new(x, 0.0, 0.0));
    let transform = Transform::type_path();
    edit(&mut app, left, transform, "rotation", turn(10.0));
    edit(&mut app, right, transform, "rotation", turn(20.0));
    choose(&mut app, &[left, right]);

    let world = app.world_mut();
    let mut inputs = world.query::<(Entity, &InspectorAngle)>();
    let input = inputs.iter(world).find(|(_, angle)| angle.0 == 1).unwrap();
    let input = input.0;
    drag(&mut app, input, &[45.0_f64, 90.0]);
    for (entity, x) in [(left, 10.0_f32), (right, 20.0)] {
        let preview = preview_of(app.world(), entity).unwrap();
        let found = app.world().get::<Transform>(preview).unwrap().rotation;
        let alone = Quat::from_rotation_x(x.to_radians());
        let y = Quat::from_rotation_y(core::f32::consts::FRAC_PI_2);
        let fits = [y * alone, alone * y]
            .iter()
            .any(|expected| found.angle_between(*expected) < 0.01);
        assert!(fits, "{found:?}");
    }
    assert_eq!(steps(&app, yard).len(), 3);
}

#[test]
fn an_entity_without_the_component_is_left_alone() {
    let (mut app, yard, [left, right, dark]) = yard_app();
    app.world_mut().trigger(FieldEdit {
        entity: right,
        source: InspectorSource::Local,
        component: Lamp::type_path().into(),
        path: "power".into(),
        value: FieldValue::Number(NumericValue::F32(9.0)),
        is_at_start: false,
        others: [left, dark]
            .map(|entity| (entity, FieldValue::Number(NumericValue::F32(9.0))))
            .into(),
        is_final: true,
    });
    settle(&mut app);
    let changed = YARD
        .replace("power: 1.0", "power: 9.0")
        .replace("power: 2.0", "power: 9.0");
    assert_eq!(text(&app, yard), changed);
}

#[test]
fn a_field_is_reset_for_all_entities_in_one_step() {
    let (mut app, yard, [left, right, _]) = yard_app();
    choose(&mut app, &[left, right]);
    let mark = |app: &App, entity| {
        let details = app.world().get::<InspectorDetails>(entity).unwrap();
        let mut fields = details.0.iter().flat_map(|group| &group.fields);
        fields.find(|field| field.path == "label").unwrap().mark
    };
    assert_eq!(mark(&app, left), FieldMark::Default);
    assert_eq!(mark(&app, right), FieldMark::Set);
    for path in ["label", "power"] {
        app.world_mut().trigger(FieldMarkEdit {
            entity: right,
            source: InspectorSource::Local,
            component: Lamp::type_path().into(),
            path: path.into(),
            set: false,
            others: [left].into(),
        });
        settle(&mut app);
    }
    let changed = YARD
        .replace("Lamp { power: 1.0 }", "Lamp")
        .replace("Lamp { power: 2.0, label: \"R\" }", "Lamp");
    assert_eq!(text(&app, yard), changed);
    assert_eq!(
        steps(&app, yard),
        [
            "Reset label in Lamp of 2 Entities",
            "Reset power in Lamp of 2 Entities"
        ]
    );
}

#[test]
fn a_component_is_added_to_and_removed_from_all_selected_entities() {
    let (mut app, yard, [left, right, dark]) = yard_app();
    let entities = [left, right, dark];
    choose(&mut app, &entities);
    let lamp = || whole_selection().with("component", Lamp::type_path().to_string());
    let count = |app: &App| text(app, yard).matches("Lamp").count();

    let world = app.world_mut();
    let outcome = world.run_operation_with::<AddComponent>(lamp()).unwrap();
    assert_eq!(outcome, OperationOutcome::Finished);
    assert_eq!(count(&app), 3);
    assert_eq!(all_selected(&app), entities);

    let world = app.world_mut();
    let args = lamp().with("entity", left);
    let outcome = world.run_operation_with::<RemoveComponent>(args).unwrap();
    assert_eq!(outcome, OperationOutcome::Finished);
    assert_eq!(count(&app), 0);
    assert_eq!(all_selected(&app), entities);
    assert_eq!(
        steps(&app, yard),
        ["Add Lamp to 3 Entities", "Remove Lamp from 3 Entities"]
    );

    undo(&mut app);
    undo(&mut app);
    assert_eq!(text(&app, yard), YARD);
}

#[test]
fn a_component_changes_on_one_entity_unless_the_selection_is_asked_for() {
    let (mut app, yard, [left, right, _]) = yard_app();
    choose(&mut app, &[left, right]);
    let args = of(left).with("component", Lamp::type_path().to_string());
    app.world_mut()
        .run_operation_with::<RemoveComponent>(args)
        .unwrap();
    assert!(!text(&app, yard).contains("power: 1.0"));
    assert!(text(&app, yard).contains("power: 2.0"));
}

#[test]
fn components_that_some_entities_lack_can_be_added_from_the_panel() {
    let (mut app, _, [left, right, dark]) = yard_app();
    furnish(&mut app);
    let names = |app: &mut App, entities: &[Entity]| {
        let listed = addable_components(app.world_mut(), entities).into_iter();
        listed.map(|listed| listed.name).collect::<Vec<_>>()
    };
    let lamp = "Lamp".to_string();
    assert!(!names(&mut app, &[left, right]).contains(&lamp));
    assert!(names(&mut app, &[left, dark]).contains(&lamp));

    let world = app.world_mut();
    let mut buttons = world.query_filtered::<&RunOperation, With<AddComponentButton>>();
    let button = buttons.single(world).unwrap();
    assert_eq!(button.args.get::<bool>("with_selection"), Some(&true));
}

#[test]
fn an_item_is_added_to_the_list_of_all_entities() {
    let (mut app, yard, [left, _, dark]) = yard_app();
    app.world_mut()
        .run_operation_with::<AddComponent>(
            of(left).with("component", Route::type_path().to_string()),
        )
        .unwrap();
    app.world_mut().trigger(ItemEdit {
        entity: dark,
        source: InspectorSource::Local,
        component: Route::type_path().into(),
        path: "stops".into(),
        change: ItemChange::Add,
        others: [left].into(),
    });
    settle(&mut app);
    let shown = text(&app, yard);
    assert!(shown.contains("stops: [0]"), "{shown}");
    assert!(shown.contains("stops: [1, 0]"), "{shown}");
    undo_scene_edit(app.world_mut(), yard);
    let shown = text(&app, yard);
    assert!(!shown.contains("stops: [0]"), "{shown}");
    assert!(shown.contains("stops: [1]"), "{shown}");
}

#[test]
fn an_item_is_not_removed_or_moved_while_the_lists_of_the_entities_differ() {
    let (mut app, _, _) = yard_app();
    let lists = "#Yard
Children [
    #Left
    Route { stops: [1, 2] }
    --
    #Right
    Route { stops: [7, 1] }
    --
    #Dark
    Route {
        stops: [
            // First.
            7,
            1,
        ],
    }
]
";
    let yard = several::open_room(&mut app, lists, "lists.bsn");
    let [left, right, dark] = several::named(&app, yard, ["Left", "Right", "Dark"]);
    let mut change = |other: Entity, change: ItemChange| {
        app.world_mut().trigger(ItemEdit {
            entity: right,
            source: InspectorSource::Local,
            component: Route::type_path().into(),
            path: "stops".into(),
            change,
            others: [other].into(),
        });
        settle(&mut app);
        (text(&app, yard), steps(&app, yard).len())
    };
    let step = ItemChange::Move { from: 0, to: 1 };
    let remove = ItemChange::Remove(ItemKey::Index(0));
    for differs in [remove.clone(), step.clone()] {
        assert_eq!(change(left, differs), (lists.to_string(), 0));
    }
    let (moved, count) = change(dark, step);
    assert_eq!(count, 1);
    assert!(moved.contains("Route { stops: [1, 7] }"), "{moved}");
    assert!(
        moved.contains("            1,\n            // First.\n            7,"),
        "{moved}"
    );
    let (removed, count) = change(dark, remove);
    assert_eq!(count, 2);
    assert!(removed.contains("Route { stops: [7] }"), "{removed}");
    assert!(
        removed.contains("[1, 2]") && removed.contains("// First."),
        "{removed}"
    );
}
