use alloc::sync::Arc;

use bevy_asset::{Handle, HandleTemplate};
use bevy_ecs::{
    reflect::{ReflectFromTemplate, ReflectTemplate},
    template::{FromTemplate, Template, TemplateContext},
};
use bevy_image::Image;
use bevy_inspector::details_panel::{
    CollapseState, DetailsCollapsed, InspectorAsset, InspectorField,
};
use bevy_reflect::TypeRegistry;
use bevy_remote::schemas::{index::SchemaRegistry, SchemaTypesMetadata};
use bevy_scene_document::SceneTypes;
use bevy_ui::{widget::Text, InteractionDisabled};
use bevy_ui_widgets::Activate;

use super::*;
use crate::{
    files::{
        drag::DragProblem,
        fields::{drop_file, AssetFieldButton, FileSymbol},
        picture::PictureNode,
    },
    SetComponent, Unattended,
};

const MODEL: &str =
    "#Rock\nTransform\nVisibility::Inherited\nWorldAssetRoot(\"models/a.glb#Scene0\")\n";
const FILES: [&str; 5] = [
    "models/a.glb",
    "models/b.glb",
    "sky.png",
    "notes.txt",
    "data.level",
];

#[derive(Component, Reflect, Default, Clone)]
#[reflect(Component, Default)]
struct Poster {
    picture: Handle<Image>,
    height: f32,
}

#[derive(Component, Reflect)]
#[reflect(Component, FromTemplate)]
struct Banner(Handle<Image>);

#[derive(Reflect, Default)]
#[reflect(Template, Default)]
struct BannerTemplate {
    picture: HandleTemplate<Image>,
}

impl FromTemplate for Banner {
    type Template = BannerTemplate;
}

impl Template for BannerTemplate {
    type Output = Banner;

    fn build_template(&self, context: &mut TemplateContext) -> Result<Banner> {
        Ok(Banner(self.picture.build_template(context)?))
    }

    fn clone_template(&self) -> Self {
        Self {
            picture: self.picture.clone_template(),
        }
    }
}

/// Types that only a project has.
mod project {
    use super::*;

    #[derive(bevy_asset::Asset, Reflect)]
    pub struct Level;

    #[derive(Component, Reflect, Default)]
    #[reflect(Component, Default)]
    pub struct Portal {
        pub model: Handle<WorldAsset>,
        pub level: Handle<Level>,
    }
}

fn types() -> SceneTypes {
    let mut types = TypeRegistry::default();
    types.register::<project::Portal>();
    let mut world = World::new();
    world.register_component::<project::Portal>();
    let schemas = SchemaRegistry::from_type_registry(
        &types,
        &SchemaTypesMetadata::default(),
        world.components(),
    );
    SceneTypes::new(Arc::new(schemas))
}

fn field_app(folder: &TestFolder, text: &str) -> (App, Entity) {
    let mut app = files_app(folder, |app| {
        app.register_type::<Poster>()
            .register_type::<Banner>()
            .register_type::<BannerTemplate>()
            .register_type::<HandleTemplate<Image>>()
            .register_asset_reflect::<Image>()
            .insert_resource(types());
    });
    let mut collapsed = app.world_mut().resource_mut::<DetailsCollapsed>();
    collapsed.by_default = CollapseState::Expanded;
    let scene = open(&mut app, text, "");
    select(&mut app, scene);
    settle(&mut app);
    (app, scene)
}

fn settle(app: &mut App) {
    for _ in 0..4 {
        app.update();
    }
}

fn set(app: &mut App, args: OperationArgs) -> Result<(), String> {
    let (outcome, reply) = app
        .world_mut()
        .run_operation_for_reply(SetAsset::ID, args)
        .map_err(|error| error.to_string())?;
    settle(app);
    match (outcome, reply.problem) {
        (OperationOutcome::Finished, None) => Ok(()),
        (_, problem) => Err(problem.unwrap_or_default()),
    }
}

fn set_path(app: &mut App, component: &str, field: &str, path: &str) -> Result<(), String> {
    set(
        app,
        SetAsset::args(component, field).with("path", path.to_owned()),
    )
}

/// The node and the button of the field at `path`.
fn field(app: &mut App, path: &str) -> (Entity, Entity) {
    let has_field = |app: &mut App| {
        let mut fields = app
            .world_mut()
            .query::<(&InspectorField, &InspectorAsset)>();
        let mut fields = fields.iter(app.world());
        fields.any(|(field, _)| field.path == path)
    };
    if !has_field(app) {
        wait_until(app, has_field);
    }
    let world = app.world_mut();
    let mut fields = world.query_filtered::<(Entity, &InspectorField), With<InspectorAsset>>();
    let node = fields.iter(world).find(|(_, field)| field.path == path);
    let node = node.unwrap_or_else(|| panic!("no field `{path}`")).0;
    let mut buttons = world.query_filtered::<(Entity, &ChildOf), With<AssetFieldButton>>();
    let button = buttons.iter(world).find(|(_, parent)| parent.0 == node);
    (node, button.unwrap().0)
}

fn texts_below(app: &App, root: Entity) -> Vec<String> {
    let mut found = Vec::new();
    let mut waiting = Vec::from([root]);
    while let Some(entity) = waiting.pop() {
        found.extend(app.world().get::<Text>(entity).map(|text| text.0.clone()));
        let children = app.world().get::<Children>(entity).into_iter().flatten();
        waiting.extend(children.copied().collect::<Vec<_>>().into_iter().rev());
    }
    found
}

fn palette(app: &mut App) -> Option<Entity> {
    let world = app.world_mut();
    let mut names = world.query::<(Entity, &Name)>();
    let mut names = names.iter(world);
    let found = names.find(|(_, name)| name.as_str() == "Command Palette");
    found.map(|(entity, _)| entity)
}

/// Waits until the field at `path` shows `name`, and returns its button.
fn shown_as(app: &mut App, path: &str, name: &str) -> Entity {
    wait_until(app, |app| {
        let (_, button) = field(app, path);
        texts_below(app, button).iter().any(|text| text == name)
    });
    field(app, path).1
}

/// The first text of each row of the list of choices, with the pictures in it.
fn choices(app: &mut App) -> Vec<(String, bool)> {
    let palette = palette(app).expect("no list is open");
    let world = app.world_mut();
    let mut symbols = world.query_filtered::<(Entity, Has<PictureNode>), With<FileSymbol>>();
    let symbols = symbols.iter(world).collect::<Vec<_>>();
    let mut rows = Vec::new();
    for (symbol, has_picture) in symbols {
        let ancestors = app.world().get::<ChildOf>(symbol).unwrap().parent();
        let mut root = ancestors;
        while let Some(parent) = app.world().get::<ChildOf>(root) {
            root = parent.parent();
        }
        if root == palette {
            let badge = texts_below(app, symbol);
            let mut texts = texts_below(app, ancestors).into_iter();
            let name = texts.find(|text| !badge.contains(text)).unwrap();
            rows.push((name, has_picture));
        }
    }
    rows.sort();
    rows
}

fn type_in_list(app: &mut App, text: &str) {
    let palette = palette(app).unwrap();
    let mut inputs = app
        .world_mut()
        .query_filtered::<Entity, With<EditableText>>();
    let inputs = inputs.iter(app.world()).collect::<Vec<_>>();
    let is_inside = |input: &Entity| {
        let mut entity = *input;
        while let Some(parent) = app.world().get::<ChildOf>(entity) {
            entity = parent.parent();
        }
        entity == palette
    };
    let input = inputs.into_iter().find(is_inside).unwrap();
    app.world_mut()
        .entity_mut(input)
        .insert(EditableText::new(text));
    settle(app);
    press_key(app, input, KeyCode::Enter);
    settle(app);
}

#[test]
fn a_field_shows_its_file_and_a_click_lists_the_files_that_fit() {
    let folder = TestFolder::new(&FILES);
    let (mut app, scene) = field_app(&folder, MODEL);
    let button = shown_as(&mut app, "0", "a.glb");

    app.world_mut().trigger(Activate { entity: button });
    settle(&mut app);
    let row = |name: &str| (name.to_string(), true);
    let none = ("None".to_string(), false);
    assert_eq!(choices(&mut app), [none, row("a.glb"), row("b.glb")]);
    type_in_list(&mut app, "b.glb");
    assert_eq!(palette(&mut app), None);
    assert_eq!(text(&app, scene), MODEL.replace("a.glb", "b.glb"));
    assert_eq!(steps(&app, scene), ["Set Asset in WorldAssetRoot of Rock"]);
    shown_as(&mut app, "0", "b.glb");

    app.world_mut().run_operation::<UndoSceneEdit>().unwrap();
    settle(&mut app);
    assert_eq!(text(&app, scene), MODEL);
    shown_as(&mut app, "0", "a.glb");
}

#[test]
fn a_path_that_no_file_has_can_be_typed() {
    let folder = TestFolder::new(&FILES);
    let (mut app, scene) = field_app(&folder, MODEL);
    let (_, button) = field(&mut app, "0");
    app.world_mut().trigger(Activate { entity: button });
    settle(&mut app);
    type_in_list(&mut app, "models/c.glb#Scene1");
    assert_eq!(
        text(&app, scene),
        MODEL.replace("a.glb#Scene0", "c.glb#Scene1")
    );
    shown_as(&mut app, "0", "c.glb#Scene1");
}

#[test]
fn a_file_dropped_on_a_field_is_its_new_asset() {
    let folder = TestFolder::new(&FILES);
    let (mut app, scene) = field_app(&folder, MODEL);
    change_files(&mut app, |files| files.open_folder("models"));
    let (_, button) = field(&mut app, "0");
    start_drag(&mut app, "models/b.glb");
    mouse(&mut app, button, MOVE);
    let children = |app: &mut App| {
        let (node, _) = field(app, "0");
        app.world().get::<Children>(node).unwrap().len()
    };
    assert_eq!(children(&mut app), 2, "the field is outlined");
    assert_eq!(text(&app, scene), MODEL);
    mouse(&mut app, button, RELEASE);
    settle(&mut app);
    assert_eq!(children(&mut app), 1);
    assert_eq!(text(&app, scene), MODEL.replace("a.glb", "b.glb"));
    assert_eq!(steps(&app, scene), ["Set Asset in WorldAssetRoot of Rock"]);
}

#[test]
fn a_dropped_file_that_does_not_fit_is_refused_with_the_reason() {
    let folder = TestFolder::new(&FILES);
    let (mut app, scene) = field_app(&folder, MODEL);
    let (_, button) = field(&mut app, "0");
    start_drag(&mut app, "sky.png");
    mouse(&mut app, button, MOVE);
    let problem = "A file of the type Image has no WorldAsset in it";
    let line = single::<With<DragProblem>>(&mut app);
    assert_eq!(app.world().get::<Text>(line).unwrap().0, problem);
    let (node, _) = field(&mut app, "0");
    assert_eq!(app.world().get::<Children>(node).unwrap().len(), 1);
    mouse(&mut app, button, RELEASE);
    settle(&mut app);
    assert_eq!(text(&app, scene), MODEL);
    let expected = format!("sky.png: {problem}");
    assert_eq!(refusal(&app), Some(expected.as_str()));
    assert_eq!(steps(&app, scene), [""; 0]);
}

#[test]
fn a_script_sets_and_resets_an_asset() {
    let folder = TestFolder::new(&FILES);
    let (mut app, scene) = field_app(&folder, "#Wall\nPoster { height: 2.0 }\n");
    shown_as(&mut app, "picture", "None");

    app.insert_resource(Unattended::default());
    let args = SetAsset::args("Poster", "picture");
    let missing = "The parameter `path` is missing";
    assert_eq!(set(&mut app, args), Err(missing.into()));
    let refused = "A file of the type Model has no Image in it";
    let answer = set_path(&mut app, "Poster", "picture", "models/a.glb");
    assert_eq!(answer, Err(refused.into()));
    let answer = set_path(&mut app, "Poster", "picture", "/Cargo.toml");
    assert_eq!(answer, Err(OUTSIDE.into()));
    let answer = set_path(&mut app, "Poster", "height", "sky.png");
    let no_asset = "`height` in `Poster` is not a field for an asset";
    assert_eq!(answer, Err(no_asset.into()));

    let args = OperationArgs::new().with("component", "Poster".to_string());
    set(&mut app, args.with("path", "sky.png".to_string())).unwrap();
    let written = "#Wall\nPoster { height: 2.0, picture: \"sky.png\" }\n";
    assert_eq!(text(&app, scene).replace("\n    ", " "), written);
    set_path(&mut app, "Poster", "picture", "models/a.glb#Texture0").unwrap();
    assert!(text(&app, scene).contains("\"models/a.glb#Texture0\""));
    set_path(&mut app, "Poster", "picture", "").unwrap();
    assert_eq!(text(&app, scene), "#Wall\nPoster { height: 2.0 }\n");
    assert_eq!(steps(&app, scene).len(), 3);
}

#[test]
fn a_component_is_set_from_the_path_of_an_asset() {
    let folder = TestFolder::new(&FILES);
    let (mut app, scene) = field_app(&folder, MODEL);
    let json = |json| bevy_remote::schemas::dynamic::OpaqueJson(Some(json));
    let args = OperationArgs::new()
        .with("component", "WorldAssetRoot".to_string())
        .with("value", json(serde_json::json!("models/b.glb#Scene0")));
    app.world_mut()
        .run_operation_with::<SetComponent>(args)
        .unwrap();
    settle(&mut app);
    assert_eq!(text(&app, scene), MODEL.replace("a.glb", "b.glb"));
}

#[test]
fn the_handle_in_a_template_can_be_set() {
    let folder = TestFolder::new(&FILES);
    let (mut app, scene) = field_app(&folder, "#Wall\nBanner\n");
    set_path(&mut app, "Banner", "picture", "sky.png").unwrap();
    assert_eq!(
        text(&app, scene),
        "#Wall\nBanner { picture: \"sky.png\" }\n"
    );
    shown_as(&mut app, "picture", "sky.png");
    set_path(&mut app, "Banner", "picture", "").unwrap();
    assert_eq!(text(&app, scene), "#Wall\nBanner\n");
}

#[test]
fn a_field_that_only_the_project_knows_lists_what_may_fit() {
    let folder = TestFolder::new(&FILES);
    let (mut app, scene) = field_app(&folder, "#Gate\nPortal\n");
    let names = |app: &mut App, field: &str| {
        let args = SetAsset::args(project::Portal::type_path(), field);
        set(app, args).unwrap();
        choices(app)
            .into_iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&mut app, "model"), ["a.glb", "b.glb"]);
    assert_eq!(
        names(&mut app, "level"),
        ["a.glb", "b.glb", "data.level", "notes.txt", "sky.png"]
    );

    let level = project::Level::type_path();
    app.register_file_type(
        "level",
        FileType::new("Level", ["level"]).gives(level, "Start"),
    );
    assert_eq!(names(&mut app, "level"), ["data.level"]);
    let portal = project::Portal::type_path();
    set_path(&mut app, portal, "level", "data.level").unwrap();
    assert_eq!(
        text(&app, scene),
        "#Gate\nPortal { level: \"data.level#Start\" }\n"
    );
    let answer = set_path(&mut app, portal, "level", "sky.png");
    let refused = "A file of the type Image has no Level in it";
    assert_eq!(answer, Err(refused.into()));
}

#[test]
fn the_button_is_disabled_for_an_entity_outside_of_a_scene() {
    let folder = TestFolder::new(&FILES);
    let (mut app, _) = field_app(&folder, MODEL);
    let poster = app.world_mut().spawn(Poster::default()).id();
    select(&mut app, poster);
    settle(&mut app);
    let (_, button) = field(&mut app, "picture");
    assert!(app.world().get::<InteractionDisabled>(button).is_some());
}

#[test]
fn an_asset_is_chosen_for_all_selected_entities() {
    let folder = TestFolder::new(&FILES);
    let scene = "Children [\n    #A\n    Poster { picture: \"sky.png\" }\n    --\n    #B\n    \
                 Poster { height: 2.0 }\n]\n";
    let (mut app, root) = field_app(&folder, scene);
    let entities = app.world().get::<Children>(root).unwrap().to_vec();
    crate::viewport::tests::select_all(&mut app, &entities);
    settle(&mut app);
    shown_as(&mut app, "picture", "Mixed");

    let (node, _) = field(&mut app, "picture");
    drop_file(app.world_mut(), node, "sky.png").unwrap();
    settle(&mut app);
    let text = scene_text(app.world(), root);
    let text = text.unwrap().unwrap();
    assert_eq!(text.matches("picture: \"sky.png\"").count(), 2, "{text}");
    shown_as(&mut app, "picture", "sky.png");

    set_path(&mut app, "Poster", "picture", "").unwrap();
    shown_as(&mut app, "picture", "Mixed");
}
