use super::*;

const OLD: &str = "#Village
Children [
    #Gate
    Stats { health: 1.0 }
    --
    #Well
    Children [
        #Bucket
    ]
    --
    #Tree
]
";

const NEW: &str = "// Changed elsewhere.
#Town
Children [
    #Well
    Children [
        #Rope
        --
        #Bucket
    ]
    --
    #Gate
    Stats { health: 2.0 }
]
";

fn update(fixture: &mut Fixture, root: Entity, text: &str) -> Result<(), OpenSceneError> {
    edit_scene(fixture.world(), root, SceneEdit::new("Update"), |world| {
        update_scene_text(world, root, text)
    })
}

#[test]
fn entities_with_the_same_place_and_name_stay_when_the_text_changes() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(OLD);
    let names = ["Gate", "Well", "Bucket"];
    let old = names.map(|name| (fixture.scene(name), fixture.preview(name)));
    update(&mut fixture, root, NEW).unwrap();
    fixture.update();
    assert_eq!(fixture.text(root), NEW);
    let new = names.map(|name| (fixture.scene(name), fixture.preview(name)));
    assert_eq!(new, old);
    assert_eq!(fixture.children("Town"), ["Well", "Gate"]);
    assert_eq!(fixture.get::<Stats>("Gate").unwrap().health, 2.0);
    let gate = fixture.world().get::<SceneNode>(new[0].0).unwrap();
    assert_eq!(gate.entries[0].location.unwrap().line, 11);

    undo_scene_edit(fixture.world(), root).unwrap();
    fixture.update();
    assert_eq!(fixture.text(root), OLD);
    assert_eq!(fixture.children("Village"), ["Gate", "Well", "Tree"]);
}

#[test]
fn text_that_is_not_a_scene_changes_nothing() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(OLD);
    let error = update(&mut fixture, root, "#Village\nStats { health }").unwrap_err();
    assert_eq!(error.location.line, 2);
    assert_eq!(fixture.text(root), OLD);
    let history = fixture.world().get::<SceneHistory>(root).unwrap();
    assert_eq!(history.undo_label(), None);
}
