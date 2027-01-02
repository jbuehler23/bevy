use super::*;
use crate::details_panel::{
    marks::reset_tooltip, rows::FieldName, sync::InspectorDetailsName, ticks::name_color,
    ComponentNote, ComponentNotes,
};
use bevy_ui_widgets::Tooltip;

fn is_marked(app: &mut App) -> bool {
    let has_tooltip = app
        .world_mut()
        .query_filtered::<(), (With<Tooltip>, With<InspectorDetailsName>)>()
        .iter(app.world())
        .next()
        .is_some();
    let color = name_color(app.world(), Subject::type_path()).unwrap();
    assert_eq!(color == tokens::TEXT_CHANGED, has_tooltip, "{color:?}");
    has_tooltip
}

#[test]
fn the_name_of_a_component_with_a_note_has_another_color_and_a_tooltip() {
    let mut app = test_app();
    app.world_mut().spawn((InspectorUi, InspectorDetailsBody));
    let entities = [(); 2].map(|()| app.world_mut().spawn(Subject::default()).id());
    let selected = InspectableEntity::new(entities[0], InspectorSource::Local);
    select(&mut app, Some(selected.clone()));
    app.update();
    let key = ComponentKey::of(app.world(), app.world().component_id::<Subject>().unwrap());
    let group = app.world().resource::<DetailsIndex>().group(&key.0);
    assert!(!is_marked(&mut app));

    let note = ComponentNote {
        text: "Changed".into(),
        description: "scale".into(),
        fields: Vec::new(),
    };
    app.insert_resource(ComponentNotes {
        entity: Some(selected.clone()),
        notes: [(key.clone(), note)].into_iter().collect(),
        ..Default::default()
    });
    app.world_mut()
        .resource_mut::<DetailsPanelSync>()
        .set_dirty();
    app.update();
    assert!(is_marked(&mut app));
    let index = app.world().resource::<DetailsIndex>();
    assert_eq!(index.group(&key.0), group);

    let other = InspectableEntity::new(entities[1], InspectorSource::Local);
    select(&mut app, Some(other));
    app.update();
    assert!(!is_marked(&mut app));

    select(&mut app, Some(selected));
    app.update();
    assert!(is_marked(&mut app));
    app.insert_resource(ComponentNotes::default());
    app.world_mut()
        .resource_mut::<DetailsPanelSync>()
        .set_dirty();
    app.update();
    assert!(!is_marked(&mut app));
}

fn colored_fields(app: &mut App) -> Vec<String> {
    let mut names = app.world_mut().query::<(&FieldName, &ThemeTextColor)>();
    let names = names.iter(app.world());
    let mut fields: Vec<_> = names
        .filter(|(_, color)| color.0 == tokens::TEXT_CHANGED)
        .map(|(name, _)| name.1.clone())
        .collect();
    fields.sort();
    fields
}

#[test]
fn the_names_of_changed_fields_and_their_blocks_have_another_color() {
    let mut app = test_app();
    inspect(&mut app, Subject::default());
    let selection = app.world().resource::<DetailsIndex>().selection.clone();
    let key = ComponentKey::of(app.world(), app.world().component_id::<Subject>().unwrap());
    let all = app
        .world_mut()
        .query::<&FieldName>()
        .iter(app.world())
        .count();
    let mut show = |fields: &[&str]| {
        let note = ComponentNote {
            fields: fields.iter().map(ToString::to_string).collect(),
            ..Default::default()
        };
        app.insert_resource(ComponentNotes {
            entity: selection.clone(),
            notes: [(key.clone(), note)].into_iter().collect(),
            ..Default::default()
        });
        app.world_mut()
            .resource_mut::<DetailsPanelSync>()
            .set_dirty();
        app.update();
        colored_fields(&mut app)
    };
    assert!(show(&[]).is_empty());
    assert_eq!(show(&["scale"]), ["scale"]);
    assert_eq!(show(&["nested.depth"]), ["nested", "nested.depth"]);
    assert_eq!(show(&["nest", "scal"]), [] as [&str; 0]);
    assert_eq!(show(&[""]).len(), all);
    assert!(show(&[]).is_empty());
}

#[test]
fn the_reset_tooltip_names_the_value_that_the_notes_give() {
    let mut app = test_app();
    inspect(&mut app, Subject::default());
    let entity = app.world().resource::<DetailsIndex>().selection.clone();
    let label = |app: &App| {
        let parts = reset_tooltip(Entity::PLACEHOLDER, app.world());
        parts.label.unwrap().to_string()
    };
    assert_eq!(label(&app), "Reset to default");
    let notes = ComponentNotes {
        entity,
        reset_to: Some("the value in a.bsn".into()),
        ..Default::default()
    };
    app.insert_resource(notes.clone());
    assert_eq!(label(&app), "Reset to the value in a.bsn");
    app.insert_resource(ComponentNotes {
        entity: None,
        ..notes
    });
    assert_eq!(label(&app), "Reset to default");
}
