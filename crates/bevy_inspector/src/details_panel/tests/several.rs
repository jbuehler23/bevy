use super::*;
use crate::details_panel::{
    compare_fields,
    rotation::angles_of,
    rows::{color_to_hex, MixedNote},
    types::FieldType,
    EmptyState, FieldMark, FieldMixed, InspectorAngle, ItemChange, ItemEdit, ItemKey,
};
use crate::InspectorAlsoSelected;
use bevy_feathers::controls::NumberInputMixed;
use bevy_math::{BVec3, DVec3, Quat, Vec3};
use bevy_text::Placeholder;

#[derive(Component, Reflect, Debug, Default, Clone, PartialEq)]
#[reflect(Component, Default)]
struct Placed {
    at: Vec3,
    turn: Quat,
    name: String,
    on: bool,
    mode: Mode,
    list: Vec<u32>,
    color: Color,
}

#[derive(Component, Reflect, Debug, Default)]
#[reflect(Component, Default)]
struct Extra {
    size: f32,
}

fn degrees(x: f64, y: f64, z: f64) -> Quat {
    let registry = TypeRegistry::new();
    let mut turn = Quat::IDENTITY;
    crate::details_panel::rotation::write_angles(
        &mut turn,
        DVec3::new(x, y, z),
        FieldType::Reflected(&registry),
    );
    turn
}

fn angles(turn: Quat) -> [f64; 3] {
    let registry = TypeRegistry::new();
    let angles = angles_of(&turn, FieldType::Reflected(&registry)).unwrap();
    angles.to_array().map(f64::round)
}

fn select_all(app: &mut App, entities: &[Entity]) {
    let entities = entities
        .iter()
        .map(|entity| InspectableEntity::new(*entity, InspectorSource::Local))
        .collect::<Vec<_>>();
    let mut selection = InspectorSelection::default();
    let mut also = InspectorAlsoSelected::default();
    also.select(&mut selection, entities);
    app.insert_resource(selection).insert_resource(also);
    app.update();
}

/// Selects an entity for each of `placed`, the last of which is the selection.
fn placed_app(placed: impl IntoIterator<Item = Placed>) -> (App, Vec<Entity>) {
    let mut app = test_app();
    app.add_plugins(bevy_text::TextPlugin);
    app.register_type::<Placed>().register_type::<Extra>();
    app.insert_resource(InspectorSources::local());
    app.world_mut().resource_mut::<DetailsCollapsed>().row_limit = 100;
    app.world_mut().spawn((InspectorUi, InspectorDetailsBody));
    let entities = placed
        .into_iter()
        .map(|placed| app.world_mut().spawn(placed).id())
        .collect::<Vec<_>>();
    select_all(&mut app, &entities);
    settle(&mut app);
    (app, entities)
}

fn all(app: &App, entities: &[Entity]) -> Vec<Placed> {
    let placed = entities
        .iter()
        .map(|entity| app.world().get::<Placed>(*entity).unwrap().clone());
    placed.collect()
}

fn is_mixed(app: &mut App, path: &str) -> bool {
    let input = field_widget(app, path);
    app.world().get::<NumberInputMixed>(input).is_some()
}

fn notes(app: &mut App) -> usize {
    let mut notes = app.world_mut().query::<&MixedNote>();
    notes.iter(app.world()).count()
}

fn angle_input(app: &mut App, axis: usize) -> Entity {
    let mut inputs = app.world_mut().query::<(Entity, &InspectorAngle)>();
    let mut inputs = inputs.iter(app.world());
    inputs.find(|(_, angle)| angle.0 == axis).unwrap().0
}

#[test]
fn one_axis_changes_on_all_entities_and_the_others_stay() {
    let (mut app, entities) = placed_app([1.0, 2.0, 3.0].map(|x| Placed {
        at: Vec3::new(x, 0.0, x * 10.0),
        ..Default::default()
    }));
    assert!(is_mixed(&mut app, "at.x"));
    assert!(!is_mixed(&mut app, "at.y"));
    assert!(is_mixed(&mut app, "at.z"));

    let input = field_widget(&mut app, "at.x");
    trigger_change(&mut app, input, 7.0_f32);
    settle(&mut app);
    let at = all(&app, &entities).into_iter().map(|placed| placed.at);
    assert_eq!(
        at.collect::<Vec<_>>(),
        [10.0, 20.0, 30.0].map(|z| Vec3::new(7.0, 0.0, z))
    );
    assert!(!is_mixed(&mut app, "at.x"));
    assert!(is_mixed(&mut app, "at.z"));
}

#[test]
fn one_angle_changes_on_all_entities_and_the_others_stay() {
    let (mut app, entities) = placed_app([10.0, 20.0].map(|x| Placed {
        turn: degrees(x, 30.0, 0.0),
        ..Default::default()
    }));
    let mixed = |app: &mut App| {
        [0, 1, 2].map(|axis| {
            let input = angle_input(app, axis);
            app.world().get::<NumberInputMixed>(input).is_some()
        })
    };
    assert_eq!(mixed(&mut app), [true, false, false]);

    let input = angle_input(&mut app, 2);
    trigger_change(&mut app, input, 45.0_f64);
    settle(&mut app);
    let turns = all(&app, &entities).into_iter();
    assert_eq!(
        turns.map(|placed| angles(placed.turn)).collect::<Vec<_>>(),
        [[10.0, 30.0, 45.0], [20.0, 30.0, 45.0]]
    );
    assert_eq!(mixed(&mut app), [true, false, false]);

    let input = angle_input(&mut app, 0);
    trigger_change(&mut app, input, 5.0_f64);
    settle(&mut app);
    for placed in all(&app, &entities) {
        assert_eq!(angles(placed.turn), [5.0, 30.0, 45.0]);
    }
    assert_eq!(mixed(&mut app), [false, false, false]);
}

#[test]
fn only_components_that_all_entities_have_are_shown() {
    let (mut app, entities) = placed_app([Placed::default(), Placed::default()]);
    app.world_mut()
        .entity_mut(entities[1])
        .insert(Extra::default());
    let shown = |app: &App| {
        let index = app.world().resource::<DetailsIndex>();
        [
            index.group(Placed::type_path()).is_some(),
            index.group(Extra::type_path()).is_some(),
        ]
    };
    settle(&mut app);
    assert_eq!(shown(&app), [true, false]);

    select_all(&mut app, &entities[1..]);
    settle(&mut app);
    assert_eq!(shown(&app), [true, true]);

    let other = app.world_mut().spawn(Extra::default()).id();
    select_all(&mut app, &[other, entities[0]]);
    settle(&mut app);
    assert_eq!(shown(&app), [false, false]);
    assert_eq!(
        app.world().resource::<DetailsIndex>().empty,
        Some(EmptyState::NothingShared)
    );
}

#[test]
fn different_texts_show_a_hint_and_change_only_when_typed_into() {
    let (mut app, entities) = placed_app(["left", "right"].map(|name| Placed {
        name: name.to_string(),
        ..Default::default()
    }));
    let input = field_widget(&mut app, "name");
    assert_eq!(input_text(&app, input), "");
    assert_eq!(app.world().get::<Placeholder>(input).unwrap().text, "Mixed");
    let names = |app: &App| {
        let placed = all(app, &entities).into_iter();
        placed.map(|placed| placed.name).collect::<Vec<_>>()
    };
    assert_eq!(names(&app), ["left", "right"]);

    type_text(&mut app, input, "right");
    settle(&mut app);
    assert_eq!(names(&app), ["right", "right"]);
    assert!(app.world().get::<Placeholder>(input).is_none());
}

#[test]
fn different_colors_keep_until_one_is_entered() {
    let red = Color::srgb(1.0, 0.0, 0.0);
    let (mut app, entities) = placed_app([Color::WHITE, red].map(|color| Placed {
        color,
        ..Default::default()
    }));
    let mut inputs = app
        .world_mut()
        .query_filtered::<(Entity, &InspectorField), With<EditableText>>();
    let mut inputs = inputs.iter(app.world());
    let input = inputs.find(|(_, field)| field.path == "color").unwrap().0;
    assert_eq!(input_text(&app, input), "");

    app.world_mut().trigger(FocusLost { entity: input });
    app.update();
    assert_eq!(all(&app, &entities)[0].color, Color::WHITE);

    type_text(&mut app, input, "#FF0000");
    app.world_mut().trigger(FocusLost { entity: input });
    settle(&mut app);
    for placed in all(&app, &entities) {
        assert_eq!(color_to_hex(placed.color), "#FF0000");
    }
    assert_eq!(input_text(&app, input), "#FF0000");
}

#[test]
fn a_choice_that_differs_highlights_nothing_and_can_be_made_for_all() {
    let (mut app, entities) = placed_app([Mode::Idle, Mode::Running].map(|mode| Placed {
        mode,
        ..Default::default()
    }));
    let segments = field_widget(&mut app, "mode");
    let children = app.world().get::<Children>(segments).unwrap();
    let children = children.iter().copied().collect::<Vec<_>>();
    for child in &children {
        let shown = app.world().get::<ButtonVariant>(*child);
        assert_eq!(shown, Some(&ButtonVariant::Normal));
    }
    assert_eq!(notes(&mut app), 1);

    app.world_mut().trigger(Activate {
        entity: children[1],
    });
    settle(&mut app);
    for placed in all(&app, &entities) {
        assert_eq!(placed.mode, Mode::Running);
    }
    assert_eq!(notes(&mut app), 0);
}

#[test]
fn a_checkbox_that_differs_has_a_note_until_it_is_clicked() {
    let (mut app, entities) = placed_app([true, false].map(|on| Placed {
        on,
        ..Default::default()
    }));
    assert_eq!(notes(&mut app), 1);
    let checkbox = field_widget(&mut app, "on");
    trigger_change(&mut app, checkbox, true);
    settle(&mut app);
    assert!(all(&app, &entities).iter().all(|placed| placed.on));
    assert_eq!(notes(&mut app), 0);
}

#[test]
fn a_list_change_is_made_on_each_entity_that_has_the_item() {
    let (mut app, entities) = placed_app([vec![1], vec![1, 2]].map(|list| Placed {
        list,
        ..Default::default()
    }));
    let mut change = |change: ItemChange| {
        app.world_mut().trigger(ItemEdit {
            entity: entities[1],
            source: InspectorSource::Local,
            component: Placed::type_path().to_string(),
            path: "list".to_string(),
            change,
            others: vec![entities[0]],
        });
        app.world_mut().flush();
        let placed = all(&app, &entities).into_iter();
        placed.map(|placed| placed.list).collect::<Vec<_>>()
    };
    assert_eq!(change(ItemChange::Add), [vec![1, 0], vec![1, 2, 0]]);
    assert_eq!(
        change(ItemChange::Remove(ItemKey::Index(2))),
        [vec![1, 0], vec![1, 2]]
    );
}

#[test]
fn an_entity_that_went_away_does_not_stop_an_edit() {
    let (mut app, entities) = placed_app([Placed::default(), Placed::default()]);
    app.world_mut().despawn(entities[0]);
    let input = field_widget(&mut app, "at.y");
    trigger_change(&mut app, input, 4.0_f32);
    settle(&mut app);
    assert_eq!(all(&app, &entities[1..])[0].at.y, 4.0);
}

#[test]
fn compared_fields_say_what_differs() {
    let field = |path: &str, value: FieldValue| FieldEntry {
        path: path.to_string(),
        value,
        ..FieldEntry::text(path, String::new())
    };
    let turn = |x: f64| FieldValue::Rotation(DVec3::new(x, 0.0, 0.0));
    let mut fields = vec![
        field("same", int(1)),
        field("other", int(1)),
        field("turn", turn(1.0)),
        field("gone", int(1)),
    ];
    let mut others = vec![
        field("same", int(1)),
        field("other", int(2)),
        field("turn", turn(2.0)),
    ];
    fields[0].mark = FieldMark::Default;
    others[0].mark = FieldMark::Set;
    compare_fields(&mut fields, &others);
    let mixed = fields.iter().map(|field| field.mixed).collect::<Vec<_>>();
    assert_eq!(
        mixed,
        [
            FieldMixed::No,
            FieldMixed::Yes,
            FieldMixed::Angles(BVec3::new(true, false, false)),
            FieldMixed::Yes,
        ]
    );
    assert_eq!(fields[0].mark, FieldMark::Set);
}
