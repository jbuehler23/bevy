use super::*;
use bevy_operations::menu::OperationContextMenu;

use crate::{DetailsGroup, InspectorDetails};

#[test]
fn an_entity_can_replace_its_details() {
    let mut app = test_app();
    app.register_type::<Subject>();
    let value = Subject {
        scale: 2.0,
        ..Default::default()
    };
    let fields = {
        let registry = app.world().resource::<AppTypeRegistry>().read();
        field_entries(&value, &registry)
    };
    let details = InspectorDetails(vec![DetailsGroup {
        key: Subject::type_path().into(),
        name: "Subject".into(),
        fields: fields.clone(),
    }]);
    let entity = app.world_mut().spawn((details, Subject::default())).id();
    let selection = Some(InspectableEntity::new(entity, InspectorSource::Local));
    let components =
        inspect_components(app.world(), selection, true, &DetailsShownItems::default());
    assert_eq!(components.len(), 1);
    assert_eq!(components[0].fields, fields);

    edit(
        &mut app,
        entity,
        "scale",
        FieldValue::Number(NumericValue::F32(3.0)),
    );
    assert_eq!(app.world().get::<Subject>(entity).unwrap().scale, 0.0);
}

#[test]
fn a_field_can_be_written_into_a_value() {
    let registry = AppTypeRegistry::default();
    let registry = registry.read();
    let mut subject = Subject::default();
    let number = FieldValue::Number(NumericValue::F32(3.0));
    assert!(write_field(&mut subject, "scale", &number, &registry, None));
    assert_eq!(subject.scale, 3.0);
    assert!(!write_field(&mut subject, "name", &number, &registry, None));
    assert!(!write_field(&mut subject, "gone", &number, &registry, None));
}

#[test]
fn component_headers_have_a_menu_for_the_selected_entity() {
    let mut app = test_app();
    app.world_mut().spawn((InspectorUi, InspectorDetailsBody));
    let entities = [(); 2].map(|()| app.world_mut().spawn(Subject::default()).id());
    for entity in entities {
        let selected = InspectableEntity::new(entity, InspectorSource::Local);
        select(&mut app, Some(selected));
        app.update();
        let mut menus = app.world_mut().query::<&OperationContextMenu>();
        let key = ComponentKey::of(app.world(), app.world().component_id::<Subject>().unwrap());
        let menu = menus
            .iter(app.world())
            .find(|menu| menu.args.get::<String>("component").map(String::as_str) == Some(&*key.0))
            .unwrap();
        assert_eq!(menu.context, COMPONENT_CONTEXT_MENU);
        assert_eq!(menu.args.get::<Entity>("entity"), Some(&entity));
    }
}
