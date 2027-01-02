use super::*;

const BASE: &str = r#"#Base
Stats {
    // Half of the usual.
    health: 0.5,
    armor: 3,
    home: Spot { x: 1.0, y: 2.0 },
}
Mood::Angry { level: 3 }
Children [
    #Cake
    Pair(1)
    --
    :"deep.bsn"
]
"#;

fn fixture() -> Fixture {
    Fixture::leaving_out(&[("base.bsn", BASE), ("deep.bsn", "#Deep Pair(9)")])
}

fn own<C: 'static>() -> SceneComponent {
    SceneComponent::Own(TypeId::of::<C>())
}

fn listed(world: &World, entity: Entity) -> Vec<(String, Option<String>, String)> {
    let changes = include_changes(world, entity).unwrap().into_iter();
    changes
        .map(|change| (change.path, change.old, change.new))
        .collect()
}

fn change(path: &str, old: Option<&str>, new: &str) -> (String, Option<String>, String) {
    (path.into(), old.map(Into::into), new.into())
}

#[test]
fn written_values_are_changes_of_the_included_scene() {
    let mut fixture = fixture();
    let root = fixture.open(
        ":\"base.bsn\" #A Stats { armor: 7, home: Spot { y: 4.0 } } Mood::Calm Pair(1, 2.0) \
         Children [ #Own ]",
    );
    let world = fixture.world();
    assert_eq!(
        listed(world, root),
        [
            change("armor", Some("3"), "7"),
            change("home.y", Some("2.0"), "4.0"),
            change(
                "",
                Some("Mood::Angry { level: 3, at: Spot { x: 0.0, y: 0.0 } }"),
                "Mood::Calm"
            ),
            change("", None, "Pair(1, 2.0)"),
        ]
    );
    let own = entities_in_list(world, root, 0)[0];
    assert_eq!(include_changes(world, own), None);
}

#[test]
fn a_missing_included_scene_has_no_known_changes() {
    let mut fixture = fixture();
    let root = fixture.open(":\"gone.bsn\" #A Pair(1)");
    assert_eq!(include_changes(fixture.world(), root), None);
    let path = "gone.bsn".to_string();
    let result = unpack_scene(fixture.world(), root);
    assert_eq!(result, Err(UnpackError::NotLoaded(path)));
    assert_eq!(fixture.text(root), ":\"gone.bsn\"\n#A\nPair(1)\n");
}

#[test]
fn components_of_the_included_scene_are_listed_until_they_are_written() {
    let mut fixture = fixture();
    let root = fixture.open(":\"base.bsn\" #A Mood::Calm");
    let types = |world: &World| {
        let parts = included_parts(world, root).into_iter();
        let types = parts.map(|part| match part {
            ScenePart::Component(part) => part.component,
            _ => panic!("the types are those of the app"),
        });
        types.collect::<Vec<_>>()
    };
    assert_eq!(types(fixture.world()), [TypeId::of::<Stats>()]);
    fixture.edit::<Stats>("A", |stats| stats.armor = 9).unwrap();
    assert_eq!(types(fixture.world()), []);
    assert_eq!(
        fixture.text(root),
        ":\"base.bsn\"\n#A\nMood::Calm\nStats { armor: 9 }\n"
    );
}

#[test]
fn a_reset_gives_back_the_value_of_the_included_scene() {
    let mut fixture = fixture();
    let root = fixture.open(":\"base.bsn\" #A Stats { armor: 7, health: 1.0 } Mood::Calm");
    let stats = own::<Stats>();
    let world = fixture.world();
    assert_eq!(reset_included_field(world, root, &stats, "armor"), Ok(true));
    assert_eq!(
        reset_included_field(world, root, &stats, "armor"),
        Ok(false)
    );
    assert_eq!(listed(world, root).len(), 2);
    assert_eq!(
        reset_included_field(world, root, &stats, "health"),
        Ok(true)
    );
    assert_eq!(
        reset_included_field(world, root, &own::<Mood>(), ""),
        Ok(true)
    );
    assert_eq!(fixture.text(root), ":\"base.bsn\"\n#A\n");
    fixture.update();
    assert_eq!(fixture.get::<Stats>("A").unwrap().armor, 3);
}

#[test]
fn a_change_is_copied_to_the_included_scene() {
    let mut fixture = fixture();
    let root =
        fixture.open(":\"base.bsn\" #A Stats { home: Spot { y: 4.0 } } Mood::Calm Pair(1, 2.0)");
    let file = open_scene(fixture.world(), BASE).unwrap();
    let world = fixture.world();
    for change in include_changes(world, root).unwrap() {
        let copied = copy_scene_field(world, root, file, &change.component, &change.path);
        assert_eq!(copied, Ok(true));
    }
    let expected = BASE
        .replace("y: 2.0", "y: 4.0")
        .replace("Mood::Angry { level: 3 }", "Mood::Calm\nPair(1, 2.0)");
    assert_eq!(fixture.text(file), expected);
}

#[test]
fn an_unpacked_scene_keeps_the_values_of_its_entity() {
    let mut fixture = fixture();
    let root = fixture.open(
        "#Room Children [ // The first.\n :\"base.bsn\" #A Stats { armor: 7 } game::Door \
         Children [ #Own ] ]",
    );
    let before = fixture.get::<Stats>("A");
    let entity = fixture.scene("A");
    let world = fixture.world();
    edit_scene(world, root, SceneEdit::new("Unpack"), |world| {
        unpack_scene(world, entity).map_err(|error| RefusedEdit(error.to_string()))
    })
    .unwrap();
    fixture.update();
    assert_eq!(
        fixture.text(root),
        r#"#Room
Children [
    // The first.
    #A
    Stats {
        // Half of the usual.
        health: 0.5,
        armor: 7,
        home: Spot { x: 1.0, y: 2.0 },
    }
    Mood::Angry { level: 3 }
    game::Door
    Children [
        #Cake
        Pair(1)
        --
        :"deep.bsn"
        --
        #Own
    ]
]
"#
    );
    assert_eq!(fixture.get::<Stats>("A"), before);
    assert_eq!(fixture.children("A").len(), 3);
    undo_scene_edit(fixture.world(), root).unwrap();
    fixture.update();
    assert!(fixture.text(root).contains(":\"base.bsn\""));
    assert_eq!(fixture.children("A").len(), 3);
    redo_scene_edit(fixture.world(), root).unwrap();
    fixture.update();
    assert_eq!(fixture.children("A").len(), 3);
    assert!(!fixture.text(root).contains("base.bsn"));
}

#[test]
fn an_unpacked_scene_without_a_name_takes_the_one_in_the_file() {
    let mut fixture =
        Fixture::leaving_out(&[("v.bsn", ":\"deep.bsn\" #V"), ("deep.bsn", "Pair(9)")]);
    let root = fixture.open(":\"v.bsn\"");
    unpack_scene(fixture.world(), root).unwrap();
    assert_eq!(fixture.text(root), ":\"deep.bsn\"\n#V\n");
}

#[test]
fn an_unpacked_scene_keeps_the_comments_of_its_entity() {
    let mut fixture = fixture();
    let root = fixture.open(
        "// One.\n:\"base.bsn\"\n// Two.\n#A\n// Three.\nStats {\n    // Four.\n    armor: 7,\n}\n\
         // Five.\nChildren [\n    // Six.\n    #Own\n]",
    );
    unpack_scene(fixture.world(), root).unwrap();
    let text = fixture.text(root);
    for comment in [
        "One",
        "Two",
        "Half of the usual",
        "Three",
        "Four",
        "Five",
        "Six",
    ] {
        assert_eq!(text.matches(&format!("// {comment}.")).count(), 1, "{text}");
    }
}
