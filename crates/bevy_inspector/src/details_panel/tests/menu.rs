use super::*;
use crate::{
    details_panel::{menu::type_path_of, CopyTypePath, InspectorDetailsMenuButton},
    ComponentIcon, ComponentIconsAppExt,
};
use bevy_clipboard::{Clipboard, ClipboardRead};
use bevy_feathers::display::SvgIcon;
use bevy_operations::{args::OperationArgs, operation::OperationOutcome, run::OperationsWorldExt};

fn subject() -> Subject {
    Subject {
        enabled: true,
        scale: 1.5,
        name: "hero".into(),
        nested: Nested { depth: 2 },
        values: vec![1, 2],
        mode: Mode::Running,
    }
}

fn below<C: Component>(app: &mut App, component: &str) -> Option<Entity> {
    let world = app.world_mut();
    let group = world.resource::<DetailsIndex>().group(component)?;
    let mut found = world.query_filtered::<Entity, With<C>>();
    let found: Vec<Entity> = found.iter(world).collect();
    found.into_iter().find(|entity| {
        let mut current = *entity;
        while let Some(child_of) = world.get::<ChildOf>(current) {
            current = child_of.parent();
            if current == group {
                return true;
            }
        }
        false
    })
}

#[test]
fn copying_the_type_path_puts_it_on_the_clipboard() {
    let mut app = test_app();
    app.init_resource::<Clipboard>();
    inspect(&mut app, subject());

    let key = Subject::type_path();
    assert_eq!(type_path_of(app.world(), key).as_deref(), Some(key));
    let args = OperationArgs::new().with("component", String::from(key));
    let outcome = app.world_mut().run_operation_with::<CopyTypePath>(args);
    assert_eq!(outcome.unwrap(), OperationOutcome::Finished);

    let ClipboardRead::Ready(Ok(text)) = app.world_mut().resource_mut::<Clipboard>().fetch_text()
    else {
        panic!("the clipboard holds no text");
    };
    assert_eq!(text, key);
}

#[cfg(feature = "remote")]
#[test]
fn a_remote_component_has_a_type_path_to_copy_without_its_type() {
    use crate::remote::{RemoteComponent, RemoteSource, RemoteValues};

    let mut app = test_app();
    let mut values = RemoteValues::default();
    values.components.push(RemoteComponent {
        type_path: "game::Spring".into(),
        value: None,
    });
    app.insert_resource(values);
    let source = InspectorSource::Remote(RemoteSource::localhost(1));
    let selection = InspectableEntity::new(Entity::PLACEHOLDER, source);
    app.world_mut().resource_mut::<DetailsIndex>().selection = Some(selection);

    let path = type_path_of(app.world(), "game::Spring");
    assert_eq!(path.as_deref(), Some("game::Spring"));
    assert!(type_path_of(app.world(), "game::Door").is_none());
}

#[test]
fn unreflected_components_have_no_type_path_to_copy() {
    let mut app = test_app();
    app.init_resource::<Clipboard>();
    inspect(&mut app, (subject(), Marker));

    let marker = ComponentKey::of(app.world(), app.world().component_id::<Marker>().unwrap());
    let args = OperationArgs::new().with("component", String::from(&*marker.0));
    let outcome = app.world_mut().run_operation_with::<CopyTypePath>(args);
    assert!(outcome.is_err());
}

#[test]
fn components_have_a_menu_button_and_the_entity_section_has_none() {
    let mut app = test_app();
    app.world_mut()
        .resource_mut::<DetailsCollapsed>()
        .by_default = CollapseState::Collapsed;
    inspect(&mut app, subject());

    let section = super::super::entity_section::SECTION_KEY;
    assert!(below::<InspectorDetailsMenuButton>(&mut app, Subject::type_path()).is_some());
    assert!(below::<InspectorDetailsMenuButton>(&mut app, section).is_none());
}

#[test]
fn a_component_with_an_icon_shows_it_in_the_header() {
    let mut app = test_app();
    inspect(&mut app, subject());
    let icons = |app: &mut App| {
        let mut icons = app.world_mut().query::<&SvgIcon>();
        icons.iter(app.world()).count()
    };
    let without = icons(&mut app);

    let mut app = test_app();
    app.register_component_icon::<Subject>(ComponentIcon::new(crate::icons::MESH));
    inspect(&mut app, subject());
    assert_eq!(icons(&mut app), without + 1);
}
