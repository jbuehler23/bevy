//! A game whose types have other fields than those of the editor.

use super::*;

#[derive(Component, Reflect, Clone, PartialEq, Debug, Default)]
#[reflect(Component, Default)]
struct Lamp {
    power: f32,
    soft: bool,
    glow: Glow,
    bulb: Bulb,
}

#[derive(Reflect, Clone, PartialEq, Debug, Default)]
#[reflect(Default)]
enum Glow {
    #[default]
    Dim,
    Pulsing {
        rate: f32,
    },
}

#[derive(Reflect, Clone, PartialEq, Debug, Default)]
#[reflect(Default)]
struct Bulb {
    size: f32,
    tint: Vec3,
}

mod editor {
    use super::*;

    #[derive(Component, Reflect, Clone, PartialEq, Debug, Default)]
    #[reflect(Component, Default)]
    #[reflect(no_auto_register)]
    #[type_path = "editor::play::live::tests::builds"]
    pub struct Lamp {
        pub power: f32,
        pub glow: Glow,
        pub bulb: Bulb,
        pub warm: bool,
    }

    #[derive(Reflect, Clone, PartialEq, Debug, Default)]
    #[reflect(Default)]
    #[reflect(no_auto_register)]
    #[type_path = "editor::play::live::tests::builds"]
    pub enum Glow {
        #[default]
        Dim,
    }

    #[derive(Reflect, Clone, PartialEq, Debug, Default)]
    #[reflect(Default)]
    #[reflect(no_auto_register)]
    #[type_path = "editor::play::live::tests::builds"]
    pub struct Bulb {
        pub size: f32,
    }
}

const TEXT: &str =
    "#Hall\nLamp { power: 2.0, soft: true }\nSpring\nChildren [\n    #Lamp\n    Spring\n]\n";

fn play(text: &str) -> (Live, Entity) {
    let mut live = Live::with(&[("room.bsn", text)], &["room.bsn"]);
    live.editor.register_type::<editor::Lamp>();
    live.play("room.bsn", 1);
    let hall = live.in_game("Hall")[0];
    live.select(hall);
    (live, hall)
}

fn paths(live: &mut Live) -> Vec<String> {
    let differences = live.differences("Lamp").into_iter();
    differences.map(|(path, ..)| path).collect()
}

fn lamp(live: &Live, entity: Entity) -> Lamp {
    live.game.world().get::<Lamp>(entity).unwrap().clone()
}

#[test]
fn all_fields_of_the_game_are_compared_written_and_reverted() {
    let (mut live, hall) = play(TEXT);
    assert_eq!(Lamp::type_path(), editor::Lamp::type_path());
    assert_eq!(
        live.refusal("Lamp"),
        "The game has the same values as the scene"
    );
    live.change::<Lamp>(hall, |lamp| {
        lamp.power = 3.5;
        lamp.soft = false;
        lamp.glow = Glow::Pulsing { rate: 0.5 };
        lamp.bulb.tint.y = 4.0;
    });
    assert_eq!(paths(&mut live), ["power", "soft", "glow", "bulb.tint.y"]);
    live.write("Lamp").unwrap();
    let tuned = lamp(&live, hall);
    assert!(live.refusal("Lamp").contains("the same values"));
    live.update();
    let scene = live.in_scene(0);
    let drawn = preview_of(live.world(), scene).unwrap();
    let drawn = live.world().get::<editor::Lamp>(drawn).unwrap();
    assert_eq!(drawn.power, 3.5);

    let text = live.text();
    let (mut again, hall_again) = play(&text);
    assert_eq!(lamp(&again, hall_again), tuned);
    assert_eq!(paths(&mut again), [""; 0]);

    let root = active_scene(live.world()).unwrap();
    undo_scene_edit(live.editor.world_mut(), root).unwrap();
    assert_eq!(live.text(), TEXT);
    live.update();
    live.revert("Lamp").unwrap();
    live.wait("the values of the scene", |live| {
        lamp(live, hall)
            == Lamp {
                power: 2.0,
                soft: true,
                ..Lamp::default()
            }
    });
}

#[test]
fn a_field_that_only_the_game_has_is_set() {
    let (mut live, hall) = play(TEXT);
    let value = json!({ "power": 7.0, "soft": false, "glow": { "Pulsing": { "rate": 2.0 } } });
    let args = OperationArgs::new()
        .with("component", "Lamp".to_owned())
        .with("value", OpaqueJson(Some(value)));
    live.run::<SetGameComponent>(args).unwrap();
    let expected = Lamp {
        power: 7.0,
        soft: false,
        glow: Glow::Pulsing { rate: 2.0 },
        ..Lamp::default()
    };
    live.wait("the new values", |live| lamp(live, hall) == expected);
    let args = OperationArgs::new()
        .with("component", "Lamp".to_owned())
        .with("value", OpaqueJson(Some(json!({ "warm": true }))));
    let problem = live.run::<SetGameComponent>(args).unwrap_err();
    assert!(problem.contains("warm"), "{problem}");
    assert_eq!(lamp(&live, hall), expected);
}

#[test]
fn rounding_in_the_game_is_not_a_difference() {
    let text = "#Hall\nTransform { translation: Vec3 { x: 1.9, y: 0.1, z: -1.38 } }\nMark(0.3)\nSpring\nChildren [\n    #Lamp\n    Spring\n]\n";
    let (mut live, hall) = play(text);
    live.change::<Transform>(hall, |transform| {
        transform.translation = Vec3::new(1.9000001, 0.1, -1.3800001);
        transform.rotation = Quat::from_xyzw(0.0, 1e-8, 0.0, 0.99999994);
    });
    live.change::<Mark>(hall, |mark| mark.0 = 0.30000004);
    for component in ["Transform", "Mark"] {
        assert_eq!(
            live.refusal(component),
            "The game has the same values as the scene"
        );
    }
    live.change::<Transform>(hall, |transform| transform.translation.x = 1.9001);
    live.change::<Mark>(hall, |mark| mark.0 = 0.3001);
    for (component, path) in [("Transform", "translation.x"), ("Mark", "0")] {
        let found = live.differences(component);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!((&*found[0].0, &*found[0].1), (path, "Differs"));
    }
    live.write("Transform").unwrap();
    assert!(live.text().contains("x: 1.9001, y: 0.1, z: -1.38 }"));
    assert!(!live.text().contains("rotation"));
}
