use super::*;
use alloc::{borrow::Cow, sync::Arc};
use bevy_ecs::component::Component;
use bevy_reflect::{enums::DynamicEnum, GetTypeRegistration, ReflectPath, TypeRegistry};
use bevy_remote::schemas::{
    dynamic::{default_variant, OpaqueJson},
    index::SchemaRegistry,
    SchemaTypesMetadata,
};

#[derive(Component, Reflect, Clone, PartialEq, Debug)]
#[reflect(Component, Default)]
struct Lamp {
    text: String,
    label: Cow<'static, str>,
    on: bool,
    a: i8,
    b: i16,
    c: i32,
    d: i64,
    e: u8,
    f: u16,
    g: u32,
    h: u64,
    small: f32,
    big: f64,
    bulb: Bulb,
    spare: Option<Bulb>,
    limit: Option<f32>,
    shade: Shade,
    path: Vec<Meters>,
    pair: [u8; 2],
}

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct Odd {
    owner: Option<Entity>,
    table: HashMap<String, u8>,
    both: (u8, u8),
    size: f32,
    held: Held<Bulb>,
    known: Held<[u8; 2]>,
}

#[derive(Reflect, Default)]
#[reflect(Default)]
struct Held<T: Default>(T);

impl Default for Lamp {
    fn default() -> Self {
        Self {
            text: "Use".into(),
            label: "".into(),
            on: true,
            a: 0,
            b: 0,
            c: 0,
            d: 0,
            e: 0,
            f: 0,
            g: 0,
            h: 0,
            small: 1.5,
            big: 0.0,
            bulb: Bulb {
                power: 2.0,
                warm: true,
                size: Meters(0.5),
            },
            spare: None,
            limit: None,
            shade: Shade::Plain,
            path: vec![Meters(1.0)],
            pair: [1, 2],
        }
    }
}

#[derive(Reflect, Clone, PartialEq, Debug, Default)]
#[reflect(Default)]
struct Bulb {
    power: f32,
    warm: bool,
    size: Meters,
}

#[derive(Reflect, Clone, PartialEq, Debug, Default)]
#[reflect(Default)]
struct Meters(f32);

#[derive(Reflect, Clone, PartialEq, Debug, Default)]
#[reflect(Default)]
enum Shade {
    #[default]
    Plain,
    Striped(f32, u8),
    Dotted {
        count: u32,
        bulb: Bulb,
    },
}

#[derive(Component, Reflect, Clone, PartialEq, Debug, Default)]
#[reflect(Component, Default)]
enum Mode {
    #[default]
    Off,
    Timed(f32, u32),
    Dim {
        level: f32,
    },
}

#[derive(Component, Reflect, Clone, PartialEq, Debug)]
#[reflect(Component)]
struct Strict {
    size: f32,
    name: String,
}

#[derive(Component, Reflect, Clone, PartialEq, Debug, Default)]
#[reflect(Component, Default)]
struct Triple(f32, u8, String);

#[derive(Component, Reflect)]
#[relationship(relationship_target = OwnedBy)]
#[reflect(Component)]
struct Owns(Entity);

#[derive(Component, Reflect, Default)]
#[relationship_target(relationship = Owns)]
#[reflect(Component, RelationshipTarget)]
struct OwnedBy(Vec<Entity>);

mod one {
    use super::*;

    #[derive(Component, Reflect, Default)]
    #[reflect(Component, Default)]
    pub struct Twin {
        pub left: f32,
    }
}

mod two {
    use super::*;

    #[derive(Component, Reflect, Default)]
    #[reflect(Component, Default)]
    pub struct Twin {
        pub right: f32,
    }
}

/// The types of another program, which the app of a [`Fixture`] does not have.
#[derive(Default)]
pub(super) struct Program {
    pub types: TypeRegistry,
    world: World,
}

impl Program {
    pub fn from_types(types: TypeRegistry) -> Self {
        Self {
            types,
            ..Default::default()
        }
    }

    pub fn with<T: Component + GetTypeRegistration>(mut self) -> Self {
        self.types.register::<T>();
        self.world.register_component::<T>();
        self
    }

    pub fn describe(&self) -> SceneTypes {
        let schemas = SchemaRegistry::from_type_registry(
            &self.types,
            &SchemaTypesMetadata::default(),
            self.world.components(),
        );
        SceneTypes::new(Arc::new(schemas))
    }
}

fn program() -> Program {
    Program::default()
        .with::<Lamp>()
        .with::<Mode>()
        .with::<Strict>()
        .with::<Odd>()
        .with::<Triple>()
        .with::<Owns>()
        .with::<OwnedBy>()
        .with::<one::Twin>()
        .with::<two::Twin>()
}

fn described<C: TypePath>() -> SceneComponent {
    SceneComponent::Described(C::type_path().to_string())
}

impl Fixture {
    fn described(text: &str) -> (Self, Entity) {
        let mut fixture = Self::new(&[]);
        fixture.world().insert_resource(program().describe());
        let root = fixture.open(text);
        (fixture, root)
    }

    /// An app that shows scenes with the types of the [`Program`], which it does not have.
    fn of_program(files: &[(&'static str, &str)]) -> Self {
        let mut fixture = Self::leaving_out(files);
        fixture.world().insert_resource(program().describe());
        fixture
    }

    fn set<C: TypePath>(
        &mut self,
        root: Entity,
        path: &str,
        value: &dyn PartialReflect,
    ) -> Result<bool, EditSceneError> {
        let ty = described::<C>();
        let edited = set_scene_field(self.world(), root, &ty, path, |component| {
            path.reflect_element_mut(component).unwrap().apply(value);
        });
        self.update();
        edited
    }

    fn reset<C: TypePath>(&mut self, root: Entity, path: &str) -> Result<bool, EditSceneError> {
        reset_scene_field(self.world(), root, &described::<C>(), path)
    }

    fn part(&self, root: Entity) -> DescribedPart {
        let parts = scene_parts(self.app.world(), root);
        let mut parts = parts.into_iter().filter_map(|part| match part {
            ScenePart::Described(part) => Some(part),
            _ => None,
        });
        parts.next().unwrap()
    }

    fn problems(&self, root: Entity) -> Vec<(usize, String)> {
        let problems = self.app.world().get::<SceneProblems>(root);
        let problems = problems.map(|problems| problems.0.clone());
        let problems = problems.unwrap_or_default().into_iter();
        problems
            .map(|problem| (problem.entry, problem.message))
            .collect()
    }
}

/// Loads the only entry of a scene as the program itself would.
fn load<C: Component + Reflect + GetTypeRegistration + Clone>(text: &str) -> C {
    let mut fixture = Fixture::new(&[]);
    fixture.app.register_type::<C>();
    fixture.open(text);
    let mut values = fixture.world().query::<&C>();
    values.single(fixture.app.world()).unwrap().clone()
}

#[test]
fn every_kind_of_field_is_written_as_the_program_reads_it() {
    let bulb = Bulb {
        power: 0.1,
        warm: false,
        size: Meters(3.0),
    };
    let default = Lamp::default;
    let lamps = [
        Lamp {
            text: "a \"b\"\n\\c".into(),
            ..default()
        },
        Lamp {
            label: "x".into(),
            ..default()
        },
        Lamp {
            on: false,
            ..default()
        },
        Lamp {
            a: i8::MIN,
            b: i16::MIN,
            c: i32::MIN,
            d: i64::MIN,
            ..default()
        },
        Lamp {
            a: i8::MAX,
            b: i16::MAX,
            c: i32::MAX,
            d: i64::MAX,
            ..default()
        },
        Lamp {
            e: u8::MAX,
            f: u16::MAX,
            g: u32::MAX,
            h: u64::MAX,
            ..default()
        },
        Lamp {
            small: 0.1,
            big: 0.1,
            ..default()
        },
        Lamp {
            small: f32::MAX,
            big: f64::MIN_POSITIVE,
            ..default()
        },
        Lamp {
            bulb: bulb.clone(),
            ..default()
        },
        Lamp {
            spare: Some(bulb.clone()),
            limit: Some(-0.0),
            ..default()
        },
        Lamp {
            shade: Shade::Striped(0.0, 0),
            ..default()
        },
        Lamp {
            shade: Shade::Striped(0.0, 7),
            ..default()
        },
        Lamp {
            shade: Shade::Dotted {
                count: 3,
                bulb: bulb.clone(),
            },
            ..default()
        },
        Lamp {
            path: vec![],
            ..default()
        },
        Lamp {
            path: vec![Meters(1.0), Meters(2.5)],
            pair: [1, 9],
            ..default()
        },
    ];
    let mut whole = lamps[8].clone();
    for lamp in lamps {
        let (mut fixture, root) = Fixture::described("#A\nLamp\n");
        assert_eq!(fixture.set::<Lamp>(root, "", &lamp), Ok(true), "{lamp:?}");
        let text = fixture.text(root);
        assert_eq!(load::<Lamp>(&text), lamp, "{text}");
        assert_eq!(fixture.set::<Lamp>(root, "", &whole), Ok(true), "{text}");
        assert_eq!(load::<Lamp>(&fixture.text(root)), whole);
        whole = lamp;
        whole.on = !whole.on;
        whole.bulb = bulb.clone();
    }
}

#[test]
fn a_changed_field_leaves_the_rest_of_the_text_alone() {
    let text =
        "#A\n// One.\nLamp {\n    // Two.\n    small: 0.5,\n    bulb: Bulb { warm: false },\n}\n";
    let (mut fixture, root) = Fixture::described(text);
    assert_eq!(fixture.problems(root), []);
    assert_eq!(fixture.set::<Lamp>(root, "small", &1.5f32), Ok(true));
    assert_eq!(fixture.set::<Lamp>(root, "bulb.power", &0.1f32), Ok(true));
    assert_eq!(
        fixture.set::<Lamp>(root, "text", &"Go".to_string()),
        Ok(true)
    );
    assert_eq!(fixture.set::<Lamp>(root, "e", &0u8), Ok(false));
    let expected = text
        .replace("0.5", "1.5")
        .replace("false }", "false, power: 0.1 }")
        .replace("},\n}", "},\n    text: \"Go\",\n}");
    assert_eq!(fixture.text(root), expected);
}

#[test]
fn a_variant_is_switched_without_its_defaults() {
    let (mut fixture, root) = Fixture::described("#A\nMode::Dim { level: 0.5 }\n");
    let switch = |fixture: &mut Fixture, name| {
        let variant = {
            let types = fixture.world().resource::<SceneTypes>();
            let ty = types.get(Mode::type_path()).unwrap();
            let variant = ty.variants().find(|variant| variant.name == name);
            default_variant(variant.unwrap()).unwrap()
        };
        fixture.set::<Mode>(root, "", &variant).unwrap();
        fixture.text(root)
    };
    assert_eq!(switch(&mut fixture, "Timed"), "#A\nMode::Timed\n");
    fixture.set::<Mode>(root, ".1", &4u32).unwrap();
    let text = fixture.text(root);
    assert_eq!(text, "#A\nMode::Timed(0.0, 4)\n");
    assert_eq!(load::<Mode>(&text), Mode::Timed(0.0, 4));
    assert_eq!(switch(&mut fixture, "Off"), "#A\nMode::Off\n");
}

#[test]
fn an_option_without_some_is_edited_in_place() {
    let (mut fixture, root) = Fixture::described("#A\nLamp { limit: 2.0, spare: Bulb }\n");
    fixture.set::<Lamp>(root, "limit.0", &3.0f32).unwrap();
    fixture.set::<Lamp>(root, "spare.0.warm", &true).unwrap();
    let text = "#A\nLamp { limit: 3.0, spare: Bulb { warm: true } }\n";
    assert_eq!(fixture.text(root), text);
    let part = fixture.part(root);
    let node = fixture.world().get::<SceneNode>(root).unwrap();
    let is_written = |path| is_field_written(node, &part.entries, part.value(), path);
    assert!(is_written("limit.0") && is_written("spare.0.warm"));
    assert!(!is_written("spare.0.power") && !is_written("small"));
    let none = DynamicEnum::new("None", ());
    fixture.set::<Lamp>(root, "spare", &none).unwrap();
    assert_eq!(
        fixture.text(root),
        text.replace("Bulb { warm: true }", "None")
    );
}

#[test]
fn a_reset_field_is_taken_out() {
    let text = "#A\nLamp {\n    // Kept.\n    small: 0.5,\n    bulb: Bulb { warm: false, power: 1.0 },\n}\nLamp { small: 0.7 }\nTriple(1.0, 2, \"x\")\n";
    let (mut fixture, root) = Fixture::described(text);
    assert_eq!(fixture.reset::<Lamp>(root, "text"), Ok(false));
    assert_eq!(fixture.reset::<Lamp>(root, "bulb.warm"), Ok(true));
    let text = text.replace("warm: false, ", "");
    assert_eq!(fixture.text(root), text);
    assert_eq!(fixture.reset::<Lamp>(root, "bulb.power"), Ok(true));
    assert_eq!(fixture.reset::<Lamp>(root, "small"), Ok(true));
    assert_eq!(fixture.reset::<Triple>(root, ".1"), Ok(true));
    assert_eq!(
        fixture.text(root),
        "#A\nLamp\nLamp\nTriple(1.0, 0, \"x\")\n"
    );
    assert_eq!(fixture.reset::<Triple>(root, ".2"), Ok(true));
    assert_eq!(fixture.reset::<Triple>(root, ".1"), Ok(true));
    assert_eq!(fixture.reset::<Triple>(root, ".0"), Ok(true));
    assert_eq!(fixture.text(root), "#A\nLamp\nLamp\nTriple\n");
}

#[test]
fn a_field_of_an_own_type_can_be_reset() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open("#A\nStats { health: 1.0, home: Spot { x: 2.0 } }\n");
    let component = SceneComponent::Own(TypeId::of::<Stats>());
    for path in ["home.x", "health"] {
        assert_eq!(
            reset_scene_field(fixture.world(), root, &component, path),
            Ok(true)
        );
    }
    fixture.update();
    assert_eq!(fixture.text(root), "#A\nStats\n");
    assert_eq!(fixture.get::<Stats>("A"), Some(Stats::default()));
}

#[test]
fn a_field_without_a_default_has_to_be_written() {
    let (mut fixture, root) = Fixture::described("#A\nStrict { size: 2.0 }\n");
    let problems = fixture.problems(root);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].1.contains("`name`"));
    let part = fixture.part(root);
    let name = "name".reflect_element(part.value()).unwrap();
    assert_eq!(name.try_downcast_ref(), Some(&OpaqueJson(None)));
    assert_eq!(
        fixture.reset::<Strict>(root, "size"),
        Err(EditSceneError::Required("size".into()))
    );
    let set = start_scene_field(fixture.world(), root, &described::<Strict>(), "name");
    assert_eq!(set, Ok(true));
    fixture.update();
    let text = fixture.text(root);
    assert_eq!(text, "#A\nStrict { size: 2.0, name: \"\" }\n");
    assert_eq!(fixture.problems(root), []);
    assert_eq!(load::<Strict>(&text).size, 2.0);
}

#[test]
fn a_short_name_of_two_types_needs_the_full_path() {
    let path = one::Twin::type_path();
    let text = alloc::format!("#A\n{path} {{ left: 1.0 }}\nTwin {{ right: 1.0 }}\n");
    let (mut fixture, root) = Fixture::described(&text);
    let problems = fixture.problems(root);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].0, 2);
    assert!(problems[0].1.contains(path) && problems[0].1.contains(two::Twin::type_path()));
    fixture.set::<one::Twin>(root, "left", &2.0f32).unwrap();
    assert_eq!(
        add_scene_component(fixture.world(), root, &described::<two::Twin>()),
        Ok(true)
    );
    let two = two::Twin::type_path();
    assert_eq!(
        fixture.text(root),
        text.replacen("1.0", "2.0", 1) + two + "\n"
    );
}

#[test]
fn mistakes_are_problems_and_stay_in_the_text() {
    let text = "#A\nLamp { gone: 1, small: \"x\", e: 300, shade: Shade::Torn, bulb: Bulb { odd: 2 } }\nMode::Torn\n";
    let (mut fixture, root) = Fixture::described(text);
    let problems = fixture.problems(root);
    let has = |entry, text: &str| {
        let mut problems = problems.iter();
        problems.any(|problem| problem.0 == entry && problem.1.contains(text))
    };
    assert_eq!(problems.len(), 6, "{problems:?}");
    for part in ["`gone`", "`small`", "`e`", "`Torn`", "`odd`"] {
        assert!(has(1, part), "{part} {problems:?}");
    }
    assert!(has(2, "`Torn`"));
    fixture.set::<Lamp>(root, "on", &false).unwrap();
    let kept = text.replacen("{ odd: 2 } }", "{ odd: 2 }, on: false }", 1);
    assert_eq!(fixture.text(root), kept);
}

#[test]
fn an_entry_follows_the_description() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open("#A\nLamp { small: 1.0, gone: 1.0 }\nPair(1)\n");
    let is_known = |fixture: &Fixture| {
        let parts = scene_parts(fixture.app.world(), root);
        parts
            .iter()
            .any(|part| matches!(part, ScenePart::Described(_)))
    };
    let preview = fixture.preview("A");
    assert!(!is_known(&fixture));
    assert_eq!(fixture.problems(root).len(), 1);
    fixture.world().insert_resource(program().describe());
    fixture.update();
    assert!(is_known(&fixture));
    assert_eq!(fixture.problems(root).len(), 1);
    assert!(fixture.problems(root)[0].1.contains("`gone`"));
    assert_eq!(fixture.preview("A"), preview);
    fixture.world().insert_resource(SceneTypes::default());
    fixture.update();
    assert!(!is_known(&fixture));
}

#[test]
fn what_has_no_text_has_a_reason() {
    let (fixture, root) = Fixture::described("#A\nOdd\n");
    let part = fixture.part(root);
    let reasons = [
        "owner",
        "table",
        "both",
        "size",
        "held",
        "held.0.power",
        "known",
        "known.0",
    ]
    .map(|path| {
        unwritable_field_reason(fixture.app.world(), &described::<Odd>(), part.value(), path)
    });
    assert!(reasons[0].as_ref().unwrap().contains("entity"));
    assert!(reasons[1].is_some() && reasons[2].is_some());
    assert_eq!(reasons[3], None);
    let of_known = Some("The type has a parameter that cannot be written in a scene".to_string());
    assert_eq!(reasons[4..], [None, None, of_known.clone(), of_known]);
}

#[test]
fn a_scene_list_of_a_described_relationship_is_not_a_problem() {
    let text = "#A\nOwnedBy [ #B ]\nOwnedBy\n";
    let (fixture, root) = Fixture::described(text);
    let problems = fixture.problems(root);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].0, 2);
    let parts = scene_parts(fixture.app.world(), root);
    assert!(matches!(
        parts[1],
        ScenePart::DescribedList { entry: 1, .. }
    ));
}

#[test]
fn components_are_added_and_removed() {
    let text = "#A\nPair(1)\nChildren [\n    #B\n]\n";
    let (mut fixture, root) = Fixture::described(text);
    let components = [
        described::<Lamp>(),
        described::<Mode>(),
        SceneComponent::Own(TypeId::of::<Mood>()),
        SceneComponent::Own(TypeId::of::<Stats>()),
    ];
    for component in &components {
        assert_eq!(
            add_scene_component(fixture.world(), root, component),
            Ok(true)
        );
        assert_eq!(
            add_scene_component(fixture.world(), root, component),
            Ok(false)
        );
    }
    fixture.update();
    assert_eq!(fixture.problems(root), []);
    assert_eq!(
        fixture.text(root),
        text.replace("(1)\n", "(1)\nLamp\nMode::Off\nMood::Calm\nStats\n")
    );
    for component in &components {
        assert!(has_scene_component(fixture.app.world(), root, component));
        assert_eq!(
            remove_scene_component(fixture.world(), root, component),
            Ok(true)
        );
        assert_eq!(
            remove_scene_component(fixture.world(), root, component),
            Ok(false)
        );
    }
    assert_eq!(fixture.text(root), text);
}

#[derive(Component, Reflect, Clone, PartialEq, Debug, Default)]
#[reflect(Component, Default)]
struct Gap(u8, #[reflect(skip_serializing)] u16, f32);

const BASE: &str =
    "Lamp { small: 3.0, spare: Bulb { power: 3.0 }, limit: 2.0 } Triple(5.0, 5, \"x\")";

#[test]
fn an_included_scene_is_the_base_of_a_described_component() {
    let files = [
        ("inner.bsn", "Lamp { on: false, small: 9.0 }"),
        ("base.bsn", &*format!(":\"inner.bsn\" {BASE}")),
    ];
    let loaded = |text: &str| {
        let mut fixture = Fixture::new(&files);
        fixture
            .app
            .register_type::<Lamp>()
            .register_type::<Triple>();
        fixture.open(text);
        (
            fixture.get::<Lamp>("A").unwrap(),
            fixture.get::<Triple>("A").unwrap(),
        )
    };
    let open = |text: &str| {
        let mut fixture = Fixture::of_program(&files);
        let root = fixture.open(text);
        (fixture, root)
    };

    let start = ":\"base.bsn\" #A Lamp { spare: Bulb { warm: true } }";
    let (mut fixture, root) = open(start);
    let is_shown = |fixture: &Fixture, root: Entity| {
        let (lamp, _) = loaded(&fixture.text(root));
        assert_eq!(
            fixture.part(root).value().reflect_partial_eq(&lamp),
            Some(true)
        );
        lamp
    };
    let lamp = is_shown(&fixture, root);
    assert_eq!((lamp.small, lamp.on), (3.0, false));
    assert_eq!(fixture.set::<Lamp>(root, "small", &3.0f32), Ok(false));
    assert_eq!(fixture.set::<Lamp>(root, "small", &1.5f32), Ok(true));
    assert_eq!(fixture.set::<Lamp>(root, "on", &true), Ok(true));
    let lamp = is_shown(&fixture, root);
    assert_eq!((lamp.small, lamp.on), (1.5, true));

    let (mut fixture, root) = open(":\"base.bsn\" #A Triple(1.0)");
    assert_eq!(fixture.set::<Triple>(root, "1", &0u8), Ok(true));
    assert_eq!(
        loaded(&fixture.text(root)).1,
        Triple(1.0, 0, "x".to_string())
    );
}

#[test]
fn a_field_comes_from_the_scene_that_writes_it() {
    let files = [("base.bsn", BASE)];
    let sources = |text: &str| {
        let mut fixture = Fixture::of_program(&files);
        let root = fixture.open(text);
        let lamp = SceneComponent::Described(Lamp::type_path().to_string());
        let part = fixture.part(root);
        let paths = ["small", "spare.0.power", "spare.0.warm", "on", ""].map(String::from);
        let world = fixture.world();
        field_sources(world, root, &lamp, part.value(), &paths).unwrap()
    };
    use FieldSource::*;
    assert_eq!(
        sources(":\"base.bsn\" #A Lamp { small: 1.0, spare: Bulb { warm: true } }"),
        [Written, Included, Written, Default, Written]
    );
    assert_eq!(
        sources("#A Lamp { small: 1.0 }"),
        [Written, Default, Default, Default, Written]
    );
    assert_eq!(
        sources(":\"missing.bsn\" #A Lamp { small: 1.0 }"),
        [Written, Unknown, Unknown, Unknown, Written]
    );
}

#[test]
fn fields_over_a_missing_include_are_unknown_and_always_written() {
    let mut fixture = Fixture::of_program(&[]);
    let root = fixture.open(":\"base.bsn\" #A Lamp { bulb: Bulb { power: 4.0 } }");
    let is_unknown = |fixture: &Fixture, path: &str| {
        let part = fixture.part(root);
        let value = path.reflect_element(part.value()).unwrap();
        let json = value.try_downcast_ref::<OpaqueJson>();
        json.is_some_and(|json| json.0.is_none())
    };
    for path in ["small", "bulb.warm", "spare"] {
        assert!(is_unknown(&fixture, path), "{path}");
    }
    assert!(!is_unknown(&fixture, "bulb.power"));

    let ty = described::<Lamp>();
    assert_eq!(
        start_scene_field(fixture.world(), root, &ty, "small"),
        Ok(true)
    );
    assert_eq!(
        start_scene_field(fixture.world(), root, &ty, "bulb.warm"),
        Ok(true)
    );
    let text = fixture.text(root);
    assert!(
        text.contains("small: ") && text.contains("warm: "),
        "{text}"
    );
    assert!(!text.contains("limit") && !text.contains("size"), "{text}");
    fixture.write("base.bsn", BASE);
    let part = fixture.part(root);
    let limit = "limit.0".reflect_element(part.value()).unwrap();
    assert_eq!(limit.try_downcast_ref::<f32>(), Some(&2.0));
}

#[test]
fn a_field_after_one_that_is_not_described_cannot_be_written() {
    let mut fixture = Fixture::new(&[]);
    let types = Program::default().with::<Gap>().describe();
    fixture.world().insert_resource(types);
    let root = fixture.open("Gap");
    let set = fixture.set::<Gap>(root, "2", &7.5f32);
    assert_eq!(set, Err(EditSceneError::AfterUnknown(1)));
    assert_eq!(fixture.set::<Gap>(root, "0", &7u8), Ok(true));
    assert_eq!(load::<Gap>(&fixture.text(root)).0, 7);
}

#[test]
fn a_snapshot_keeps_what_an_entity_was_written_with() {
    let files = [("base.bsn", BASE)];
    let mut fixture = Fixture::of_program(&files);
    let root = fixture.open(":\"base.bsn\" #A Lamp { small: 1.0 }");
    let lamp = described::<Lamp>();
    let world = fixture.app.world();
    let before = EntitySnapshot::new(world, root).unwrap();
    fixture.set::<Lamp>(root, "small", &9.0f32).unwrap();
    fixture.write("base.bsn", &BASE.replace("limit: 2.0", "limit: 7.0"));

    let world = fixture.app.world();
    let after = EntitySnapshot::new(world, root).unwrap();
    let read = |snapshot: &EntitySnapshot, component: &SceneComponent, path: &str| {
        let Some(ScenePart::Described(part)) = snapshot.component(world, component) else {
            panic!("{component:?}");
        };
        let value = path.reflect_element(part.value()).unwrap();
        let source = snapshot.field_source(world, component, part.value(), path);
        (*value.try_downcast_ref::<f32>().unwrap(), source)
    };
    assert_eq!(read(&before, &lamp, "small"), (1.0, FieldSource::Written));
    assert_eq!(
        read(&before, &lamp, "limit.0"),
        (2.0, FieldSource::Included)
    );
    assert_eq!(read(&after, &lamp, "small"), (9.0, FieldSource::Written));
    assert_eq!(read(&after, &lamp, "limit.0"), (7.0, FieldSource::Included));
    let triple = described::<Triple>();
    assert_eq!(read(&before, &triple, "0"), (5.0, FieldSource::Included));
    let hash = bevy_scene::hash_scene_text(BASE.as_bytes());
    assert_eq!(before.included_texts(), [Some(hash)]);
    assert_ne!(after.included_texts(), before.included_texts());
    let missing = SceneComponent::Described("game::Missing".to_string());
    assert!(before.component(world, &missing).is_none());
}

#[test]
fn a_snapshot_without_its_included_scene_knows_no_text() {
    let mut fixture = Fixture::of_program(&[]);
    let root = fixture.open(":\"missing.bsn\" #A Lamp");
    let mut snapshot = EntitySnapshot::new(fixture.world(), root).unwrap();
    assert_eq!(snapshot.included_texts(), [None]);
    fixture.write("missing.bsn", BASE);
    let loaded = EntitySnapshot::new(fixture.world(), root).unwrap();
    snapshot.take_include(&loaded);
    let hash = bevy_scene::hash_scene_text(BASE.as_bytes());
    assert_eq!(snapshot.included_texts(), [Some(hash)]);
    let root = fixture.open("#A Lamp { small: \"x\" }");
    let snapshot = EntitySnapshot::new(fixture.world(), root).unwrap();
    assert!(snapshot.included_texts().is_empty());
    let lamp = snapshot.component(fixture.world(), &described::<Lamp>());
    assert!(lamp.is_none(), "a mistake has no value");
}

#[derive(Component, Reflect, Default, Clone, PartialEq, Debug)]
#[reflect(Component, Default)]
struct Sun {
    power: f32,
    glow: Glow,
    size: f32,
}

#[derive(Reflect, Default, Clone, PartialEq, Debug)]
#[reflect(Default)]
enum Glow {
    #[default]
    Dim,
    Bright,
}

/// The types of a program that was built with other features than the app.
mod other {
    use super::*;

    #[derive(Component, Reflect, Default, Clone, PartialEq, Debug)]
    #[reflect(Component, Default)]
    #[type_path = "bevy_scene_document::tests::described"]
    pub struct Sun {
        pub power: f32,
        pub glow: Glow,
        pub soft: bool,
    }

    #[derive(Reflect, Default, Clone, PartialEq, Debug)]
    #[reflect(Default)]
    #[type_path = "bevy_scene_document::tests::described"]
    pub enum Glow {
        #[default]
        Dim,
        Bright,
        Pulsing {
            rate: f32,
        },
    }
}

impl Fixture {
    /// An app and a program that have [`Sun`] with other fields.
    fn of_other_build(files: &[(&'static str, &str)]) -> Self {
        let mut fixture = Self::leaving_out(files);
        fixture.app.register_type::<Sun>();
        let types = Program::default().with::<other::Sun>().describe();
        fixture.world().insert_resource(types);
        fixture
    }
}

#[test]
fn a_type_with_other_fields_is_edited_as_described_and_previewed_as_it_is() {
    let text = "#Sky\nSun { power: 2.0, glow: Glow::Pulsing { rate: 3.0 }, soft: true }\n";
    let mut fixture = Fixture::of_other_build(&[]);
    let root = fixture.open(text);
    assert_eq!(fixture.problems(root), []);
    assert_eq!(fixture.text(root), text);
    let sun = |power, glow| Sun {
        power,
        glow,
        size: 0.0,
    };
    assert_eq!(fixture.get::<Sun>("Sky"), Some(sun(2.0, Glow::Dim)));
    let part = fixture.part(root);
    let soft = "soft".reflect_element(part.value()).unwrap();
    assert_eq!(soft.try_downcast_ref::<bool>(), Some(&true));
    let parts = scene_parts(fixture.app.world(), root);
    assert_eq!(parts.len(), 2, "the name and one component");

    assert_eq!(fixture.set::<other::Sun>(root, "power", &4.0_f32), Ok(true));
    assert_eq!(fixture.set::<other::Sun>(root, "soft", &false), Ok(true));
    assert_eq!(
        fixture.text(root),
        "#Sky\nSun { power: 4.0, glow: Glow::Pulsing { rate: 3.0 }, soft: false }\n"
    );
    assert_eq!(fixture.get::<Sun>("Sky"), Some(sun(4.0, Glow::Dim)));
    let written = other::Sun {
        power: 4.0,
        glow: other::Glow::Pulsing { rate: 3.0 },
        soft: false,
    };
    assert_eq!(load::<other::Sun>(&fixture.text(root)), written);
}

#[test]
fn a_field_that_only_the_app_has_is_a_mistake() {
    let mut fixture = Fixture::of_other_build(&[]);
    let root = fixture.open("#Sky\nSun { size: 2.0 }\n");
    let problems = fixture.problems(root);
    assert_eq!(problems.len(), 1);
    assert!(problems[0].1.contains("has no field `size`"));
}

#[test]
fn an_included_type_with_other_fields_is_previewed() {
    let sky = "#Sky\nSun { power: 2.0, soft: true }\n";
    let mut fixture = Fixture::of_other_build(&[("sky.bsn", sky)]);
    let root = fixture.open(":\"sky.bsn\"\n#Day\nSun { glow: Glow::Bright }\n");
    assert_eq!(fixture.problems(root), []);
    let sun = fixture.get::<Sun>("Day").unwrap();
    assert_eq!((sun.power, sun.glow), (2.0, Glow::Bright));
    let part = fixture.part(root);
    let soft = "soft".reflect_element(part.value()).unwrap();
    assert_eq!(soft.try_downcast_ref::<bool>(), Some(&true));
}

#[test]
fn a_type_is_used_as_it_is_once_it_has_the_described_fields() {
    let mut fixture = Fixture::of_other_build(&[]);
    let root = fixture.open("#Sky\nSun { power: 2.0 }\n");
    let world = fixture.world();
    assert!(has_scene_component(world, root, &described::<Sun>()));
    world.insert_resource(Program::default().with::<Sun>().describe());
    fixture.update();
    let own = SceneComponent::Own(TypeId::of::<Sun>());
    assert!(has_scene_component(fixture.world(), root, &own));
    assert_eq!(fixture.get::<Sun>("Sky").unwrap().power, 2.0);
}
