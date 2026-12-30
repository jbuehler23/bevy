use bevy_app::{Plugin, PostUpdate};
use bevy_ecs::{
    change_detection::DetectChanges,
    component::Component,
    entity::Entity,
    hierarchy::{ChildOf, Children},
    lifecycle::RemovedComponents,
    query::{Added, Changed, Has, Or, QueryData, With},
    reflect::ReflectComponent,
    schedule::IntoScheduleConfigs as _,
    system::{Commands, Query, Res},
    template::{EntityTemplate, OptionTemplate},
};
use bevy_input_focus::{InputFocus, InputFocusVisible};
use bevy_math::Rot2;
use bevy_picking::{cursor::EntityCursor, hover::Hovered};
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_scene::{bsn, bsn_list, Scene, SceneComponent, SceneList};
use bevy_text::{FontSourceTemplate, FontWeight};
use bevy_ui::{
    px, AlignItems, BorderRadius, Display, Expandable, Expanded, FlexDirection,
    InteractionDisabled, JustifyContent, Node, Outline, Overflow, PositionType, Selected, UiRect,
    UiTransform,
};
use bevy_ui_widgets::{
    ControlOrientation, MenuFocusSystem, ScrollArea, SelectedTreeItem, TreeItem, TreeItemChildren,
    TreeItemHeader, TreeItemToggle, TreeView,
};

use crate::{
    constants::{fonts, icons, size},
    controls::{FeathersScrollbar, ScrollbarGutter},
    display::icon,
    font_styles::InheritableFont,
    theme::{InheritableThemeTextColor, SurfaceLevel, ThemeBackgroundColor, ThemeToken, UiTheme},
    tokens, FeathersSystems,
};

const INDENT_STEP: f32 = 17.0;
const ROW_PADDING: f32 = 3.0;
const MIN_ROW_HEIGHT: f32 = 21.0;
const TOGGLE_SIZE: f32 = 15.0;
const SCROLLBAR_WIDTH: f32 = 4.0;
const SCROLLBAR_ROOM: f32 = 8.0;

/// A container that displays a hierarchy of expandable rows.
///
/// A more complete explanation of how to control this widget can be found in the documentation
/// for [`TreeView`] and [`bevy_ui_widgets`].
#[derive(SceneComponent, Default, Clone, Reflect)]
#[scene(FeathersTreeViewProps)]
#[reflect(Component, Clone, Default)]
pub struct FeathersTreeView;

/// Props used to construct a [`FeathersTreeView`] scene.
pub struct FeathersTreeViewProps {
    /// The initially selected row of the tree.
    pub selected: OptionTemplate<EntityTemplate>,
    /// The top-level rows of the tree.
    pub rows: Box<dyn SceneList>,
    /// Draws the scrollbar in the padding of the parent, so the rows are as wide as the tree view.
    pub scrollbar_outside: bool,
}

impl Default for FeathersTreeViewProps {
    fn default() -> Self {
        Self {
            selected: OptionTemplate::None,
            rows: Box::new(bsn_list! {}),
            scrollbar_outside: false,
        }
    }
}

impl FeathersTreeView {
    /// Scene function for tree view.
    pub fn scene(props: FeathersTreeViewProps) -> impl Scene {
        let (side, room, scrollbar_right) = match props.scrollbar_outside {
            true => (0.0, 0.0, -SCROLLBAR_WIDTH - 1.0),
            false => (2.0, SCROLLBAR_ROOM, 2.0),
        };
        bsn! {
            Node {
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Stretch,
                justify_content: JustifyContent::Start,
                padding: UiRect {
                    top: px(2),
                    bottom: px(2),
                    left: px(side),
                    right: px(room),
                },
            }
            ScrollbarGutter(px(room))
            TreeView
            SelectedTreeItem({props.selected})
            Children [
                #inner
                Node {
                    display: Display::Flex,
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Stretch,
                    justify_content: JustifyContent::Start,
                    overflow: Overflow::scroll_y(),
                }
                ScrollArea
                TreeItemChildren
                Children [
                    {props.rows}
                ]
                --
                @FeathersScrollbar {
                    @target: #inner,
                    @orientation: {ControlOrientation::Vertical}
                }
                Node {
                    position_type: PositionType::Absolute,
                    right: px(scrollbar_right),
                    top: px(0),
                    bottom: px(0),
                    width: px(SCROLLBAR_WIDTH),
                }
            ]
        }
    }
}

/// A row of a [`FeathersTreeView`], made of a header line and a container of child rows.
#[derive(SceneComponent, Default, Clone, Reflect)]
#[scene(FeathersTreeItemProps)]
#[reflect(Component, Clone, Default)]
pub struct FeathersTreeItem;

/// Props used to construct a [`FeathersTreeItem`] scene.
pub struct FeathersTreeItemProps {
    /// Content shown on the header line, after the disclosure toggle.
    pub label: Box<dyn SceneList>,
    /// Child rows, shown while the row is expanded.
    pub children: Box<dyn SceneList>,
    /// Whether the row can be expanded.
    /// Set this for rows whose child rows are populated later, such as on first expand.
    pub expandable: bool,
}

impl Default for FeathersTreeItemProps {
    fn default() -> Self {
        Self {
            label: Box::new(bsn_list! {}),
            children: Box::new(bsn_list! {}),
            expandable: false,
        }
    }
}

impl FeathersTreeItem {
    /// Scene function for tree row.
    pub fn scene(props: FeathersTreeItemProps) -> impl Scene {
        bsn! {
            Node {
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Stretch,
            }
            TreeItem {
                expandable: {props.expandable},
            }
            Children [
                TreeItemHeader
                FeathersTreeItemHeader
                Node {
                    min_height: px(MIN_ROW_HEIGHT),
                    display: Display::Flex,
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: px(4),
                    padding: UiRect::axes(px(ROW_PADDING), px(2)),
                    border_radius: {BorderRadius::all(px(4))},
                }
                Hovered
                ThemeBackgroundColor(tokens::LISTROW_BG)
                InheritableThemeTextColor(tokens::LISTROW_TEXT)
                EntityCursor::System(bevy_window::SystemCursorIcon::Pointer)
                InheritableFont {
                    font: FontSourceTemplate::Families(fonts::SANS),
                    font_size: size::SMALL_FONT,
                    weight: FontWeight::NORMAL,
                }
                Children [
                    FeathersTreeItemToggle
                    TreeItemToggle
                    Node {
                        width: px(TOGGLE_SIZE),
                        height: px(TOGGLE_SIZE),
                        flex_shrink: 0.0,
                        display: Display::Flex,
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                    }
                    Children [
                        @icon(icons::CHEVRON_RIGHT)
                        FeathersTreeItemChevron
                    ]
                    --
                    {props.label}
                ]
                --
                TreeItemChildren
                FeathersTreeItemChildren
                Node {
                    display: Display::None,
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Stretch,
                }
                Children [
                    {props.children}
                ]
            ]
        }
    }
}

/// A [`FeathersTreeItem`] that is shaded while its child rows are not shown.
#[derive(Component, Default, Clone, Copy, Debug, Reflect)]
#[reflect(Component, Clone, Default, Debug)]
pub struct FeathersTreeItemShaded;

/// A [`FeathersTreeItem`] that is drawn at half opacity.
#[derive(Component, Default, Clone, Copy, Debug, Reflect)]
#[reflect(Component, Clone, Default, Debug)]
pub struct FeathersTreeItemDimmed;

/// A [`FeathersTreeItem`] that is a heading. Its child rows are not indented.
#[derive(Component, Default, Clone, Copy, Debug, Reflect)]
#[reflect(Component, Clone, Default, Debug)]
pub struct FeathersTreeHeading;

/// The header line of a [`FeathersTreeItem`], carrying the row background and focus ring.
#[derive(Component, Default, Clone, Reflect)]
#[reflect(Component, Clone, Default)]
pub struct FeathersTreeItemHeader;

/// The disclosure control of a [`FeathersTreeItem`].
#[derive(Component, Default, Clone, Reflect)]
#[reflect(Component, Clone, Default)]
pub struct FeathersTreeItemToggle;

/// The chevron displayed inside a [`FeathersTreeItemToggle`].
#[derive(Component, Default, Clone, Reflect)]
#[reflect(Component, Clone, Default)]
pub struct FeathersTreeItemChevron;

/// The child row container of a [`FeathersTreeItem`].
#[derive(Component, Default, Clone, Reflect)]
#[reflect(Component, Clone, Default)]
pub struct FeathersTreeItemChildren;

#[derive(QueryData)]
struct RowLook {
    disabled: Has<InteractionDisabled>,
    selected: Has<Selected>,
    expanded: Has<Expanded>,
    shaded: Has<FeathersTreeItemShaded>,
    dimmed: Has<FeathersTreeItemDimmed>,
}

impl RowLookItem<'_, '_> {
    fn background(&self, hovered: bool) -> ThemeToken {
        let shaded = self.shaded && !self.expanded;
        match (self.disabled, self.selected, hovered) {
            (false, true, _) => tokens::TREE_ROW_BG_SELECTED,
            (false, false, true) if shaded => tokens::TREE_ROW_BG_SHADED_HOVER,
            (false, false, true) => tokens::LISTROW_BG_HOVER,
            _ if shaded && self.dimmed => tokens::TREE_ROW_BG_SHADED_DIMMED,
            _ if shaded => tokens::TREE_ROW_BG_SHADED,
            _ => tokens::LISTROW_BG,
        }
    }

    fn text(&self) -> ThemeToken {
        match (self.disabled, self.dimmed) {
            (true, _) => tokens::LISTROW_TEXT_DISABLED,
            (false, true) => tokens::LISTROW_TEXT_DIMMED,
            (false, false) => tokens::LISTROW_TEXT,
        }
    }

    fn cursor(&self) -> EntityCursor {
        EntityCursor::System(match self.disabled {
            true => bevy_window::SystemCursorIcon::NotAllowed,
            false => bevy_window::SystemCursorIcon::Pointer,
        })
    }
}

#[derive(QueryData)]
struct HeaderLook {
    entity: Entity,
    hovered: &'static Hovered,
    background: &'static ThemeBackgroundColor,
    text: &'static InheritableThemeTextColor,
    cursor: &'static EntityCursor,
}

type RowQuery<'w, 's> = Query<'w, 's, (&'static Children, RowLook), With<FeathersTreeItem>>;

type HeaderQuery<'w, 's> = Query<'w, 's, HeaderLook, With<FeathersTreeItemHeader>>;

type ToggleQuery<'w, 's> =
    Query<'w, 's, (&'static mut UiTransform, &'static Children), With<FeathersTreeItemToggle>>;

fn update_row_styles(
    rows: RowQuery,
    changed: Query<
        Entity,
        (
            With<FeathersTreeItem>,
            Or<(
                Added<FeathersTreeItem>,
                Added<Selected>,
                Added<Expanded>,
                Added<InteractionDisabled>,
                Added<FeathersTreeItemShaded>,
                Added<FeathersTreeItemDimmed>,
            )>,
        ),
    >,
    headers: HeaderQuery,
    mut commands: Commands,
) {
    for row in changed.iter() {
        set_row_styles(row, &rows, &headers, &mut commands);
    }
}

fn update_row_styles_remove(
    rows: RowQuery,
    headers: HeaderQuery,
    mut removed_selected: RemovedComponents<Selected>,
    mut removed_expanded: RemovedComponents<Expanded>,
    mut removed_disabled: RemovedComponents<InteractionDisabled>,
    mut removed_shaded: RemovedComponents<FeathersTreeItemShaded>,
    mut removed_dimmed: RemovedComponents<FeathersTreeItemDimmed>,
    mut commands: Commands,
) {
    removed_selected
        .read()
        .chain(removed_expanded.read())
        .chain(removed_disabled.read())
        .chain(removed_shaded.read())
        .chain(removed_dimmed.read())
        .for_each(|row| set_row_styles(row, &rows, &headers, &mut commands));
}

fn update_row_hover(
    headers: Query<(&ChildOf, HeaderLook), (With<FeathersTreeItemHeader>, Changed<Hovered>)>,
    rows: Query<RowLook, With<FeathersTreeItem>>,
    mut commands: Commands,
) {
    for (child_of, header) in headers.iter() {
        if let Ok(row) = rows.get(child_of.parent()) {
            set_header_styles(&header, &row, &mut commands);
        }
    }
}

fn set_row_styles(row: Entity, rows: &RowQuery, headers: &HeaderQuery, commands: &mut Commands) {
    let Ok((row_children, look)) = rows.get(row) else {
        return;
    };
    for child in row_children.iter().copied() {
        if let Ok(header) = headers.get(child) {
            set_header_styles(&header, &look, commands);
        }
    }
}

fn set_header_styles(header: &HeaderLookItem, row: &RowLookItem, commands: &mut Commands) {
    let background = row.background(header.hovered.0);
    if header.background.0 != background {
        commands
            .entity(header.entity)
            .insert(ThemeBackgroundColor(background));
    }
    let text = row.text();
    if header.text.0 != text {
        commands
            .entity(header.entity)
            .insert(InheritableThemeTextColor(text));
    }
    let cursor = row.cursor();
    if *header.cursor != cursor {
        commands.entity(header.entity).insert(cursor);
    }
}

fn update_toggle_styles(
    changed: Query<
        (&Children, Has<Expanded>, Has<Expandable>),
        (
            With<FeathersTreeItem>,
            Or<(Added<FeathersTreeItem>, Added<Expanded>, Added<Expandable>)>,
        ),
    >,
    children: Query<&Children>,
    mut toggles: ToggleQuery,
    mut chevrons: Query<&mut Node, With<FeathersTreeItemChevron>>,
) {
    for (row_children, expanded, expandable) in changed.iter() {
        set_toggle_styles(
            row_children,
            expanded,
            expandable,
            &children,
            &mut toggles,
            &mut chevrons,
        );
    }
}

fn update_toggle_styles_remove(
    rows: Query<(&Children, Has<Expanded>, Has<Expandable>), With<FeathersTreeItem>>,
    children: Query<&Children>,
    mut toggles: ToggleQuery,
    mut chevrons: Query<&mut Node, With<FeathersTreeItemChevron>>,
    mut removed_expanded: RemovedComponents<Expanded>,
    mut removed_expandable: RemovedComponents<Expandable>,
) {
    removed_expanded
        .read()
        .chain(removed_expandable.read())
        .for_each(|row| {
            if let Ok((row_children, expanded, expandable)) = rows.get(row) {
                set_toggle_styles(
                    row_children,
                    expanded,
                    expandable,
                    &children,
                    &mut toggles,
                    &mut chevrons,
                );
            }
        });
}

fn set_toggle_styles(
    row_children: &Children,
    expanded: bool,
    expandable: bool,
    children: &Query<&Children>,
    toggles: &mut ToggleQuery,
    chevrons: &mut Query<&mut Node, With<FeathersTreeItemChevron>>,
) {
    let Some(toggle) = row_children
        .iter()
        .copied()
        .filter_map(|child| children.get(child).ok())
        .flat_map(|header_children| header_children.iter().copied())
        .find(|candidate| toggles.contains(*candidate))
    else {
        return;
    };

    let rotation = match expanded {
        true => Rot2::turn_fraction(0.25),
        false => Rot2::turn_fraction(0.0),
    };
    let chevron_display = match expandable {
        true => Display::Flex,
        false => Display::None,
    };

    if let Ok((mut transform, toggle_children)) = toggles.get_mut(toggle) {
        if transform.rotation != rotation {
            transform.rotation = rotation;
        }
        for chevron in toggle_children.iter().copied() {
            if let Ok(mut node) = chevrons.get_mut(chevron)
                && node.display != chevron_display
            {
                node.display = chevron_display;
            }
        }
    }
}

fn update_children_visibility(
    mut containers: Query<(&mut Node, &ChildOf), With<FeathersTreeItemChildren>>,
    rows: Query<Has<Expanded>, With<FeathersTreeItem>>,
) {
    for (mut node, child_of) in containers.iter_mut() {
        let Ok(expanded) = rows.get(child_of.parent()) else {
            continue;
        };
        let display = match expanded {
            true => Display::Flex,
            false => Display::None,
        };
        if node.display != display {
            node.display = display;
        }
    }
}

fn update_row_indent(
    rows: Query<(Entity, &TreeItem, &Children), Changed<TreeItem>>,
    parents: Query<&ChildOf>,
    headings: Query<(), With<FeathersTreeHeading>>,
    mut headers: Query<&mut Node, With<FeathersTreeItemHeader>>,
) {
    for (row, item, row_children) in rows.iter() {
        let headings = match headings.is_empty() {
            true => 0,
            false => parents
                .iter_ancestors(row)
                .filter(|ancestor| headings.contains(*ancestor))
                .count(),
        };
        let left = px(INDENT_STEP * (item.level as usize).saturating_sub(headings) as f32);
        for child in row_children.iter().copied() {
            if let Ok(mut node) = headers.get_mut(child)
                && node.margin.left != left
            {
                node.margin.left = left;
            }
        }
    }
}

fn update_row_focus(
    focus: Res<InputFocus>,
    focus_visible: Res<InputFocusVisible>,
    theme: Res<UiTheme>,
    headers: Query<(Entity, &ChildOf), With<FeathersTreeItemHeader>>,
    mut commands: Commands,
) {
    if !focus.is_changed() && !focus_visible.is_changed() && !theme.is_changed() {
        return;
    }

    for (header, child_of) in headers.iter() {
        if focus_visible.0 && focus.get() == Some(child_of.parent()) {
            commands.entity(header).insert(Outline {
                color: theme.context_color(&tokens::FOCUS_RING, SurfaceLevel::Base),
                width: px(2),
                offset: px(0),
            });
        } else {
            commands.entity(header).remove::<Outline>();
        }
    }
}

/// Plugin which registers the systems for updating the tree view styles.
pub struct TreeViewPlugin;

impl Plugin for TreeViewPlugin {
    fn build(&self, app: &mut bevy_app::App) {
        app.add_systems(
            PostUpdate,
            (
                update_row_styles,
                update_row_styles_remove,
                update_row_hover,
                update_toggle_styles,
                update_toggle_styles_remove,
                update_children_visibility,
                update_row_indent,
                update_row_focus,
            )
                .chain()
                .after(MenuFocusSystem)
                .in_set(FeathersSystems),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_app::{App, Update};
    use bevy_ecs::{system::RunSystemOnce, world::World};

    #[test]
    fn rows_indent_with_a_margin_so_the_background_starts_at_the_row() {
        let mut world = World::new();
        let row = world
            .spawn(TreeItem {
                expandable: false,
                level: 2,
            })
            .id();
        let header = world
            .spawn((
                FeathersTreeItemHeader,
                Node {
                    padding: UiRect::left(px(ROW_PADDING)),
                    ..Default::default()
                },
                ChildOf(row),
            ))
            .id();
        world.run_system_once(update_row_indent).unwrap();

        let node = world.get::<Node>(header).unwrap();
        assert_eq!(node.margin.left, px(2.0 * INDENT_STEP));
        assert_eq!(node.padding.left, px(ROW_PADDING));
    }

    #[test]
    fn rows_below_a_heading_start_at_its_left() {
        let mut world = World::new();
        let row = |world: &mut World, level| {
            let row = world.spawn(TreeItem {
                expandable: false,
                level,
            });
            let row = row.id();
            let header = world
                .spawn((FeathersTreeItemHeader, Node::default(), ChildOf(row)))
                .id();
            (row, header)
        };
        let (heading, _) = row(&mut world, 0);
        world.entity_mut(heading).insert(FeathersTreeHeading);
        let (top, top_header) = row(&mut world, 1);
        let (nested, nested_header) = row(&mut world, 2);
        world.entity_mut(top).insert(ChildOf(heading));
        world.entity_mut(nested).insert(ChildOf(top));
        world.run_system_once(update_row_indent).unwrap();

        let left = |header| world.get::<Node>(header).unwrap().margin.left;
        assert_eq!(left(top_header), px(0));
        assert_eq!(left(nested_header), px(INDENT_STEP));
    }

    #[test]
    fn shaded_rows_lose_the_shade_while_expanded() {
        let mut app = App::new();
        app.add_systems(
            Update,
            (update_row_styles, update_row_styles_remove).chain(),
        );
        let row = app
            .world_mut()
            .spawn((FeathersTreeItem, FeathersTreeItemShaded))
            .id();
        let header = app
            .world_mut()
            .spawn((
                FeathersTreeItemHeader,
                Hovered(false),
                ThemeBackgroundColor(tokens::LISTROW_BG),
                InheritableThemeTextColor(tokens::LISTROW_TEXT),
                EntityCursor::default(),
                ChildOf(row),
            ))
            .id();
        let look = |app: &mut App| {
            app.update();
            let header = app.world().entity(header);
            (
                header.get::<ThemeBackgroundColor>().unwrap().0.clone(),
                header.get::<InheritableThemeTextColor>().unwrap().0.clone(),
            )
        };
        assert_eq!(
            look(&mut app),
            (tokens::TREE_ROW_BG_SHADED, tokens::LISTROW_TEXT)
        );

        app.world_mut()
            .entity_mut(row)
            .insert(FeathersTreeItemDimmed);
        assert_eq!(
            look(&mut app),
            (
                tokens::TREE_ROW_BG_SHADED_DIMMED,
                tokens::LISTROW_TEXT_DIMMED
            )
        );

        app.world_mut().entity_mut(row).insert(Expanded);
        assert_eq!(
            look(&mut app),
            (tokens::LISTROW_BG, tokens::LISTROW_TEXT_DIMMED)
        );

        app.world_mut()
            .entity_mut(row)
            .remove::<(Expanded, FeathersTreeItemDimmed)>();
        assert_eq!(
            look(&mut app),
            (tokens::TREE_ROW_BG_SHADED, tokens::LISTROW_TEXT)
        );
    }
}
