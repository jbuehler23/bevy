use super::{
    history::{random_change, Dice},
    *,
};
use bevy_bsn::{parse_stream::ParseStream, span::Span, types::BsnRoot};

const NUMBERS: &[&str] = &[
    "0",
    "-128",
    "9223372036854775808",
    "-170141183460469231731687303715884105728",
    "0x7f",
    "+5",
    "007",
    "-0.0",
    "0.1",
    "1.7976931348623157e308",
    "5e-324",
    "1E-3",
];
const STRINGS: &[&str] = &[
    r#""""#,
    r#""\"q\" \\n""#,
    r#""\n\r\t\0""#,
    r#""// no comment""#,
    r#""-- ] } )""#,
    "\"raw\nnew line\"",
];
const NAMES: &[&str] = &["A", "b", "_c", "Some", "None", "Children"];

struct RandomText {
    dice: Dice,
    text: String,
    comments: usize,
    names: usize,
}

impl RandomText {
    fn scene(seed: u64) -> Self {
        let mut random = Self {
            dice: Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15)),
            text: String::new(),
            comments: 0,
            names: 0,
        };
        random.token("");
        random.entity(0);
        random
    }

    fn token(&mut self, text: &str) {
        self.text.push_str(text);
        self.text.push(' ');
        while self.dice.roll(8) == 0 {
            self.comments += 1;
            let comment = match self.dice.roll(4) {
                0 => format!("//<{}>\n", self.comments),
                1 => format!("/*<{}>*/", self.comments),
                2 => format!("\n/*<{}> \n two */", self.comments),
                _ => format!("\n  //<{}> \" /*\n", self.comments),
            };
            self.text.push_str(&comment);
        }
    }

    fn pick(&mut self, items: &[&str]) {
        let item = items[self.dice.roll(items.len())];
        self.token(item);
    }

    fn list(&mut self, ends: [&str; 2], separator: &str, mut item: impl FnMut(&mut Self)) {
        self.token(ends[0]);
        for _ in 0..self.dice.roll(4) {
            item(self);
            self.token(separator);
        }
        self.token(ends[1]);
    }

    fn path(&mut self) {
        self.pick(NAMES);
        for _ in 0..self.dice.roll(3) {
            self.token("::");
            self.pick(NAMES);
        }
    }

    fn patch(&mut self, depth: usize) {
        if depth == 0 && self.dice.roll(8) == 0 {
            self.token("::");
        }
        self.path();
        match self.dice.roll(3) {
            0 => {}
            1 => self.list(["{", "}"], ",", |random| {
                random.pick(&["x", "y", "_w"]);
                random.token(":");
                random.value(depth + 1);
            }),
            _ => self.list(["(", ")"], ",", |random| random.value(depth + 1)),
        }
    }

    fn value(&mut self, depth: usize) {
        match self.dice.roll(if depth > 3 { 3 } else { 5 }) {
            0 => self.pick(NUMBERS),
            1 => self.pick(STRINGS),
            2 => self.token("true"),
            3 => self.patch(depth),
            _ => self.list(["[", "]"], ",", |random| random.value(depth + 1)),
        }
    }

    fn entity(&mut self, depth: usize) {
        for _ in 0..self.dice.roll(5) {
            match self.dice.roll(6) {
                0 => {
                    self.names += 1;
                    let name = format!("N{}", self.names);
                    self.token("#");
                    self.token(&name);
                }
                1 | 2 if depth < 3 => {
                    self.path();
                    self.list(["[", "]"], "--", |random| random.entity(depth + 1));
                }
                _ => self.patch(0),
            }
        }
    }
}

fn parse(text: &str) -> Result<BsnRoot, String> {
    let parsed = ParseStream::from(Span::from(text)).parse();
    parsed.map_err(|error| error.to_string())
}

#[test]
fn any_scene_is_printed_without_a_loss() {
    let mut count = 0;
    for seed in 1..=400 {
        let random = RandomText::scene(seed);
        let mut world = World::new();
        let Ok(root) = open_scene(&mut world, &random.text) else {
            continue;
        };
        count += 1;
        let printed = scene_text(&world, root).unwrap().unwrap();
        let again = parse(&printed).unwrap();
        assert_eq!(again, parse(&random.text).unwrap(), "{}", random.text);
        assert_eq!(again.to_text().unwrap(), printed);
        for comment in 1..=random.comments {
            let id = format!("<{comment}>");
            assert_eq!(printed.matches(&id).count(), 1, "{id} in {printed}");
        }
    }
    assert!(count > 200, "{count}");
}

/// The names, components and children in the preview of `entity`.
fn describe(world: &World, entity: Entity) -> String {
    let shown = world.entity(entity);
    let children = shown.get::<Children>().into_iter().flatten();
    let children = children.map(|child| describe(world, *child));
    let liked = shown.get::<LikedBy>().into_iter();
    let liked = liked.flat_map(|liked| liked.0.iter().map(|fan| describe(world, *fan)));
    format!(
        "{:?} {:?} {:?} {:?} {:?} liked {:?}",
        shown.get::<Name>(),
        shown.get::<Stats>(),
        shown.get::<Pair>(),
        shown.get::<Mood>(),
        children.collect::<Vec<_>>(),
        liked.collect::<Vec<_>>(),
    )
}

#[test]
fn a_preview_with_any_edits_is_like_a_new_one() {
    const BASES: [&str; 4] = [
        "Pair(7, 7.0) Stats { armor: 9 } Children [ #Inner Mood::Calm ]",
        "Mood::Tired(1.0) LikedBy [ #Fan ]",
        "Unknown Pair(3)",
        "Broken {",
    ];
    for seed in 1..=6 {
        let mut fixture = Fixture::new(&[("base.bsn", BASES[0])]);
        let root = fixture.open(&SCENE.replace("Mood::Calm", ":\"base.bsn\" Mood::Calm"));
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15 ^ seed);
        for number in 0..40 {
            if dice.roll(4) == 0 {
                random_change(fixture.world(), root, &mut dice, number);
            } else {
                fixture.step("Change", |world, root| {
                    random_change(world, root, &mut dice, number);
                });
            }
            match dice.roll(8) {
                0 => {
                    fixture.undo();
                }
                1 => {
                    fixture.redo();
                }
                _ => {}
            }
            if number % 10 != 9 {
                fixture.app.update();
                continue;
            }
            fixture.write("base.bsn", BASES[dice.roll(BASES.len())]);
            let text = fixture.text(root);
            assert_eq!(parse(&text).unwrap().to_text().unwrap(), text);
            let other = fixture.open(&text);
            let show = |scene| {
                let world = fixture.app.world();
                describe(world, preview_of(world, scene).unwrap())
            };
            assert_eq!(show(root), show(other), "seed {seed}\n{text}");
            fixture.world().despawn(other);
            fixture.update();
        }
        fixture.world().despawn(root);
        fixture.update();
        assert_eq!(fixture.count::<PreviewOf>(), 0);
        assert_eq!(fixture.count::<SceneNode>(), 0);
    }
}
