use super::*;
use crate::details_panel::{ComponentNote, ComponentNotes};
use bevy_ui::Display;

fn shown_notes(app: &mut App) -> Vec<String> {
    let mut texts = app.world_mut().query::<(&Text, &Node)>();
    texts
        .iter(app.world())
        .filter(|(text, node)| text.0.starts_with("Changed") && node.display != Display::None)
        .map(|(text, _)| text.0.clone())
        .collect()
}

#[test]
fn a_component_header_shows_the_note_of_the_selected_entity() {
    let mut app = test_app();
    app.world_mut().spawn((InspectorUi, InspectorDetailsBody));
    let entities = [(); 2].map(|()| app.world_mut().spawn(Subject::default()).id());
    let selected = InspectableEntity::new(entities[0], InspectorSource::Local);
    select(&mut app, Some(selected.clone()));
    app.update();
    let key = ComponentKey::of(app.world(), app.world().component_id::<Subject>().unwrap());
    let group = app.world().resource::<DetailsIndex>().group(&key.0);
    assert!(shown_notes(&mut app).is_empty());

    for text in ["Changed", "Changed again"] {
        let note = ComponentNote {
            text: text.into(),
            description: "scale".into(),
        };
        app.insert_resource(ComponentNotes {
            entity: Some(selected.clone()),
            notes: [(key.clone(), note)].into_iter().collect(),
        });
        app.world_mut()
            .resource_mut::<DetailsPanelSync>()
            .set_dirty();
        app.update();
        assert_eq!(shown_notes(&mut app), [text]);
    }
    let index = app.world().resource::<DetailsIndex>();
    assert_eq!(index.group(&key.0), group);

    let other = InspectableEntity::new(entities[1], InspectorSource::Local);
    select(&mut app, Some(other));
    app.update();
    assert!(shown_notes(&mut app).is_empty());

    select(&mut app, Some(selected));
    app.update();
    assert_eq!(shown_notes(&mut app), ["Changed again"]);
    app.insert_resource(ComponentNotes::default());
    app.world_mut()
        .resource_mut::<DetailsPanelSync>()
        .set_dirty();
    app.update();
    assert!(shown_notes(&mut app).is_empty());
}
