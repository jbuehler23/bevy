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

#[derive(Component, Reflect, Default, Clone, PartialEq, Debug)]
#[reflect(Component, Default)]
struct Holder<T: Reflect + TypePath + Default>(T, u32);

#[derive(Component, Reflect, Clone, PartialEq, Debug)]
#[reflect(Component, Default)]
struct Unset {
    a: f32,
    b: f32,
}

impl Default for Unset {
    fn default() -> Self {
        Self {
            a: f32::NAN,
            b: 1.0,
        }
    }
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
fn a_type_with_parameters_that_are_not_named_cannot_be_written() {
    let mut fixture = Fixture::new(&[]);
    fixture.app.register_type::<Holder<u32>>();
    fixture.app.register_type::<Holder<[u32; 2]>>();
    let root = fixture.open("#A");
    let edited = fixture.edit::<Holder<u32>>("A", |holder| holder.1 = 4);
    assert_eq!(edited, Ok(true));
    assert_eq!(fixture.text(root), "#A\nHolder<u32>(0, 4)\n");
    remove_scene_component(fixture.world(), root, &own::<Holder<u32>>()).unwrap();
    let edited = fixture.edit::<Holder<[u32; 2]>>("A", |holder| holder.1 = 4);
    assert!(matches!(edited, Err(EditSceneError::Unwritable(_))));
    let added = add_scene_component(fixture.world(), root, &own::<Holder<[u32; 2]>>());
    assert!(matches!(added, Err(EditSceneError::Unwritable(_))));
    assert_eq!(fixture.text(root), "#A\n");
}

#[test]
fn a_default_that_is_not_a_number_is_not_a_change() {
    let mut fixture = Fixture::new(&[]);
    fixture.app.register_type::<Unset>();
    let root = fixture.open("#A Unset");
    assert_eq!(fixture.edit::<Unset>("A", |unset| unset.b = 4.0), Ok(true));
    assert_eq!(fixture.text(root), "#A\nUnset { b: 4.0 }\n");
}

#[test]
fn the_name_has_no_field_to_reset() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open("#A Pair(1)");
    let reset = reset_scene_field(fixture.world(), root, &own::<Name>(), "0");
    assert_eq!(reset, Err(EditSceneError::UnknownComponent));
}

#[test]
fn a_component_with_a_broken_entry_does_not_get_another() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open("#A Pair(1, \"x\")");
    let text = fixture.text(root);
    let edited = fixture.edit::<Pair>("A", |pair| pair.0 = 4);
    assert!(matches!(edited, Err(EditSceneError::Unusable(_))));
    let added = add_scene_component(fixture.world(), root, &own::<Pair>());
    assert!(matches!(added, Err(EditSceneError::Unusable(_))));
    assert_eq!(fixture.text(root), text);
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

#[test]
fn entities_are_listed_in_the_order_they_are_written() {
    let mut world = World::new();
    let text = "#A Children [ #B Children [ #C ] -- #D ] LikedBy [ #E -- #F Children [ #G ] ] Observers [ ] Children [ #H ]";
    let root = spawn_scene_text(&mut world, text).unwrap();
    let names = |world: &World, entity| {
        let entities = scene_entities(world, entity).into_iter();
        let names = entities.map(|entity| world.get::<SceneNode>(entity).unwrap().label());
        names.collect::<Vec<_>>().concat()
    };
    assert_eq!(names(&world, root), "ABCDEFGH");
    let first = entities_in_list(&world, root, 0)[0];
    assert_eq!(names(&world, first), "BC");
    assert_eq!(names(&world, Entity::PLACEHOLDER), "");
}

#[test]
fn a_component_from_an_included_scene_has_its_value() {
    let files = [
        ("base.bsn", ":\"deep.bsn\" Pair(5) Mood::Angry { level: 3 }"),
        ("deep.bsn", "Pair(1, 2.0)"),
    ];
    let mut fixture = Fixture::leaving_out(&files);
    let root = fixture.open(":\"base.bsn\" #A Pair(7) Children [ #B Pair(1) ]");
    let pair = included_component(fixture.world(), root, &own::<Pair>());
    let Some(ScenePart::Component(pair)) = pair else {
        panic!("there is a pair");
    };
    assert_eq!(pair.value().try_downcast_ref(), Some(&Pair(5, 2.0)));
    let mood = included_component(fixture.world(), root, &own::<Mood>());
    let Some(ScenePart::Component(mood)) = mood else {
        panic!("there is a mood");
    };
    let expected = Mood::Angry {
        level: 3,
        at: Spot::default(),
    };
    assert_eq!(mood.value().try_downcast_ref(), Some(&expected));
    let world = fixture.world();
    assert!(included_component(world, root, &own::<Stats>()).is_none());
    let child = entities_in_list(world, root, 0)[0];
    assert!(included_component(world, child, &own::<Pair>()).is_none());
}
