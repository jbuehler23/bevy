use super::*;
use bevy_ecs::{lifecycle::HookContext, world::DeferredWorld};

#[derive(Component, Reflect, Default, Clone, PartialEq, Debug)]
#[reflect(Component, Default)]
#[component(on_insert = remove_pair)]
struct Rival(u32);

fn remove_pair(mut world: DeferredWorld, context: HookContext) {
    if world.get::<Rival>(context.entity).unwrap().0 > 5 {
        let mut commands = world.commands();
        commands.entity(context.entity).remove::<Pair>();
    }
}

#[derive(Component, Reflect, Default, Clone, PartialEq, Debug)]
#[reflect(Component, Default)]
#[component(on_insert = despawn)]
struct Brief;

fn despawn(mut world: DeferredWorld, context: HookContext) {
    world.commands().entity(context.entity).despawn();
}

#[test]
fn a_scene_that_includes_itself_is_a_problem_until_it_is_repaired() {
    for (files, cycle) in [
        (vec![("a.bsn", ":\"a.bsn\" Pair(1)")], "a.bsn -> a.bsn"),
        (
            vec![("a.bsn", ":\"b.bsn\" Pair(1)"), ("b.bsn", ":\"a.bsn\"")],
            "a.bsn -> b.bsn -> a.bsn",
        ),
        (
            vec![("a.bsn", ":\"b.bsn\""), ("b.bsn", ":\"b.bsn\"")],
            "b.bsn -> b.bsn",
        ),
    ] {
        let mut fixture = Fixture::new(&files);
        let root = fixture.open(":\"a.bsn\" #Root");
        let problems = fixture.world().get::<SceneProblems>(root).unwrap();
        let message = &problems.0[0].message;
        assert!(message.contains("includes itself"), "{message}");
        assert!(message.contains(cycle), "{message}");
        fixture.write("b.bsn", "Mood::Calm");
        fixture.write("a.bsn", "Pair(7)");
        assert_eq!(fixture.get::<Pair>("Root"), Some(Pair(7, 0.0)));
        assert!(fixture.world().get::<SceneProblems>(root).is_none());
    }
}

#[test]
fn an_entity_taken_out_of_the_preview_is_put_back() {
    let mut fixture = Fixture::new(&[]);
    fixture.open(SCENE);
    let bucket = fixture.preview("Bucket");
    fixture.world().entity_mut(bucket).remove::<ChildOf>();
    fixture.update();
    assert_eq!(fixture.children("Well"), ["Bucket"]);
    let well = fixture.preview("Well");
    fixture.world().despawn(well);
    fixture.update();
    assert_eq!(fixture.children("Village"), ["Gate", "Well"]);
    assert_eq!(fixture.children("Well"), ["Bucket"]);
}

#[test]
fn a_component_that_another_one_removed_comes_back() {
    let mut fixture = Fixture::new(&[]);
    fixture.app.register_type::<Rival>();
    fixture.open("#A Rival(1) Pair(2, 2.0) Children [ #B ]");
    fixture.edit::<Rival>("A", |rival| rival.0 = 9).unwrap();
    fixture.edit::<Rival>("A", |rival| rival.0 = 1).unwrap();
    assert_eq!(fixture.get::<Pair>("A"), Some(Pair(2, 2.0)));
    assert_eq!(fixture.children("A"), ["B"]);
}

#[test]
fn a_component_that_despawns_its_entity_is_left_out() {
    for text in [
        "#A Brief Pair(1)",
        "#A Pair(1) Brief Children [ #C ]",
        "#R Children [ #A Brief Pair(1) Children [ #C ] ]",
    ] {
        let mut fixture = Fixture::new(&[]);
        fixture.app.register_type::<Brief>();
        fixture.open(text);
        assert_eq!(fixture.get::<Pair>("A"), Some(Pair(1, 0.0)));
        assert!(fixture.get::<Brief>("A").is_none());
        let entity = fixture.scene("A");
        let problems = fixture.world().get::<SceneProblems>(entity).unwrap();
        assert_eq!(problems.0.len(), 1);
        assert!(problems.0[0].message.contains("despawned"));
    }

    let mut fixture = Fixture::new(&[]);
    fixture.app.register_type::<Brief>();
    let root = fixture.open("#A Pair(1)");
    let brief = SceneComponent::Own(TypeId::of::<Brief>());
    add_scene_component(fixture.world(), root, &brief).unwrap();
    fixture.update();
    fixture.edit::<Pair>("A", |pair| pair.0 = 3).unwrap();
    assert_eq!(fixture.get::<Pair>("A"), Some(Pair(3, 0.0)));
    assert_eq!(fixture.count::<PreviewOf>(), 1);
}

#[test]
fn an_included_scene_with_a_component_that_despawns_is_a_problem() {
    let mut fixture = Fixture::new(&[("base.bsn", "Brief")]);
    fixture.app.register_type::<Brief>();
    let root = fixture.open(":\"base.bsn\" #A Pair(1)");
    assert_eq!(fixture.get::<Pair>("A"), Some(Pair(1, 0.0)));
    let problems = fixture.world().get::<SceneProblems>(root).unwrap();
    assert_eq!(problems.0.len(), 1);
}
