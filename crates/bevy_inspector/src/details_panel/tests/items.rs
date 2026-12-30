use super::*;
use crate::details_panel::{
    change_described_items, change_items, described_field_entries, AddItem, InspectorAddItemButton,
    InspectorItemMenuButton, InspectorNewKey, InspectorShowItemsButton, ItemChange, ItemKey,
    MoveItem, RemoveItem, ITEM_CONTEXT_MENU,
};
use alloc::boxed::Box;
use bevy_ecs::component::Components;
use bevy_operations::{
    args::OperationArgs,
    menu::OperationContextMenu,
    operation::OperationOutcome,
    run::OperationsWorldExt,
    ui::{OperationUnavailableReason, RunOperation},
};
use bevy_reflect::PartialReflect;
use bevy_remote::schemas::{dynamic::default_dynamic, index::SchemaRegistry, SchemaTypesMetadata};
use bevy_ui::{ComputedNode, InteractionDisabled, ScrollIntoView};

#[derive(Reflect, Debug, Default, Clone, PartialEq)]
#[reflect(Default)]
struct Part {
    size: f32,
    count: u8,
}

#[derive(Reflect, Debug, Clone, PartialEq)]
struct Sealed(u8, u8);

#[derive(Component, Reflect, Debug, Default, Clone, PartialEq)]
#[reflect(Component, Default)]
struct Bag {
    numbers: Vec<u32>,
    parts: Vec<Part>,
    places: Vec<bevy_math::Vec2>,
    sealed: Vec<Sealed>,
    fixed: [u8; 2],
    prices: HashMap<String, u32>,
    ids: HashSet<u8>,
    odd: HashMap<Mode, u32>,
}

fn bag() -> Bag {
    Bag {
        numbers: vec![10, 20, 30],
        ..Default::default()
    }
}

fn bag_app(bag: Bag) -> (App, Entity) {
    let mut app = test_app();
    app.add_plugins(bevy_text::TextPlugin);
    app.register_type::<Bag>();
    app.insert_resource(InspectorSources::local());
    app.world_mut().resource_mut::<DetailsCollapsed>().row_limit = 100;
    let entity = inspect(&mut app, bag);
    (app, entity)
}

fn args(path: &str) -> OperationArgs {
    OperationArgs::new()
        .with("component", Bag::type_path().to_string())
        .with("path", path.to_string())
}

fn buttons<C: Component>(app: &mut App) -> Vec<Entity> {
    let mut found = app.world_mut().query_filtered::<Entity, With<C>>();
    found.iter(app.world()).collect()
}

fn add_button(app: &mut App, path: &str) -> Entity {
    let mut buttons = app
        .world_mut()
        .query_filtered::<(Entity, &RunOperation), With<InspectorAddItemButton>>();
    let mut buttons = buttons.iter(app.world());
    let found = buttons.find(|(_, run)| run.args.get::<String>("path").unwrap() == path);
    found.unwrap().0
}

fn new_key(app: &mut App, path: &str) -> InspectorNewKey {
    let mut lines = app.world_mut().query::<&InspectorNewKey>();
    let mut lines = lines.iter(app.world());
    lines.find(|line| line.path == path).unwrap().clone()
}

fn type_key(app: &mut App, path: &str, text: &str) -> InspectorNewKey {
    let line = new_key(app, path);
    replace_text(app.world_mut(), Some(line.input), text);
    app.update();
    app.update();
    line
}

#[test]
fn a_list_grows_by_the_default_and_its_items_move_and_go() {
    let registry = {
        let mut registry = TypeRegistry::default();
        registry.register::<Bag>();
        registry
    };
    let mut value = bag();
    let mut change = |path: &str, change: ItemChange| {
        let changed = change_items(&mut value, path, &change, &registry);
        (changed, value.numbers.clone(), value.parts.clone())
    };
    let (_, numbers, _) = change("numbers", ItemChange::Add);
    assert_eq!(numbers, [10, 20, 30, 0]);
    let (_, numbers, _) = change("numbers", ItemChange::Move { from: 0, to: 2 });
    assert_eq!(numbers, [20, 30, 10, 0]);
    let (_, numbers, _) = change("numbers", ItemChange::Move { from: 2, to: 0 });
    assert_eq!(numbers, [10, 20, 30, 0]);
    let (_, numbers, _) = change("numbers", ItemChange::Remove(ItemKey::Index(1)));
    assert_eq!(numbers, [10, 30, 0]);
    let (_, _, parts) = change("parts", ItemChange::Add);
    assert_eq!(parts, [Part::default()]);

    for (path, refused) in [
        ("numbers", ItemChange::Remove(ItemKey::Index(3))),
        ("numbers", ItemChange::Move { from: 0, to: 3 }),
        ("numbers", ItemChange::AddKey("1".into())),
        ("sealed", ItemChange::Add),
        ("fixed", ItemChange::Add),
        ("missing", ItemChange::Add),
    ] {
        let (changed, numbers, _) = change(path, refused.clone());
        assert!(changed.is_err(), "{path} {refused:?}");
        assert_eq!(numbers, [10, 30, 0]);
    }
}

#[test]
fn maps_and_sets_take_new_keys_only() {
    let registry = {
        let mut registry = TypeRegistry::default();
        registry.register::<Bag>();
        registry
    };
    let mut value = bag();
    let mut change = |path: &str, change: ItemChange| {
        change_items(&mut value, path, &change, &registry).map(|()| value.clone())
    };
    let bag = change("prices", ItemChange::AddKey("rope".into())).unwrap();
    assert_eq!(bag.prices.get("rope"), Some(&0));
    let error = change("prices", ItemChange::AddKey("rope".into())).unwrap_err();
    assert_eq!(error, "`rope` is there already");
    let bag = change("ids", ItemChange::AddKey("7".into())).unwrap();
    assert!(bag.ids.contains(&7));
    let error = change("ids", ItemChange::AddKey("300".into())).unwrap_err();
    assert_eq!(error, "`300` does not fit the key");
    assert!(change("odd", ItemChange::AddKey("Idle".into())).is_err());
    let rope = ItemKey::Key("rope".into());
    let bag = change("prices", ItemChange::Remove(rope.clone())).unwrap();
    assert!(bag.prices.is_empty());
    assert!(change("prices", ItemChange::Remove(rope)).is_err());
    let bag = change("ids", ItemChange::Remove(ItemKey::Key("7".into()))).unwrap();
    assert!(bag.ids.is_empty());
}

#[test]
fn described_lists_change_like_those_of_the_app() {
    #[derive(Reflect, Default, Clone)]
    #[reflect(Default)]
    struct Own {
        parts: Vec<Part>,
        sealed: Vec<Sealed>,
        fixed: [u8; 2],
    }
    let mut registry = TypeRegistry::default();
    registry.register::<Own>();
    let schemas = SchemaRegistry::from_type_registry(
        &registry,
        &SchemaTypesMetadata::default(),
        &Components::default(),
    );
    let schema = schemas.get(Own::type_path()).unwrap();
    let mut own = Own::default();
    let mut described: Box<dyn PartialReflect> = default_dynamic(schema);
    for change in [
        ItemChange::Add,
        ItemChange::Add,
        ItemChange::Move { from: 0, to: 1 },
        ItemChange::Remove(ItemKey::Index(0)),
    ] {
        change_items(&mut own, "parts", &change, &registry).unwrap();
        change_described_items(&mut *described, "parts", &change, schema).unwrap();
        let own = field_entries(&own, &registry);
        assert_eq!(described_field_entries(&*described, schema), own);
        assert!(entry(&own, "parts").items.is_some());
        assert!(entry(&own, "parts[0]").item.is_some());
        assert!(entry(&own, "fixed").items.is_none());
        assert!(entry(&own, "fixed[0]").item.is_none());
        let problem = entry(&own, "sealed").items.as_ref().unwrap();
        assert_eq!(problem.problem.as_deref(), Some("Sealed has no default"));
    }
}

#[test]
fn the_button_of_a_list_adds_an_item() {
    let (mut app, entity) = bag_app(bag());
    let button = add_button(&mut app, "numbers");
    app.world_mut().trigger(Activate { entity: button });
    app.update();
    let numbers = |app: &App| app.world().get::<Bag>(entity).unwrap().numbers.clone();
    assert_eq!(numbers(&app), [10, 20, 30, 0]);
    assert!(widget_at(&app, "numbers[3]").is_some());
}

#[test]
fn an_item_without_a_default_disables_the_button_with_a_reason() {
    let (mut app, _) = bag_app(bag());
    app.update();
    let button = add_button(&mut app, "sealed");
    assert!(app.world().entity(button).contains::<InteractionDisabled>());
    assert_eq!(
        app.world().get::<OperationUnavailableReason>(button),
        Some(&OperationUnavailableReason::Given(
            "Sealed has no default".into()
        ))
    );
}

#[test]
fn each_item_has_a_menu_that_moves_and_removes_it() {
    let (mut app, entity) = bag_app(Bag {
        parts: vec![Part::default()],
        places: vec![bevy_math::Vec2::ZERO],
        ..bag()
    });
    assert_eq!(buttons::<InspectorItemMenuButton>(&mut app).len(), 5);
    let mut menus = app.world_mut().query::<&OperationContextMenu>();
    let menus = menus.iter(app.world());
    let menus = menus.filter(|menu| *menu.context == *ITEM_CONTEXT_MENU);
    let mut items: Vec<String> = menus
        .map(|menu| {
            let text = |name: &str| menu.args.get::<String>(name).unwrap().clone();
            format!("{}[{}]", text("path"), text("item"))
        })
        .collect();
    items.sort();
    assert_eq!(
        items,
        [
            "numbers[0]",
            "numbers[1]",
            "numbers[2]",
            "parts[0]",
            "places[0]"
        ]
    );

    let item = |item: &str| args("numbers").with("item", item.to_string());
    let world = app.world_mut();
    let up = item("0").with("by", -1_i64);
    assert!(world.run_operation_with::<MoveItem>(up).is_err());
    let down = item("0").with("by", 1_i64);
    let outcome = world.run_operation_with::<MoveItem>(down);
    assert_eq!(outcome.unwrap(), OperationOutcome::Finished);
    app.update();
    let numbers = |app: &App| app.world().get::<Bag>(entity).unwrap().numbers.clone();
    assert_eq!(numbers(&app), [20, 10, 30]);
    let outcome = app
        .world_mut()
        .run_operation_with::<RemoveItem>(item("2"))
        .unwrap();
    assert_eq!(outcome, OperationOutcome::Finished);
    app.update();
    assert_eq!(numbers(&app), [20, 10]);
    assert!(app
        .world_mut()
        .run_operation_with::<RemoveItem>(item("2"))
        .is_err());
}

#[test]
fn the_number_of_items_stays_current_when_not_all_are_shown() {
    let (mut app, entity) = bag_app(Bag {
        numbers: (0..20).collect(),
        ..Default::default()
    });
    let row = widget_at(&app, "numbers").unwrap();
    let text = |app: &App| app.world().get::<Text>(row).unwrap().0.clone();
    assert_eq!(text(&app), "20 items, the first 16 are shown");
    app.world_mut()
        .get_mut::<Bag>(entity)
        .unwrap()
        .numbers
        .truncate(17);
    refresh(&mut app);
    assert_eq!(text(&app), "17 items, the first 16 are shown");
    let down = args("numbers")
        .with("item", "15".to_string())
        .with("by", 2_i64);
    assert!(app
        .world_mut()
        .run_operation_with::<MoveItem>(down)
        .is_err());
}

fn show_button(app: &mut App, path: &str, before: bool) -> Option<Entity> {
    let mut buttons = app
        .world_mut()
        .query::<(Entity, &InspectorShowItemsButton)>();
    let mut buttons = buttons.iter(app.world());
    let found = buttons.find(|(_, button)| button.path == path && button.before == before);
    found.map(|(button, _)| button)
}

fn press_show(app: &mut App, path: &str, before: bool) {
    let entity = show_button(app, path, before).unwrap();
    app.world_mut().trigger(Activate { entity });
    app.update();
}

/// The indices of the items that have a row.
fn shown_numbers(app: &App, path: &str) -> Vec<usize> {
    let has_row = |index: &usize| widget_at(app, &format!("{path}[{index}]")).is_some();
    (0..300).filter(has_row).collect()
}

#[test]
fn buttons_show_the_next_items_of_a_long_list_and_leave_out_the_first() {
    let (mut app, entity) = bag_app(Bag {
        numbers: (0..100).collect(),
        ..Default::default()
    });
    assert_eq!(shown_numbers(&app, "numbers"), Vec::from_iter(0..16));
    assert!(show_button(&mut app, "numbers", true).is_none());
    assert!(show_button(&mut app, "parts", false).is_none());
    for end in [32, 48, 64] {
        press_show(&mut app, "numbers", false);
        assert_eq!(shown_numbers(&app, "numbers"), Vec::from_iter(0..end));
    }
    press_show(&mut app, "numbers", false);
    assert_eq!(shown_numbers(&app, "numbers"), Vec::from_iter(16..80));
    press_show(&mut app, "numbers", false);
    press_show(&mut app, "numbers", false);
    assert_eq!(shown_numbers(&app, "numbers"), Vec::from_iter(36..100));
    assert!(show_button(&mut app, "numbers", false).is_none());
    let row = widget_at(&app, "numbers").unwrap();
    let text = app.world().get::<Text>(row).unwrap();
    assert_eq!(text.0, "100 items, 36 to 99 are shown");

    let last = widget_at(&app, "numbers[99]").unwrap();
    trigger_change(&mut app, last, 7_i64);
    app.update();
    let numbers = &app.world().get::<Bag>(entity).unwrap().numbers;
    assert_eq!(numbers[99], 7);

    press_show(&mut app, "numbers", true);
    assert_eq!(shown_numbers(&app, "numbers"), Vec::from_iter(20..84));

    let other = app.world_mut().spawn(bag()).id();
    app.world_mut().resource_mut::<InspectorSelection>().0 =
        Some(InspectableEntity::new(other, InspectorSource::Local));
    app.update();
    app.world_mut().resource_mut::<InspectorSelection>().0 =
        Some(InspectableEntity::new(entity, InspectorSource::Local));
    app.update();
    assert_eq!(shown_numbers(&app, "numbers"), Vec::from_iter(0..16));
}

#[test]
fn an_added_item_gets_a_row_that_is_scrolled_to() {
    #[derive(Resource, Default)]
    struct Scrolled(Vec<Entity>);

    let prices = (0..40).map(|index| (format!("price {index}"), index));
    let (mut app, _) = bag_app(Bag {
        numbers: (0..16).collect(),
        parts: vec![Part::default(); 200],
        prices: prices.collect(),
        ..Default::default()
    });
    app.init_resource::<Scrolled>().add_observer(
        |scroll: On<ScrollIntoView>, mut scrolled: ResMut<Scrolled>| {
            scrolled.0.push(scroll.entity);
        },
    );
    let mut add = |path: &str, item: &str, args: OperationArgs| {
        assert!(app.world_mut().run_operation_with::<AddItem>(args).is_ok());
        app.update();
        let widget = widget_at(&app, &format!("{path}[{item}]"));
        let widget = widget.expect("the item has a row");
        assert!(app.world().resource::<Scrolled>().0.is_empty());
        let mut sized = app.world_mut().query::<&mut ComputedNode>();
        for mut node in sized.iter_mut(app.world_mut()) {
            node.size = bevy_math::Vec2::ONE;
        }
        app.update();
        let scrolled = core::mem::take(&mut app.world_mut().resource_mut::<Scrolled>().0);
        let [row] = scrolled[..] else {
            panic!("{scrolled:?}");
        };
        let parents = [Some(widget), app.world().get(widget).map(ChildOf::parent)];
        assert!(parents.contains(&Some(row)), "{path}");
        shown_numbers(&app, path)
    };
    assert_eq!(add("numbers", "16", args("numbers")), Vec::from_iter(0..17));
    assert_eq!(add("parts", "200", args("parts")), Vec::from_iter(137..201));
    add(
        "prices",
        "\"new\"",
        args("prices").with("key", "new".to_string()),
    );
}

#[test]
fn a_typed_key_adds_to_a_map_unless_it_is_there() {
    let mut bag = bag();
    bag.prices.insert("rope".into(), 5);
    let (mut app, entity) = bag_app(bag);
    let line = type_key(&mut app, "prices", "rope");
    let problem = |app: &App, line: &InspectorNewKey| {
        let text = app.world().get::<Text>(line.problem).unwrap().0.clone();
        let is_shown = app.world().get::<Node>(line.problem).unwrap().display != Display::None;
        is_shown.then_some(text)
    };
    assert_eq!(
        problem(&app, &line).as_deref(),
        Some("`rope` is there already")
    );
    let is_disabled = |app: &App, line: &InspectorNewKey| {
        let button = app.world().entity(line.button);
        button.contains::<InteractionDisabled>()
    };
    assert!(is_disabled(&app, &line));

    let line = type_key(&mut app, "prices", "lamp");
    assert_eq!(problem(&app, &line), None);
    assert!(!is_disabled(&app, &line));
    app.world_mut().trigger(Activate {
        entity: line.button,
    });
    app.update();
    let prices = &app.world().get::<Bag>(entity).unwrap().prices;
    assert_eq!(prices.get("lamp"), Some(&0));
    assert_eq!(prices.get("rope"), Some(&5));
    assert!(widget_at(&app, "prices[\"lamp\"]").is_some());

    let line = type_key(&mut app, "ids", "x");
    assert_eq!(
        problem(&app, &line).as_deref(),
        Some("`x` does not fit the key")
    );
    let line = new_key(&mut app, "odd");
    assert!(app.world().get_entity(line.input).is_err());
    assert!(problem(&app, &line).is_some());
}

#[test]
fn adding_needs_a_key_only_for_maps_and_sets() {
    let (mut app, entity) = bag_app(bag());
    let world = app.world_mut();
    assert!(world.run_operation_with::<AddItem>(args("prices")).is_err());
    let key = || "a".to_string();
    let with_key = args("numbers").with("key", key());
    assert!(world.run_operation_with::<AddItem>(with_key).is_err());
    let with_key = args("prices").with("key", key());
    assert!(world.run_operation_with::<AddItem>(with_key).is_ok());
    let prices = &world.get::<Bag>(entity).unwrap().prices;
    assert_eq!(prices.get("a"), Some(&0));
}
