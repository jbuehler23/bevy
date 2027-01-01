use super::{described::Program, *};
use bevy_asset::{Asset, Assets, Handle};
use bevy_reflect::{PartialReflect, ReflectPath};

#[derive(Asset, Reflect, Default, Clone, Debug)]
#[reflect(Default, Clone)]
struct Drawing {
    lines: u32,
    spot: Spot,
    title: String,
    under: Option<Handle<Drawing>>,
}

#[derive(Reflect, Clone, Debug)]
#[reflect(Default, Clone)]
struct Square {
    size: u32,
    at: Spot,
}

impl Default for Square {
    fn default() -> Self {
        Self {
            size: 1,
            at: Spot::default(),
        }
    }
}

#[derive(Reflect, Default, Clone, Debug)]
#[reflect(Default, Clone)]
struct Circle {
    size: u32,
}

#[derive(Component, Reflect, Default, Clone, Debug)]
#[reflect(Component, Default)]
struct Wall {
    drawing: Handle<Drawing>,
    other: Option<Handle<Drawing>>,
    size: f32,
}

#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component, Default)]
struct Poster<A: Asset>(Handle<A>);

impl<A: Asset> Default for Poster<A> {
    fn default() -> Self {
        Self(Handle::default())
    }
}

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()));
    app
}

fn fixture(files: &[(&'static str, &str)]) -> Fixture {
    let mut app = App::new();
    app.insert_resource(UnresolvedEntries::LeaveOut);
    let mut fixture = Fixture::from_app(app, files);
    fixture
        .app
        .init_asset::<Drawing>()
        .register_asset_reflect::<Drawing>()
        .register_type::<Square>()
        .register_type::<Circle>()
        .register_type::<Wall>()
        .register_type::<Poster<Drawing>>()
        .register_type_conversion(|square: Square| match square.size {
            0 => Err(square),
            size => Ok(Drawing {
                lines: 4 * size,
                spot: square.at,
                ..Default::default()
            }),
        })
        .register_type_conversion(|circle: Circle| {
            Ok(Drawing {
                lines: circle.size,
                ..Default::default()
            })
        });
    fixture
}

fn own<C: 'static>() -> SceneComponent {
    SceneComponent::Own(TypeId::of::<C>())
}

fn new_asset<T: Reflect>(field: TypeId, value: T) -> AssetValue {
    let type_path = value.reflect_type_info().type_path();
    AssetValue::new(Some(field), type_path, Box::new(value))
}

impl Fixture {
    fn set_in<C: 'static>(
        &mut self,
        root: Entity,
        path: &str,
        value: &dyn PartialReflect,
    ) -> Result<bool, EditSceneError> {
        set_scene_field(self.world(), root, &own::<C>(), path, |component| {
            path.reflect_element_mut(component).unwrap().apply(value);
        })
    }

    fn shown<T: Reflect + Clone>(&self, root: Entity, path: &str) -> T {
        let parts = scene_parts(self.app.world(), root);
        let mut values = parts.iter().filter_map(|part| match part {
            ScenePart::Component(part) => Some(part.value()),
            ScenePart::Described(part) => Some(part.value()),
            _ => None,
        });
        let value = values.next().unwrap();
        let field = path.reflect_element(value).unwrap();
        field.try_downcast_ref::<T>().unwrap().clone()
    }

    fn drawings(&self) -> &Assets<Drawing> {
        self.app.world().resource()
    }

    fn lines(&mut self) -> u32 {
        let Poster(drawing) = self.get::<Poster<Drawing>>("A").unwrap();
        self.drawings().get(&drawing).unwrap().lines
    }
}

const POSTER: &str = "#A
// Seen from far away.
Poster<Drawing>(
    asset_value(
        Square {
            // In meters.
            size: 2,
        },
    ),
)
";

#[test]
fn a_field_of_a_written_asset_is_edited_like_any_other() {
    let mut fixture = fixture(&[]);
    let root = fixture.open(POSTER);
    assert_eq!(fixture.text(root), POSTER);
    assert_eq!(fixture.lines(), 8);
    assert_eq!(fixture.shown::<u32>(root, "0.0.size"), 2);

    let edited = fixture.set_in::<Poster<Drawing>>(root, "0.0.size", &3u32);
    assert_eq!(edited, Ok(true));
    assert_eq!(fixture.text(root), POSTER.replace("size: 2", "size: 3"));
    fixture.app.update();
    assert_eq!(fixture.lines(), 12);
    fixture.update();
    assert_eq!(fixture.drawings().len(), 1);

    let edited = fixture.set_in::<Poster<Drawing>>(root, "0.0.at.x", &1.5f32);
    assert_eq!(edited, Ok(true));
    let expected = POSTER.replace("size: 2,", "size: 3,\n            at: Spot { x: 1.5 },");
    assert_eq!(fixture.text(root), expected);
    let unchanged = fixture.set_in::<Poster<Drawing>>(root, "0.0.at.x", &1.5f32);
    assert_eq!(unchanged, Ok(false));
    let component = own::<Poster<Drawing>>();
    for (path, source) in [
        ("0.0.size", FieldSource::Written),
        ("0.0.at.x", FieldSource::Written),
        ("0.0.at.y", FieldSource::Default),
    ] {
        let parts = scene_parts(fixture.app.world(), root);
        let Some(ScenePart::Component(part)) = parts.last() else {
            panic!("the component is not known");
        };
        let path = [path.to_string()];
        let sources = field_sources(fixture.app.world(), root, &component, part.value(), &path);
        assert_eq!(sources, Ok(vec![source]), "{path:?}");
    }
    let reset = reset_scene_field(fixture.world(), root, &component, "0.0.at.x");
    assert_eq!(reset, Ok(true));
    assert_eq!(fixture.text(root), POSTER.replace("size: 2", "size: 3"));
}

#[test]
fn an_edit_of_something_else_keeps_the_asset() {
    let mut fixture = fixture(&[]);
    let text = "#A\nWall { drawing: asset_value(Circle { size: 1 }), size: 1.0 }\nPair(1)\n";
    let root = fixture.open(text);
    let drawing = fixture.get::<Wall>("A").unwrap().drawing;
    fixture.edit::<Pair>("A", |pair| pair.0 = 2).unwrap();
    assert_eq!(fixture.get::<Wall>("A").unwrap().drawing, drawing);
    assert_eq!(fixture.set_in::<Wall>(root, "size", &2.0f32), Ok(true));
    let expected = text.replace("size: 1.0", "size: 2.0").replace("(1)", "(2)");
    assert_eq!(fixture.text(root), expected);
    let edited = fixture.edit::<Wall>("A", |wall| wall.size = 3.0);
    assert!(matches!(edited, Err(EditSceneError::HasAssetValue(_))));
    assert_eq!(fixture.text(root), expected);
}

#[test]
fn another_value_or_a_path_can_take_the_place_of_an_asset() {
    let mut fixture = fixture(&[]);
    let root = fixture.open("#A\nPoster<Drawing>(\"a.drawing\")\nPair(1)\n");
    let replace = |fixture: &mut Fixture, new: &dyn PartialReflect| {
        let component = own::<Poster<Drawing>>();
        replace_scene_field(fixture.world(), root, &component, "0", new).unwrap();
        fixture.update();
        fixture.text(root)
    };
    let field = TypeId::of::<Handle<Drawing>>();
    let text = |value: &str| alloc::format!("#A\nPoster<Drawing>({value})\nPair(1)\n");
    assert_eq!(
        replace(&mut fixture, &new_asset(field, Square::default())),
        text("asset_value(Square { size: 1, at: Spot { x: 0.0, y: 0.0 } })")
    );
    assert_eq!(fixture.lines(), 4);
    assert_eq!(
        replace(&mut fixture, &new_asset(field, Circle { size: 7 })),
        text("asset_value(Circle { size: 7 })")
    );
    assert_eq!(fixture.lines(), 7);
    let drawing = Drawing {
        title: "x".into(),
        ..Default::default()
    };
    assert_eq!(
        replace(&mut fixture, &new_asset(field, drawing)),
        text("asset_value(Drawing { title: \"x\" })")
    );
    let path: Handle<Drawing> = fixture.world().resource::<AssetServer>().load("b.drawing");
    assert_eq!(replace(&mut fixture, &path), text("\"b.drawing\""));
    assert!(fixture.drawings().is_empty());
}

#[test]
fn an_option_can_have_an_asset_in_it() {
    let mut fixture = fixture(&[]);
    let root = fixture.open("#A\nWall { other: asset_value(Circle { size: 1 }) }\n");
    let edited = fixture.set_in::<Wall>(root, "other.0.0.size", &5u32);
    assert_eq!(edited, Ok(true));
    fixture.update();
    let text = "#A\nWall { other: asset_value(Circle { size: 5 }) }\n";
    assert_eq!(fixture.text(root), text);
    let other = fixture.get::<Wall>("A").unwrap().other.unwrap();
    assert_eq!(fixture.drawings().get(&other).unwrap().lines, 5);
}

#[test]
fn an_asset_can_have_an_asset_in_it() {
    let mut fixture = fixture(&[]);
    let text =
        "#A\nPoster<Drawing>(asset_value(Drawing { under: asset_value(Circle { size: 1 }) }))\n";
    let root = fixture.open(text);
    let edited = fixture.set_in::<Poster<Drawing>>(root, "0.0.under.0.0.size", &5u32);
    assert_eq!(edited, Ok(true));
    fixture.update();
    assert_eq!(fixture.text(root), text.replace("size: 1", "size: 5"));
    let Poster(drawing) = fixture.get::<Poster<Drawing>>("A").unwrap();
    let under = fixture.drawings().get(&drawing).unwrap().under.clone();
    assert_eq!(fixture.drawings().get(&under.unwrap()).unwrap().lines, 5);
}

#[test]
fn an_asset_of_an_included_scene_is_known() {
    let files = [
        (
            "base.bsn",
            "Poster<Drawing>(asset_value(Square { size: 2 }))",
        ),
        ("more.bsn", ":\"base.bsn\" Pair(1)"),
    ];
    let mut fixture = fixture(&files);
    let root = fixture.open(":\"more.bsn\"\n#A\n");
    assert_eq!(fixture.lines(), 8);
    let edited = fixture.set_in::<Poster<Drawing>>(root, "0.0.at.x", &1.0f32);
    assert_eq!(edited, Ok(true));
    let text = ":\"more.bsn\"\n#A\nPoster<Drawing>(asset_value(Square { size: 2, at: Spot { x: 1.0, y: 0.0 } }))\n";
    assert_eq!(fixture.text(root), text);
    fixture.update();
    assert_eq!(fixture.lines(), 8);
}

#[test]
fn a_step_with_a_written_asset_is_undone() {
    let mut fixture = fixture(&[]);
    let root = fixture.open(POSTER);
    edit_scene(fixture.world(), root, SceneEdit::new("Size"), |world| {
        for size in [3u32, 4, 5] {
            let path = "0.0.size";
            set_scene_field(world, root, &own::<Poster<Drawing>>(), path, |component| {
                path.reflect_element_mut(component).unwrap().apply(&size);
            })?;
        }
        Ok::<_, EditSceneError>(())
    })
    .unwrap();
    fixture.update();
    assert_eq!(fixture.lines(), 20);
    undo_scene_edit(fixture.world(), root).unwrap();
    fixture.update();
    assert_eq!(fixture.text(root), POSTER);
    assert_eq!(fixture.lines(), 8);
    assert_eq!(fixture.drawings().len(), 1);
}

#[test]
fn values_that_cannot_become_assets_are_problems() {
    for (text, expected) in [
        ("asset_value(Square { size: 0 })", "cannot become"),
        ("asset_value(Pair(1))", "cannot become"),
        ("asset_value(Square { gone: 0 })", "no field `gone`"),
        ("asset_value(Gone)", "`Gone` is not registered"),
        ("square(1)", "no function `square`"),
    ] {
        let mut fixture = fixture(&[]);
        let root = fixture.open(&alloc::format!("#A Poster<Drawing>({text}) Pair(1)"));
        let problems = fixture.world().get::<SceneProblems>(root).unwrap();
        let message = &problems.0[0].message;
        assert!(message.contains(expected), "{message}");
        assert_eq!((problems.0.len(), problems.0[0].entry), (1, 1));
        assert_eq!(fixture.get::<Pair>("A"), Some(Pair(1, 0.0)));
    }
}

#[test]
fn a_component_with_parameters_can_be_added_and_removed() {
    let mut fixture = fixture(&[]);
    let root = fixture.open("#A");
    let component = own::<Poster<Drawing>>();
    let added = add_scene_component(fixture.world(), root, &component);
    assert_eq!(added, Ok(true));
    assert_eq!(fixture.text(root), "#A\nPoster<Drawing>\n");
    fixture.update();
    assert!(fixture.get::<Poster<Drawing>>("A").is_some());
    let removed = remove_scene_component(fixture.world(), root, &component);
    assert_eq!(removed, Ok(true));
    assert_eq!(fixture.text(root), "#A\n");
}

/// An app that has none of the types, and the description of a program that has them.
fn described_fixture(text: &str) -> (Fixture, Entity) {
    let mut app = app();
    app.init_asset::<Drawing>()
        .register_asset_reflect::<Drawing>();
    let registry = app.world().resource::<AppTypeRegistry>().clone();
    let types = core::mem::take(&mut *registry.write());
    let mut program = Program::from_types(types).with::<Wall>();
    program.types.register::<Square>();
    program.types.register::<Circle>();
    program.types.register::<one::Square>();
    let mut fixture = Fixture::new(&[]);
    fixture.world().insert_resource(program.describe());
    let root = fixture.open(text);
    (fixture, root)
}

#[test]
fn assets_in_components_of_the_project_are_edited_by_their_description() {
    let circle = "#A\nWall { drawing: asset_value(Circle { size: 2 }), size: 1.0 }\n";
    let (mut fixture, root) = described_fixture(circle);
    assert!(fixture.world().get::<SceneProblems>(root).is_none());
    assert_eq!(fixture.shown::<u32>(root, "drawing.0.size"), 2);
    let component = SceneComponent::Described(Wall::type_path().to_string());
    let path = "drawing.0.size";
    let edited = set_scene_field(fixture.world(), root, &component, path, |value| {
        path.reflect_element_mut(value).unwrap().apply(&3u32);
    });
    assert_eq!(edited, Ok(true));
    assert_eq!(fixture.text(root), circle.replace("size: 2", "size: 3"));

    let types = fixture.world().resource::<SceneTypes>().clone();
    let square = types.get(Square::type_path()).unwrap();
    let square = bevy_remote::schemas::dynamic::default_dynamic(square);
    let square = AssetValue::new(None, Square::type_path(), square);
    let replaced = replace_scene_field(fixture.world(), root, &component, "drawing", &square);
    assert_eq!(replaced, Ok(true));
    let path = Square::type_path();
    let text = alloc::format!("#A\nWall {{ drawing: asset_value({path}), size: 1.0 }}\n");
    assert_eq!(fixture.text(root), text);
}

#[test]
fn mistakes_in_assets_of_the_project_have_a_reason() {
    for (text, expected) in [
        ("asset_value(Gone)", "`Gone` is not registered"),
        ("asset_value(Square)", "`Square` is ambiguous"),
        ("asset_value(Circle, Circle)", "a single value, found 2"),
        ("asset_value(Circle { gone: 1 })", "no field `gone`"),
        ("circle(1)", "found the path `circle`"),
    ] {
        let (mut fixture, root) =
            described_fixture(&alloc::format!("#A Wall {{ drawing: {text} }}"));
        let problems = fixture.world().get::<SceneProblems>(root).unwrap();
        let message = &problems.0[0].message;
        assert!(message.contains(expected), "{message}");
    }
}
