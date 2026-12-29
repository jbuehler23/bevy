use super::*;
use bevy_bsn::{
    parse_stream::{ParseStream, MAX_NESTING},
    span::Span,
    types::BsnRoot,
};

fn own<C: Reflect>() -> SceneComponent {
    SceneComponent::Own(TypeId::of::<C>())
}

fn parse(text: &str) -> BsnRoot {
    ParseStream::from(Span::from(text)).parse().unwrap()
}

#[test]
fn a_component_before_a_path_with_leading_colons_can_be_changed() {
    let mut fixture = Fixture::new(&[]);
    let mut changed = |text: &str, change: fn(&mut World, Entity)| {
        let root = fixture.open(text);
        change(fixture.world(), root);
        let text = fixture.text(root);
        assert_eq!(parse(&text).0.entries.len(), 3, "{text}");
        text
    };
    let reset = changed("#A Pair(3) ::game::Patrol { speed: 1.0 }", |world, root| {
        assert_eq!(
            reset_scene_field(world, root, &own::<Pair>(), "0"),
            Ok(true)
        );
    });
    assert_eq!(reset, "#A\nPair\ngame::Patrol { speed: 1.0 }\n");
    changed(
        "#A ::bevy_ecs::hierarchy::Children [ #B ]",
        |world, root| {
            assert_eq!(add_scene_component(world, root, &own::<Pair>()), Ok(true));
        },
    );
    changed("#A Mood::Calm Pair(1) ::game::Patrol", |world, root| {
        assert_eq!(
            remove_scene_component(world, root, &own::<Pair>()),
            Ok(true)
        );
    });
}

#[test]
fn an_edit_that_nests_too_deep_is_taken_back() {
    let mut world = World::new();
    let root = open_scene(&mut world, "#A").unwrap();
    let mut parent = root;
    let mut last = scene_text(&world, root).unwrap().unwrap();
    let refused = (0..=MAX_NESTING).find_map(|_| {
        let edit = edit_scene(&mut world, root, SceneEdit::new("Paste"), |world| {
            let list = children_list(world, parent).ok_or("no list")?;
            let place = ScenePlace {
                parent,
                list,
                index: 0,
            };
            paste_scene_text(world, "#C", place).map_err(|error| error.to_string())
        });
        let text = scene_text(&world, root).unwrap().unwrap();
        match edit {
            Ok(entity) => parent = entity,
            Err(error) => {
                assert_eq!(text, last);
                return Some(error);
            }
        }
        last = text;
        None
    });
    assert!(refused.unwrap().starts_with("The scene could not be saved"));
    assert!(open_scene(&mut world, &last).is_ok());
}

#[test]
fn an_edit_without_a_text_is_taken_back() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open("#A Pair(1) Children [ #B ]");
    let text = fixture.text(root);
    let break_name = |world: &mut World| {
        let mut node = world.get_mut::<SceneNode>(root).unwrap();
        for entry in &mut node.entries {
            if let BsnEntry::Name(name) = &mut entry.node {
                *name = "not a name".into();
            }
        }
        Ok::<_, EditSceneError>(())
    };
    let edited = edit_scene(fixture.world(), root, SceneEdit::new("Break"), break_name);
    assert!(matches!(edited, Err(EditSceneError::Refused(_))));
    assert_eq!(fixture.text(root), text);
    assert_eq!(
        fixture.world().get::<SceneHistory>(root).unwrap().steps().1,
        0
    );

    let kept = edit_scene(fixture.world(), root, SceneEdit::new("Outer"), |world| {
        rename_scene_entity(world, root, "Z").map_err(|error| error.to_string())?;
        let inner = edit_scene(world, root, SceneEdit::new("Inner"), break_name);
        assert!(inner.is_err());
        Ok::<_, String>(())
    });
    assert_eq!(kept, Ok(()));
    assert_eq!(fixture.text(root), text.replace("#A", "#Z"));
}

#[test]
fn a_value_set_before_the_include_is_loaded_is_written() {
    let mut fixture = Fixture::new(&[("base.bsn", "Pair(5, 5.0)")]);
    let root = open_scene(fixture.world(), ":\"base.bsn\" #A").unwrap();
    fixture.world().entity_mut(root).insert(PreviewScene);
    let set = set_scene_field(fixture.world(), root, &own::<Pair>(), "0", |value| {
        value.try_downcast_mut::<Pair>().unwrap().0 = 0;
    });
    assert_eq!(set, Ok(true));
    fixture.update();
    assert_eq!(fixture.get::<Pair>("A"), Some(Pair(0, 5.0)));
    let set = set_scene_field(fixture.world(), root, &own::<Pair>(), "1", |value| {
        value.try_downcast_mut::<Pair>().unwrap().1 = 5.0;
    });
    assert_eq!(set, Ok(false));
}
