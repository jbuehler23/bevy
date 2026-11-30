//! Context menus: popup menus opened at the pointer by a secondary click, or at a focused element
//! by the menu key or Shift+F10.
//!
//! An entity with [`HasContextMenu`] receives a [`ContextMenuRequest`] when the user asks for its
//! context menu. An observer of that request spawns a root entity with [`ContextMenu`] and
//! [`ContextMenu::node`], holding a [`MenuPopup`](crate::MenuPopup) placed with
//! [`ContextMenu::popover`] and inserted with
//! [`MenuFocusState::Opening`](crate::MenuFocusState::Opening). The menu then behaves like any other popup menu: it closes when
//! an item is activated, on ESC, or when focus leaves it, and the root is despawned. ESC and
//! activating an item give focus back to the entity that held it when the menu opened. Only one
//! context menu is open at a time, and it also closes when its owner is despawned or a window
//! loses focus.

use bevy_app::{App, PreUpdate};
use bevy_camera::Camera;
use bevy_ecs::{
    component::Component,
    entity::Entity,
    event::EntityEvent,
    lifecycle::Add,
    message::MessageReader,
    observer::On,
    query::With,
    reflect::ReflectComponent,
    system::{Commands, Query, Res, ResMut},
};
use bevy_input::{
    keyboard::{KeyCode, KeyboardInput},
    ButtonInput, ButtonState,
};
use bevy_input_focus::{FocusCause, FocusedInput, InputFocus};
use bevy_math::Vec2;
use bevy_picking::{events::PointerClick, pointer::PointerButton};
use bevy_reflect::{std_traits::ReflectDefault, Reflect};
use bevy_ui::{px, ComputedNode, ComputedUiTargetCamera, Node, PositionType, UiGlobalTransform};
use bevy_window::WindowFocused;

use crate::{
    popover::{Popover, PopoverAlign, PopoverPlacement, PopoverSide},
    MenuAction, MenuEvent,
};

/// Marks an entity that has a context menu.
///
/// A secondary click on it or a descendant, or the menu key or Shift+F10 while it or a descendant
/// has focus, triggers [`ContextMenuRequest`] on it. The closest such entity wins.
#[derive(Component, Debug, Default, Clone, Reflect)]
#[reflect(Component, Default, Clone)]
pub struct HasContextMenu;

/// Asks for the context menu of an entity with [`HasContextMenu`]. Observe it to spawn a
/// [`ContextMenu`].
#[derive(EntityEvent, Clone, Debug, PartialEq)]
pub struct ContextMenuRequest {
    /// The entity with [`HasContextMenu`].
    pub entity: Entity,
    /// Where the menu opens, in the logical pixels of the UI the entity is in.
    pub position: Vec2,
    /// The camera that renders the UI the entity is in.
    pub camera: Option<Entity>,
}

/// The root of an open context menu: an empty node at the point the menu opens from.
///
/// Its child is the [`MenuPopup`](crate::MenuPopup). Spawning one despawns any other context menu,
/// and the menu closing despawns it.
#[derive(Component, Debug, Clone)]
pub struct ContextMenu {
    /// The entity whose menu this is.
    pub owner: Entity,
    previous_focus: Option<Entity>,
}

impl ContextMenu {
    /// A context menu for `owner`.
    pub fn new(owner: Entity) -> Self {
        Self {
            owner,
            previous_focus: None,
        }
    }

    /// The node of the root: empty, and placed at `position` in logical pixels.
    pub fn node(position: Vec2) -> Node {
        Node {
            position_type: PositionType::Absolute,
            left: px(position.x),
            top: px(position.y),
            width: px(0),
            height: px(0),
            ..Default::default()
        }
    }

    /// Placements that open the popup below and to the right of the point, flipping to the left
    /// or above it near the window edges.
    pub fn popover() -> Popover {
        let at = |side, align| PopoverPlacement {
            side,
            align,
            gap: 0.0,
        };
        Popover {
            positions: vec![
                at(PopoverSide::Bottom, PopoverAlign::Start),
                at(PopoverSide::Bottom, PopoverAlign::End),
                at(PopoverSide::Top, PopoverAlign::Start),
                at(PopoverSide::Top, PopoverAlign::End),
            ],
            window_margin: 4.0,
        }
    }
}

pub(crate) fn build(app: &mut App) {
    app.add_message::<WindowFocused>()
        .add_systems(PreUpdate, close_context_menus)
        .add_observer(context_menu_on_add)
        .add_observer(context_menu_on_menu_event)
        .add_observer(context_menu_on_secondary_click)
        .add_observer(context_menu_on_key);
}

fn context_menu_on_add(
    add: On<Add<ContextMenu>>,
    mut q_menus: Query<(Entity, &mut ContextMenu)>,
    focus: Option<Res<InputFocus>>,
    mut commands: Commands,
) {
    for (menu, mut context_menu) in &mut q_menus {
        if menu == add.entity {
            context_menu.previous_focus = focus.as_ref().and_then(|focus| focus.get());
        } else {
            commands.entity(menu).try_despawn();
        }
    }
}

fn context_menu_on_menu_event(
    mut ev: On<MenuEvent>,
    q_menus: Query<&ContextMenu>,
    q_entities: Query<()>,
    focus: Option<ResMut<InputFocus>>,
    mut commands: Commands,
) {
    let root = ev.event_target();
    let Ok(menu) = q_menus.get(root) else {
        return;
    };
    ev.propagate(false);
    match ev.action {
        MenuAction::CloseAll | MenuAction::Close => {
            commands.entity(root).try_despawn();
        }
        MenuAction::FocusRoot => {
            if let Some(mut focus) = focus {
                match menu
                    .previous_focus
                    .filter(|entity| q_entities.contains(*entity))
                {
                    Some(entity) => focus.set(entity, FocusCause::Navigated),
                    None => focus.clear(),
                }
            }
        }
        MenuAction::Open(_) | MenuAction::Toggle => {}
    }
}

fn context_menu_on_secondary_click(
    mut click: On<PointerClick>,
    q_target: Query<(Option<&ComputedNode>, Option<&ComputedUiTargetCamera>), With<HasContextMenu>>,
    q_camera: Query<&Camera>,
    mut commands: Commands,
) {
    if click.button != PointerButton::Secondary {
        return;
    }
    let Ok((node, camera)) = q_target.get(click.entity) else {
        return;
    };
    click.propagate(false);
    let camera = camera.and_then(ComputedUiTargetCamera::get);
    let camera_info = camera.and_then(|camera| q_camera.get(camera).ok());
    let mut physical = click.pointer.position
        * camera_info
            .and_then(Camera::target_scaling_factor)
            .unwrap_or(1.0);
    if let Some(viewport) = camera_info.and_then(Camera::physical_viewport_rect) {
        physical -= viewport.min.as_vec2();
    }
    commands.trigger(ContextMenuRequest {
        entity: click.entity,
        position: physical * node.map_or(1.0, |node| node.inverse_scale_factor),
        camera,
    });
}

/// Closes the open context menus whose owner is gone, and every one when a window loses focus.
fn close_context_menus(
    q_menus: Query<(Entity, &ContextMenu)>,
    q_entities: Query<()>,
    mut focused: MessageReader<WindowFocused>,
    mut commands: Commands,
) {
    let window_lost_focus = focused.read().any(|focused| !focused.focused);
    for (menu, context_menu) in &q_menus {
        if window_lost_focus || !q_entities.contains(context_menu.owner) {
            commands.entity(menu).try_despawn();
        }
    }
}

fn context_menu_on_key(
    mut ev: On<FocusedInput<KeyboardInput>>,
    q_target: Query<
        (
            Option<&ComputedNode>,
            Option<&UiGlobalTransform>,
            Option<&ComputedUiTargetCamera>,
        ),
        With<HasContextMenu>,
    >,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    mut commands: Commands,
) {
    let entity = ev.focused_entity;
    let Ok((node, transform, camera)) = q_target.get(entity) else {
        return;
    };
    let input = &ev.input;
    if input.repeat || input.state != ButtonState::Pressed {
        return;
    }
    let shift =
        keys.is_some_and(|keys| keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]));
    if !(input.key_code == KeyCode::ContextMenu || (input.key_code == KeyCode::F10 && shift)) {
        return;
    }
    ev.propagate(false);
    let position = match (node, transform) {
        (Some(node), Some(transform)) => {
            let size = node.size();
            (transform.translation + Vec2::new(-0.5 * size.x, 0.5 * size.y))
                * node.inverse_scale_factor
        }
        _ => Vec2::ZERO,
    };
    commands.trigger(ContextMenuRequest {
        entity,
        position,
        camera: camera.and_then(ComputedUiTargetCamera::get),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        popover::PopoverPlugin, Activate, MenuFocusState, MenuItem, MenuPlugin, MenuPopup,
    };
    use bevy_app::TaskPoolPlugin;
    use bevy_asset::{AssetApp, AssetPlugin};
    use bevy_camera::{
        ComputedCameraValues, NormalizedRenderTarget, RenderTarget, RenderTargetInfo, Viewport,
    };
    use bevy_ecs::{hierarchy::ChildOf, resource::Resource};
    use bevy_input::{keyboard::Key, InputPlugin};
    use bevy_input_focus::{tab_navigation::TabIndex, InputDispatchPlugin, InputFocusPlugin};
    use bevy_math::UVec2;
    use bevy_picking::{
        backend::HitData,
        events::{Pointer, PointerPress, PointerRelease},
        pointer::{Location, PointerId},
    };
    use bevy_ui::{UiPlugin, UiTargetCamera};
    use bevy_window::{PrimaryWindow, Window};
    use core::time::Duration;

    const SIZE: UVec2 = UVec2::new(400, 300);
    const POPUP: Vec2 = Vec2::new(100.0, 80.0);

    #[derive(Resource, Default)]
    struct Activated(Vec<Entity>);

    /// The popup and first item of the last context menu the test observer spawned.
    #[derive(Resource, Default)]
    struct Spawned(Option<(Entity, Entity, Entity)>);

    fn spawn_menu(
        request: On<ContextMenuRequest>,
        mut spawned: ResMut<Spawned>,
        mut commands: Commands,
    ) {
        let mut root = commands.spawn((
            ContextMenu::new(request.entity),
            ContextMenu::node(request.position),
        ));
        if let Some(camera) = request.camera {
            root.insert(UiTargetCamera(camera));
        }
        let root = root.id();
        let popup = commands
            .spawn((
                MenuPopup::default(),
                ContextMenu::popover(),
                MenuFocusState::Opening(bevy_input_focus::tab_navigation::NavAction::First),
                Node {
                    width: px(POPUP.x),
                    height: px(POPUP.y),
                    ..Default::default()
                },
                ChildOf(root),
            ))
            .id();
        let item = commands.spawn((MenuItem, TabIndex(0), ChildOf(popup))).id();
        spawned.0 = Some((root, popup, item));
    }

    struct Fixture {
        app: App,
        window: Entity,
        target: Entity,
        other: Entity,
    }

    /// A UI the size of [`SIZE`] holding two entities with context menus, with focus on the first.
    fn fixture() -> Fixture {
        fixture_with(1.0, None)
    }

    /// The [`fixture`] with a [`UiScale`](bevy_ui::UiScale) and a camera viewport.
    fn fixture_with(ui_scale: f32, viewport: Option<Viewport>) -> Fixture {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            AssetPlugin::default(),
            bevy_transform::TransformPlugin,
            bevy_text::TextPlugin,
            UiPlugin,
            InputPlugin,
            InputFocusPlugin,
            InputDispatchPlugin,
            MenuPlugin,
            PopoverPlugin,
        ))
        .init_asset::<bevy_image::Image>()
        .init_asset::<bevy_image::TextureAtlasLayout>()
        .init_resource::<bevy_picking::hover::HoverMap>()
        .init_resource::<bevy_picking::events::PointerState>()
        .add_message::<bevy_picking::pointer::PointerInput>()
        .add_message::<bevy_picking::backend::PointerHits>()
        .init_resource::<bevy_time::Time<bevy_time::Real>>()
        .init_resource::<Activated>()
        .init_resource::<Spawned>()
        .add_observer(spawn_menu)
        .add_observer(|activate: On<Activate>, mut activated: ResMut<Activated>| {
            activated.0.push(activate.entity);
        });
        app.insert_resource(bevy_ui::UiScale(ui_scale));
        let world = app.world_mut();
        let window = world.spawn((Window::default(), PrimaryWindow)).id();
        let camera = world
            .spawn((
                Camera {
                    computed: ComputedCameraValues {
                        target_info: Some(RenderTargetInfo {
                            physical_size: SIZE,
                            scale_factor: 1.0,
                        }),
                        ..Default::default()
                    },
                    viewport,
                    ..Default::default()
                },
                RenderTarget::None { size: SIZE },
            ))
            .id();
        let root = world
            .spawn((
                UiTargetCamera(camera),
                Node {
                    width: px(SIZE.x),
                    height: px(SIZE.y),
                    ..Default::default()
                },
            ))
            .id();
        let half = || Node {
            width: px(SIZE.x / 2),
            height: px(SIZE.y),
            ..Default::default()
        };
        let target = world
            .spawn((HasContextMenu, TabIndex(0), half(), ChildOf(root)))
            .id();
        let other = world
            .spawn((HasContextMenu, TabIndex(0), half(), ChildOf(root)))
            .id();
        world
            .resource_mut::<InputFocus>()
            .set(target, FocusCause::Navigated);
        app.update();
        Fixture {
            app,
            window,
            target,
            other,
        }
    }

    fn pointer(position: Vec2) -> Pointer {
        Pointer::new(
            PointerId::Mouse,
            Location {
                target: NormalizedRenderTarget::None {
                    width: SIZE.x,
                    height: SIZE.y,
                },
                position,
            },
        )
    }

    fn click(f: &mut Fixture, target: Entity, button: PointerButton, position: Vec2) {
        let hit = HitData::new(f.window, 0.0, None, None);
        let world = f.app.world_mut();
        world.trigger(PointerPress {
            entity: target,
            pointer: pointer(position),
            button,
            hit: hit.clone(),
            count: 1,
        });
        world.flush();
        world.trigger(PointerClick {
            entity: target,
            pointer: pointer(position),
            button,
            hit: hit.clone(),
            duration: Duration::from_millis(10),
            count: 1,
        });
        world.flush();
        world.trigger(PointerRelease {
            entity: target,
            pointer: pointer(position),
            button,
            hit,
        });
        f.app.update();
    }

    fn press_key(f: &mut Fixture, key_code: KeyCode, logical_key: Key) {
        let window = f.window;
        f.app.world_mut().write_message(KeyboardInput {
            key_code,
            logical_key,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window,
        });
        f.app.update();
    }

    fn spawned(f: &Fixture) -> (Entity, Entity, Entity) {
        f.app.world().resource::<Spawned>().0.unwrap()
    }

    fn is_open(f: &Fixture, root: Entity) -> bool {
        f.app.world().get_entity(root).is_ok()
    }

    /// The rectangle the popup covers, in logical pixels.
    fn popup_rect(f: &Fixture) -> bevy_math::Rect {
        let (_, popup, _) = spawned(f);
        let world = f.app.world();
        let center = world.get::<UiGlobalTransform>(popup).unwrap().translation;
        bevy_math::Rect::from_center_size(center, world.get::<ComputedNode>(popup).unwrap().size())
    }

    #[test]
    fn secondary_click_opens_the_menu_below_and_right_of_the_pointer() {
        let mut f = fixture();
        let target = f.target;

        click(
            &mut f,
            target,
            PointerButton::Secondary,
            Vec2::new(40.0, 30.0),
        );

        let (root, _, item) = spawned(&f);
        assert_eq!(
            f.app.world().get::<ContextMenu>(root).unwrap().owner,
            target
        );
        assert_eq!(popup_rect(&f).min, Vec2::new(40.0, 30.0));
        assert_eq!(f.app.world().resource::<InputFocus>().get(), Some(item));
    }

    #[test]
    fn menu_near_the_bottom_right_corner_opens_above_and_left_of_the_pointer() {
        let mut f = fixture();
        let other = f.other;
        let corner = SIZE.as_vec2() - Vec2::new(10.0, 10.0);

        click(&mut f, other, PointerButton::Secondary, corner);

        let rect = popup_rect(&f);
        assert_eq!(rect.max, corner);
        assert_eq!(rect.size(), POPUP);
    }

    #[test]
    fn primary_click_does_not_open_a_menu() {
        let mut f = fixture();
        let target = f.target;

        click(
            &mut f,
            target,
            PointerButton::Primary,
            Vec2::new(40.0, 30.0),
        );

        assert!(f.app.world().resource::<Spawned>().0.is_none());
    }

    #[test]
    fn escape_closes_the_menu_and_restores_focus() {
        let mut f = fixture();
        let target = f.target;
        click(
            &mut f,
            target,
            PointerButton::Secondary,
            Vec2::new(40.0, 30.0),
        );
        let (root, _, _) = spawned(&f);

        press_key(&mut f, KeyCode::Escape, Key::Escape);

        assert!(!is_open(&f, root));
        assert_eq!(f.app.world().resource::<InputFocus>().get(), Some(target));
    }

    #[test]
    fn focus_moving_outside_closes_the_menu() {
        let mut f = fixture();
        let (target, other) = (f.target, f.other);
        click(
            &mut f,
            target,
            PointerButton::Secondary,
            Vec2::new(40.0, 30.0),
        );
        let (root, _, _) = spawned(&f);

        f.app
            .world_mut()
            .resource_mut::<InputFocus>()
            .set(other, FocusCause::Navigated);
        f.app.update();

        assert!(!is_open(&f, root));
        assert_eq!(f.app.world().resource::<InputFocus>().get(), Some(other));
    }

    #[test]
    fn opening_a_second_menu_closes_the_first() {
        let mut f = fixture();
        let (target, other) = (f.target, f.other);
        click(
            &mut f,
            target,
            PointerButton::Secondary,
            Vec2::new(40.0, 30.0),
        );
        let (first, _, _) = spawned(&f);

        click(
            &mut f,
            other,
            PointerButton::Secondary,
            Vec2::new(240.0, 30.0),
        );
        let (second, _, _) = spawned(&f);

        assert!(!is_open(&f, first));
        assert!(is_open(&f, second));
        let world = f.app.world_mut();
        assert_eq!(world.query::<&ContextMenu>().iter(world).count(), 1);
    }

    #[test]
    fn activating_an_item_closes_the_menu_and_activates_it() {
        let mut f = fixture();
        let target = f.target;
        click(
            &mut f,
            target,
            PointerButton::Secondary,
            Vec2::new(40.0, 30.0),
        );
        let (root, _, item) = spawned(&f);

        click(&mut f, item, PointerButton::Primary, Vec2::new(50.0, 40.0));

        assert_eq!(f.app.world().resource::<Activated>().0, vec![item]);
        assert!(!is_open(&f, root));
        assert_eq!(f.app.world().resource::<InputFocus>().get(), Some(target));
    }

    #[test]
    fn menu_key_opens_the_menu_at_the_focused_entity() {
        let mut f = fixture();
        let other = f.other;
        f.app
            .world_mut()
            .resource_mut::<InputFocus>()
            .set(other, FocusCause::Navigated);
        f.app.update();

        press_key(&mut f, KeyCode::ContextMenu, Key::ContextMenu);

        let (root, _, _) = spawned(&f);
        assert_eq!(f.app.world().get::<ContextMenu>(root).unwrap().owner, other);
        let rect = popup_rect(&f);
        assert_eq!(rect.min.x, SIZE.x as f32 / 2.0);
        assert_eq!(rect.max.y, SIZE.y as f32);
    }

    fn root_position(f: &Fixture) -> (bevy_ui::Val, bevy_ui::Val) {
        let (root, _, _) = spawned(f);
        let node = f.app.world().get::<Node>(root).unwrap();
        (node.left, node.top)
    }

    #[test]
    fn menu_opens_at_the_pointer_with_a_ui_scale() {
        let mut f = fixture_with(2.0, None);
        let target = f.target;

        click(
            &mut f,
            target,
            PointerButton::Secondary,
            Vec2::new(40.0, 30.0),
        );

        assert_eq!(root_position(&f), (px(20), px(15)));
        assert_eq!(popup_rect(&f).min, Vec2::new(40.0, 30.0));
    }

    #[test]
    fn menu_opens_at_the_pointer_in_a_camera_viewport() {
        let mut f = fixture_with(
            1.0,
            Some(Viewport {
                physical_position: UVec2::new(100, 50),
                physical_size: UVec2::new(300, 250),
                ..Default::default()
            }),
        );
        let target = f.target;

        click(
            &mut f,
            target,
            PointerButton::Secondary,
            Vec2::new(140.0, 80.0),
        );

        assert_eq!(root_position(&f), (px(40), px(30)));
        assert_eq!(popup_rect(&f).min, Vec2::new(40.0, 30.0));
    }

    #[test]
    fn despawning_the_owner_closes_the_menu() {
        let mut f = fixture();
        let target = f.target;
        click(
            &mut f,
            target,
            PointerButton::Secondary,
            Vec2::new(40.0, 30.0),
        );
        let (root, _, _) = spawned(&f);

        f.app.world_mut().entity_mut(target).despawn();
        f.app.update();

        assert!(!is_open(&f, root));
    }

    #[test]
    fn a_window_losing_focus_closes_the_menu() {
        let mut f = fixture();
        let (target, window) = (f.target, f.window);
        click(
            &mut f,
            target,
            PointerButton::Secondary,
            Vec2::new(40.0, 30.0),
        );
        let (root, _, _) = spawned(&f);

        f.app.world_mut().write_message(WindowFocused {
            window,
            focused: false,
        });
        f.app.update();

        assert!(!is_open(&f, root));
    }
}
