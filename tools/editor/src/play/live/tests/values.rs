use super::*;
use bevy::platform::collections::HashMap;

#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component, Default)]
struct Odd {
    limit: Option<f32>,
    count: Option<u8>,
    gain: f32,
    wide: f64,
    text: String,
    letter: char,
    big: u64,
    small: i64,
    pair: (f32, u8),
    twice: Option<Option<u8>>,
    wrapped: Option<Wrap<f32>>,
    list: Vec<Inner>,
    limits: Vec<Option<f32>>,
    map: HashMap<String, f32>,
    array: [i32; 3],
    shape: Shape,
    inner: Inner,
    color: Color,
    rot: Quat,
    time: Duration,
    wrap: Wrap<f32>,
}

#[derive(Reflect, Clone, Debug, Default)]
#[reflect(Default)]
struct Wrap<T: Default>(T);

#[derive(Reflect, Clone, Debug, Default)]
#[reflect(Default)]
struct Inner {
    a: f32,
    #[reflect(skip_serializing)]
    hidden: u8,
    b: (u8, u8),
}

#[derive(Reflect, Clone, Debug, Default)]
#[reflect(Default)]
enum Shape {
    #[default]
    None,
    Ball(f32),
    Box {
        x: f32,
        y: Option<f32>,
    },
    Two(f32, String),
}

impl Default for Odd {
    fn default() -> Self {
        Self {
            limit: Some(1.0),
            count: Some(1),
            gain: 1.0,
            wide: 1.0,
            text: "a".into(),
            letter: 'a',
            big: 1,
            small: 1,
            pair: (1.0, 1),
            twice: Some(Some(5)),
            wrapped: Some(Wrap(1.0)),
            list: vec![Inner::default(), Inner::default()],
            limits: vec![Some(1.0)],
            map: HashMap::default(),
            array: [1, 2, 3],
            shape: Shape::None,
            inner: Inner::default(),
            color: Color::WHITE,
            rot: Quat::IDENTITY,
            time: Duration::from_secs(1),
            wrap: Wrap(1.0),
        }
    }
}

const ODD: &str = "#Odd Odd Spring Children [ #Lamp Spring ]";

fn reload(live: &Live) -> Odd {
    let text = live.text();
    let mut again = Live::with(&[("room.bsn", &text)], &["room.bsn"]);
    again.start("room.bsn", 1, |_| {});
    let odd = again.in_game("Odd")[0];
    again.game.world().get::<Odd>(odd).unwrap().clone()
}

fn text(value: &Odd) -> String {
    format!("{value:?}")
}

type Change = fn(&mut Odd);

fn check(changes: &[(&str, &str, Change)]) {
    let mut live = Live::with(&[("room.bsn", ODD)], &["room.bsn"]);
    live.play("room.bsn", 1);
    let odd = live.in_game("Odd")[0];
    live.select(odd);
    let before = live.values();
    let start = text(&Odd::default());
    for (field, reason, change) in changes {
        let mut value = Odd::default();
        change(&mut value);
        live.change::<Odd>(odd, |odd| *odd = value.clone());
        let written = live.write("Odd");
        match reason.is_empty() {
            true => {
                assert_eq!(written, Ok(()), "{value:?}");
                assert_eq!(text(&reload(&live)), text(&value));
                let root = active_scene(live.world()).unwrap();
                undo_scene_edit(live.editor.world_mut(), root).unwrap();
                live.editor.update();
            }
            false => {
                let problem = written.unwrap_err();
                let found = live.differences("Odd");
                let [(path, note, why)] = &*found else {
                    panic!("{value:?}\n{found:?}");
                };
                assert_eq!((&**path, &**note), (*field, "Not writable"));
                assert!(why.contains(reason) && problem.contains(why), "{problem}");
            }
        }
        assert_eq!(live.revert("Odd"), Ok(()), "{value:?}");
        live.wait("the values of the scene", |live| {
            text(live.game.world().get::<Odd>(odd).unwrap()) == start
        });
        live.wait("the answer", |live| live.values() == before);
    }
}

#[test]
fn values_with_a_text_are_read_again_as_they_were() {
    check(&[
        ("", "", |odd| odd.count = None),
        ("", "", |odd| odd.gain = 1.0e-45),
        ("", "", |odd| odd.gain = f32::MAX),
        ("", "", |odd| odd.gain = -0.1),
        ("", "", |odd| odd.wide = 0.1 + 0.2),
        ("", "", |odd| odd.wide = 1.0e300),
        ("", "", |odd| {
            odd.text = "a\"b\\c\n\t\r\0 \u{7f}\u{e9}'{}".into();
        }),
        ("", "", |odd| odd.text = "\"# r#\"x\"#".into()),
        ("", "", |odd| odd.text = String::new()),
        ("", "", |odd| odd.big = u64::MAX),
        ("", "", |odd| odd.small = i64::MIN),
        ("", "", |odd| odd.array[1] = -7),
        ("", "", |odd| odd.shape = Shape::Ball(0.7)),
        ("", "", |odd| odd.shape = Shape::Two(0.2, "q\"".into())),
        ("", "", |odd| odd.inner.a = 0.9),
        ("", "", |odd| odd.color = Color::srgba(0.1, 0.2, 0.3, 0.4)),
        ("", "", |odd| odd.color = Color::hsl(10.0, 0.2, 0.3)),
        ("", "", |odd| odd.rot = Quat::from_rotation_x(0.3)),
        ("", "", |odd| odd.limit = Some(2.0)),
        ("", "", |odd| odd.limits.push(Some(2.0))),
    ]);
}

#[test]
fn values_that_are_not_certain_or_have_no_text_can_only_be_reverted() {
    check(&[
        ("limit", "more than one thing", |odd| {
            odd.limit = Some(f32::INFINITY);
        }),
        ("limit", "more than one thing", |odd| {
            odd.limit = Some(f32::NAN);
        }),
        ("limit", "more than one thing", |odd| odd.limit = None),
        ("gain", "not a finite number", |odd| {
            odd.gain = f32::INFINITY;
        }),
        ("gain", "not a finite number", |odd| odd.gain = f32::NAN),
        ("twice", "more than one thing", |odd| odd.twice = Some(None)),
        ("twice", "more than one thing", |odd| odd.twice = None),
        ("wrapped", "more than one thing", |odd| {
            odd.wrapped = Some(Wrap(f32::NAN));
        }),
        ("limits", "more than one thing", |odd| odd.limits.push(None)),
        ("shape", "not a finite number", |odd| {
            odd.shape = Shape::Ball(f32::INFINITY);
        }),
        ("shape", "more than one thing", |odd| {
            odd.shape = Shape::Box { x: 1.0, y: None };
        }),
        ("shape", "more than one thing", |odd| {
            let y = Some(f32::NEG_INFINITY);
            odd.shape = Shape::Box { x: 1.0, y };
        }),
        ("rot.x", "not a finite number", |odd| odd.rot.x = f32::NAN),
        ("list", "all of its fields", |odd| odd.list.truncate(1)),
        ("letter", "`char`", |odd| odd.letter = '\''),
        ("pair", "A tuple", |odd| odd.pair = (0.3, 9)),
        ("inner.b", "A tuple", |odd| odd.inner.b = (3, 4)),
        ("time", "`Duration`", |odd| {
            odd.time = Duration::from_millis(1500);
        }),
        ("map", "A map", |odd| {
            odd.map.insert("k".into(), 1.0);
        }),
        ("wrap.0", "with parameters", |odd| odd.wrap = Wrap(4.4)),
    ]);
}

#[derive(Component, Reflect, Clone, Debug, Default)]
#[reflect(Component, Default)]
struct Tree {
    rule: Rule,
    weight: f32,
}

#[derive(Reflect, Clone, Debug, Default)]
#[reflect(Default)]
enum Rule {
    #[default]
    Never,
    All(Vec<Rule>),
    Any(Vec<Rule>),
    Not(Vec<Rule>),
    Then(Vec<Rule>),
    Else(Vec<Rule>),
    Near(f32),
}

#[test]
fn a_type_that_contains_itself_is_compared_in_time() {
    let room = "#Odd Spring Tree Children [ #Lamp Spring ]";
    let mut live = Live::with(&[("room.bsn", room)], &["room.bsn"]);
    live.play("room.bsn", 1);
    let odd = live.in_game("Odd")[0];
    live.select(odd);
    live.change::<Tree>(odd, |tree| tree.rule = Rule::All(vec![Rule::Near(1.0)]));
    let started = Instant::now();
    live.compare("Tree");
    assert!(started.elapsed() < Duration::from_secs(1));
    live.write("Tree").unwrap();
    assert!(live.text().contains("Rule::Near(1.0)"));
}

#[test]
fn a_value_that_lacks_a_part_is_not_compared() {
    let mut live = Live::with(&[("room.bsn", ODD)], &["room.bsn"]);
    live.play("room.bsn", 1);
    let odd = live.in_game("Odd")[0];
    live.select(odd);
    let mut component = live.values().get(Odd::type_path()).unwrap().clone();
    let list = &mut component.value.as_mut().unwrap()["list"][0];
    list.as_object_mut().unwrap().remove("a").unwrap();
    let world = live.world();
    let found = live.in_scene(0);
    let launch = world.resource::<Play>().launch.as_ref().unwrap();
    let origin = game(world).get::<SceneOrigin>(odd).unwrap();
    let played = launch.played.at_start(world, found, origin, true).unwrap();
    let types = launch.types.as_deref();
    let compared = compare(world, found, &component, types, &played).unwrap();
    assert!(compared.differences.is_empty());
    let mut left_out = compared.left_out.iter().filter(|(path, _)| path == "list");
    assert_eq!(left_out.next().unwrap().1, "The game does not send it");
}
