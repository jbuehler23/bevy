use alloc::{
    borrow::ToOwned,
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::Propagate;
use bevy_asset::AssetServer;
use bevy_color::Color;
use bevy_ecs::{prelude::*, template::template};
use bevy_feathers::{
    constants::{fonts, icons::CHEVRON_DOWN, icons::CHEVRON_RIGHT, size},
    containers::subpane_body,
    controls::{
        ButtonVariant, FeathersMenu, FeathersMenuIconButton, FeathersMenuItemCheckbox,
        FeathersMenuPopup, FeathersPane, FeathersScrollbar, FeathersSplitPane,
        FeathersSplitPaneHandle, FeathersTextInput, FeathersTextInputContainer, FeathersToolButton,
    },
    display::{caption, icon, label_dim, SvgIcon, ThemedIcon},
    font_styles::InheritableFont,
    theme::{
        SurfaceLevel, ThemeBackgroundColor, ThemeBorderColor, ThemeContext, ThemeTextColor,
        ThemedText,
    },
    tokens,
};
use bevy_input::{
    keyboard::{KeyCode, KeyboardInput},
    ButtonState,
};
use bevy_input_focus::{tab_navigation::TabIndex, FocusedInput};
use bevy_inspector::{icons, operation_tooltip::operation_tooltip};
use bevy_operations::{menu::OperationContextMenu, prelude::*};
use bevy_picking::{
    events::{PointerClick, PointerPress},
    hover::Hovered,
    pointer::PointerButton,
    Pickable,
};
use bevy_scene::prelude::*;
use bevy_text::{
    EditableText, FontSize, FontSource, FontSourceTemplate, FontWeight, Justify, LineBreak,
    Placeholder, TextEditChange, TextFont, TextLayout,
};
use bevy_ui::{
    percent,
    prelude::AccessibleLabel,
    px,
    widget::{ImageNode, Text},
    AlignItems, BorderRadius, Checked, Display, FlexDirection, JustifyContent, Node, Overflow,
    PositionType, ScrollPosition, UiRect,
};
use bevy_ui_widgets::{
    popover::PopoverSide, split_pane_self_update, ControlOrientation, ScrollToVirtualItem, Tooltip,
    VirtualList, VirtualListItem, VirtualListView,
};

use super::{
    cannot_open,
    listing::{folder_of, name_of, PROJECT},
    names::tile_name,
    picture::PictureNode,
    FileType, FileTypes, FilesScope, FilesView, OpenFile, ProjectFile, ProjectFiles,
    ProjectFilesPlugin, SetFilesScope, SetFilesView, ToggleFileType,
};

const ROW_HEIGHT: f32 = 21.0;
const ROW_GAP: f32 = 2.0;
const TILE_WIDTH: f32 = 96.0;
const TILE_HEIGHT: f32 = 108.0;
const PREVIEW_HEIGHT: f32 = 64.0;
const TILE_PADDING: f32 = 4.0;
const INDENT: f32 = 17.0;
const ROW_PADDING: f32 = 3.0;
const GUIDE_WIDTH: f32 = 3.0;
/// How much is seen of the image of a file that cannot be used in a scene.
const DIMMED: f32 = 0.4;
const ARROW_SIZE: f32 = 15.0;
const ALL_TYPES: &str = "All Types";
pub(super) const ONE_LINE: TextLayout = TextLayout::new(Justify::Left, LineBreak::NoWrap);

/// The root of the panel.
#[derive(Component, Clone, Debug, Default)]
pub(super) struct FilesPanel;

#[derive(Component, Clone, Debug, Default)]
pub(super) struct FolderList;

#[derive(Component, Clone, Debug, Default)]
pub(super) struct FileList;

#[derive(Component, Clone, Debug, Default)]
pub(super) struct FilesSearch;

/// The line with the selected file or the number of files.
#[derive(Component, Clone, Debug, Default)]
pub(super) struct FilesNote;

/// The menu with the types to show, and the types it was made for.
#[derive(Component, Clone, Debug, Default)]
pub(super) struct TypeMenu(Vec<(String, String)>);

/// The button of the [`TypeMenu`].
#[derive(Component, Clone, Debug, Default)]
pub(super) struct TypeMenuButton;

/// An entry of the [`TypeMenu`], with the key of the type.
#[derive(Component, Clone, Debug, Default)]
pub(super) struct TypeMenuItem(String);

#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct ViewButton(FilesView);

#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct ScopeButton(FilesScope);

/// A node in the toolbar for the buttons of other plugins.
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct FilesTools;

/// The buttons that switch between the asset folder and the project.
#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct ScopeSwitch;

/// The path of the file that a tile or a row stands for.
#[derive(Component, Clone, Debug)]
pub(crate) struct FileTile(pub String);

/// The path of the folder that a row stands for.
#[derive(Component, Clone, Debug)]
pub(super) struct FolderRow(pub String);

/// The arrow that shows or hides what is in a folder.
#[derive(Component, Clone, Debug)]
pub(super) struct FolderArrow(String);

/// What an item of the list of files was filled with.
#[derive(Component, Clone, Debug, PartialEq)]
pub(super) struct FilledTile {
    file: ProjectFile,
    view: FilesView,
    /// The folder of the file as it is shown behind the name.
    folder: Option<String>,
}

#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub(super) struct ShownFolder {
    path: String,
    name: String,
    depth: usize,
    is_open: bool,
    has_folders: bool,
    /// For each folder above, whether the open folder is directly in it.
    guides: Vec<bool>,
}

#[cfg(test)]
impl ShownFolder {
    pub(super) fn name_and_depth(&self) -> (String, usize) {
        (self.name.clone(), self.depth)
    }

    pub(super) fn guides(&self) -> &[bool] {
        &self.guides
    }
}

#[cfg(test)]
impl FilledTile {
    pub(super) fn path_and_folder(&self) -> (String, String) {
        let folder = self.folder.clone();
        (self.file.path.clone(), folder.unwrap_or_default())
    }
}

/// The rows of the panel.
#[derive(Resource, Debug, Default)]
pub(super) struct ShownFiles {
    pub folders: Vec<ShownFolder>,
    pub files: Vec<ProjectFile>,
    place: (FilesScope, String, String),
}

pub(super) fn files_panel() -> impl Scene {
    bsn! {
        FilesPanel
        @subpane_body()
        Node {
            min_height: px(0),
        }
        Children [
            @toolbar()
            --
            @FeathersSplitPane
            Node {
                flex_grow: 1.0,
                flex_basis: px(0),
                min_height: px(0),
            }
            on(split_pane_self_update)
            Children [
                @FeathersPane { @size: 1.0, @min_size: 120.0 }
                @card()
                Children [
                    #folders
                    FolderList
                    @list(ROW_HEIGHT + ROW_GAP)
                    on(press_folder_key)
                    --
                    @FeathersScrollbar {
                        @target: #folders,
                        @orientation: {ControlOrientation::Vertical}
                    }
                    @scrollbar_place()
                ]
                --
                @FeathersSplitPaneHandle
                --
                @FeathersPane { @size: 4.0, @min_size: 160.0 }
                @card()
                Children [
                    #files
                    FileList
                    @list(TILE_HEIGHT)
                    on(press_file_key)
                    --
                    @FeathersScrollbar {
                        @target: #files,
                        @orientation: {ControlOrientation::Vertical}
                    }
                    @scrollbar_place()
                ]
            ]
            --
            FilesNote
            @label_dim("")
            TextLayout { linebreak: LineBreak::NoWrap }
            Node {
                flex_shrink: 0.0,
            }
        ]
    }
}

fn card() -> impl Scene {
    bsn! {
        Node {
            border: px(1),
            border_radius: px(5),
            padding: px(6),
        }
        ThemeBorderColor(tokens::CARD_BORDER)
    }
}

fn list(item_height: f32) -> impl Scene {
    bsn! {
        VirtualList { item_height: item_height }
        TabIndex(0)
        Node {
            flex_grow: 1.0,
            flex_basis: px(0),
            min_height: px(0),
            flex_direction: FlexDirection::Column,
            overflow: Overflow::scroll_y(),
        }
    }
}

fn scrollbar_place() -> impl Scene {
    bsn! {
        Node {
            position_type: PositionType::Absolute,
            right: px(1),
            top: px(6),
            bottom: px(6),
            width: px(4),
        }
    }
}

fn toolbar() -> impl Scene {
    bsn! {
        Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            flex_shrink: 0.0,
            column_gap: px(4),
        }
        Children [
            ScopeSwitch
            Node {
                display: Display::None,
                column_gap: px(4),
            }
            Children [
                @scope_button("Assets", FilesScope::Assets)
                --
                @scope_button("Project", FilesScope::Project)
            ]
            --
            @FeathersTextInputContainer
            Node {
                flex_grow: 1.0,
                padding: UiRect {
                    left: px(8),
                    right: px(4),
                },
            }
            Propagate::<ThemeContext>(ThemeContext(SurfaceLevel::Base))
            Children [
                FilesSearch
                @FeathersTextInput
                TextFont {
                    font_size: size::SMALL_FONT,
                }
                template(|_| Ok(Placeholder::new("Search all folders...")))
                on(change_search)
                --
                @FeathersMenu
                Node {
                    height: size::ICON_BUTTON,
                }
                Children [
                    @FeathersMenuIconButton {
                        @caption: bsn! { @icon(icons::FILTER) },
                    }
                    TypeMenuButton
                    template(|_| Ok(AccessibleLabel::new(ALL_TYPES)))
                    Tooltip
                    --
                    TypeMenu
                    @FeathersMenuPopup
                ]
            ]
            --
            FilesTools
            Node {
                column_gap: px(4),
                flex_shrink: 0.0,
            }
            --
            @view_button("Grid", FilesView::Grid)
            --
            @view_button("List", FilesView::List)
        ]
    }
}

fn view_button(text: &'static str, view: FilesView) -> impl Scene {
    let button = ViewButton(view);
    let run = RunOperation::new::<SetFilesView>().with_args(SetFilesView::args(view));
    bsn! {
        @FeathersToolButton {
            @caption: bsn! { @caption(text) },
        }
        InheritableFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: size::SMALL_FONT,
            weight: FontWeight::NORMAL,
        }
        button
        run
        @operation_tooltip(PopoverSide::Top)
    }
}

fn scope_button(text: &'static str, scope: FilesScope) -> impl Scene {
    let button = ScopeButton(scope);
    let run = RunOperation::new::<SetFilesScope>().with_args(SetFilesScope::args(scope));
    bsn! {
        @FeathersToolButton {
            @caption: bsn! { @caption(text) },
        }
        InheritableFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: size::SMALL_FONT,
            weight: FontWeight::NORMAL,
        }
        button
        run
        @operation_tooltip(PopoverSide::Top)
    }
}

fn change_search(
    change: On<TextEditChange>,
    inputs: Query<&EditableText, With<FilesSearch>>,
    mut files: ResMut<ProjectFiles>,
) {
    if let Ok(input) = inputs.get(change.event_target())
        && input.value() != files.search
    {
        files.search = input.value().to_string();
    }
}

/// Works out the rows when the files or what to show of them changed.
pub(super) fn find_shown_files(
    files: Res<ProjectFiles>,
    types: Res<FileTypes>,
    mut shown: ResMut<ShownFiles>,
    mut folder_lists: Query<Mut<VirtualList>, (With<FolderList>, Without<FileList>)>,
    mut file_lists: Query<(Mut<VirtualList>, &mut ScrollPosition), With<FileList>>,
) {
    if files.is_changed() || types.is_changed() || shown.is_added() {
        let assets = files.folder().to_string_lossy();
        let project = files.project.as_ref().map(|project| project.name.clone());
        let folders = files
            .listing
            .open_folders(files.root(), |path| files.expanded.contains(path));
        shown.folders = folders
            .into_iter()
            .map(|(folder, depth)| ShownFolder {
                guides: guides(&files, &folder.path, depth),
                name: match folder.path.as_str() {
                    "" => name_of(&assets).to_owned(),
                    PROJECT => project.clone().unwrap_or_default(),
                    path => name_of(path).to_owned(),
                },
                path: folder.path.clone(),
                depth,
                is_open: files.expanded.contains(&folder.path),
                has_folders: !folder.folders.is_empty(),
            })
            .collect();
        shown.files = files.shown(&types);
        let place = (files.scope, files.open_folder.clone(), files.search.clone());
        if shown.place != place {
            shown.place = place;
            for (_, mut scroll) in &mut file_lists {
                scroll.y = 0.0;
            }
        }
    }
    for mut list in &mut folder_lists {
        list.set_if_neq(VirtualList {
            count: shown.folders.len(),
            item_height: ROW_HEIGHT + ROW_GAP,
            min_item_width: None,
        });
    }
    for (mut list, _) in &mut file_lists {
        let (item_height, min_item_width) = match files.view {
            FilesView::Grid => (TILE_HEIGHT, Some(TILE_WIDTH)),
            FilesView::List => (ROW_HEIGHT + ROW_GAP, None),
        };
        list.set_if_neq(VirtualList {
            count: shown.files.len(),
            item_height,
            min_item_width,
        });
    }
}

/// For each folder above `path`, from the top, whether the open folder is directly in it.
fn guides(files: &ProjectFiles, path: &str, depth: usize) -> Vec<bool> {
    let branch = files.above(&files.open_folder);
    let above = core::iter::successors(files.above(path), |path| files.above(path));
    let mut guides: Vec<bool> = above
        .take(depth)
        .map(|above| Some(above) == branch)
        .collect();
    guides.reverse();
    guides
}

pub(super) fn text(
    text: impl Into<String>,
    font_size: FontSize,
    layout: TextLayout,
) -> impl Bundle {
    (
        Text::new(text),
        TextFont {
            font: FontSource::Families(fonts::SANS.into()),
            font_size,
            weight: FontWeight::NORMAL,
            ..Default::default()
        },
        layout,
        Pickable::IGNORE,
    )
}

pub(super) fn fill_folder_rows(
    items: Query<(Entity, &VirtualListItem, Option<&ShownFolder>)>,
    lists: Query<(), With<FolderList>>,
    shown: Res<ShownFiles>,
    assets: Res<AssetServer>,
    mut commands: Commands,
) {
    for (entity, item, filled) in &items {
        let Some(folder) = shown
            .folders
            .get(item.index)
            .filter(|folder| lists.contains(item.list) && Some(*folder) != filled)
        else {
            continue;
        };
        let row = commands
            .spawn((
                FolderRow(folder.path.clone()),
                Node {
                    width: percent(100),
                    height: px(ROW_HEIGHT),
                    align_items: AlignItems::Center,
                    margin: UiRect::left(px(folder.depth as f32 * INDENT)),
                    padding: px(ROW_PADDING).into(),
                    column_gap: px(4),
                    border_radius: BorderRadius::all(px(4)),
                    overflow: Overflow::clip(),
                    ..Default::default()
                },
                ThemeBackgroundColor(tokens::LISTROW_BG),
                Hovered::default(),
            ))
            .id();
        let mut arrow = commands.spawn((
            Node {
                width: px(ARROW_SIZE),
                height: px(ARROW_SIZE),
                flex_shrink: 0.0,
                ..Default::default()
            },
            ChildOf(row),
        ));
        if folder.has_folders {
            let svg = match folder.is_open {
                true => CHEVRON_DOWN,
                false => CHEVRON_RIGHT,
            };
            arrow.insert((
                FolderArrow(folder.path.clone()),
                SvgIcon {
                    svg: assets.load(svg),
                },
                ThemedIcon,
            ));
        } else {
            arrow.insert(Pickable::IGNORE);
        }
        commands.spawn((
            text(folder.name.clone(), size::SMALL_FONT, ONE_LINE),
            ThemeTextColor(tokens::LISTROW_TEXT),
            ChildOf(row),
        ));
        commands
            .entity(entity)
            .despawn_children()
            .insert(folder.clone())
            .add_child(row);
        for (depth, is_branch) in folder.guides.iter().enumerate() {
            let center = depth as f32 * INDENT + ROW_PADDING + 0.5 * ARROW_SIZE;
            commands.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(center - 0.5 * GUIDE_WIDTH),
                    width: px(GUIDE_WIDTH),
                    height: percent(100),
                    ..Default::default()
                },
                ThemeBackgroundColor(match is_branch {
                    true => tokens::TREE_GUIDE_SELECTED,
                    false => tokens::TREE_GUIDE,
                }),
                Pickable::IGNORE,
                ChildOf(entity),
            ));
        }
    }
}

pub(super) fn fill_tiles(
    items: Query<(Entity, &VirtualListItem, Option<&FilledTile>)>,
    lists: Query<(), With<FileList>>,
    shown: Res<ShownFiles>,
    files: Res<ProjectFiles>,
    types: Res<FileTypes>,
    assets: Res<AssetServer>,
    mut commands: Commands,
) {
    let with_folder = !files.search.trim().is_empty();
    for (entity, item, filled) in &items {
        let Some(file) = shown
            .files
            .get(item.index)
            .filter(|_| lists.contains(item.list))
        else {
            continue;
        };
        let wanted = FilledTile {
            file: file.clone(),
            view: files.view,
            folder: with_folder.then(|| files.shown_path(folder_of(&file.path))),
        };
        if filled == Some(&wanted) && !types.is_changed() {
            continue;
        }
        let args = OperationArgs::new().with("path", file.path.clone());
        let menu = OperationContextMenu::new(ProjectFilesPlugin::CONTEXT_MENU).with_args(args);
        let tile = commands
            .spawn((
                FileTile(file.path.clone()),
                menu,
                ThemeBackgroundColor(tokens::LISTROW_BG),
                Hovered::default(),
            ))
            .id();
        let ty = types.of(&file.path).map(|(_, ty)| ty);
        let badge = types.badge(&file.path);
        match wanted.view {
            FilesView::Grid => grid_tile(&mut commands, tile, file, ty, badge, &assets),
            FilesView::List => {
                let folder = wanted.folder.as_deref();
                list_row(&mut commands, tile, file, ty, badge, folder, &assets);
            }
        }
        commands
            .entity(entity)
            .despawn_children()
            .insert(wanted)
            .add_child(tile);
    }
}

fn grid_tile(
    commands: &mut Commands,
    tile: Entity,
    file: &ProjectFile,
    ty: Option<&FileType>,
    badge: String,
    assets: &AssetServer,
) {
    commands.entity(tile).insert(Node {
        width: percent(100),
        height: percent(100),
        padding: px(TILE_PADDING).into(),
        border_radius: BorderRadius::all(px(5)),
        flex_direction: FlexDirection::Column,
        align_items: AlignItems::Center,
        row_gap: px(4),
        overflow: Overflow::clip(),
        ..Default::default()
    });
    let picture = commands
        .spawn((
            Node {
                width: percent(100),
                height: px(PREVIEW_HEIGHT),
                flex_shrink: 0.0,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                overflow: Overflow::clip(),
                ..Default::default()
            },
            Pickable::IGNORE,
            ChildOf(tile),
        ))
        .id();
    if let Some(preview) = ty.and_then(|ty| ty.preview(file)) {
        commands
            .entity(picture)
            .queue_spawn_related_scenes::<Children>(Vec::from([preview]));
    } else {
        let symbol = symbol(commands, picture, file, ty, badge, GRID_SYMBOL, assets);
        if ty.is_some_and(|ty| ty.picture().is_some()) && file.asset_path().is_some() {
            let node = PictureNode::new(&file.path, symbol);
            commands.entity(picture).insert(node);
        }
    }
    commands.spawn((
        text(
            tile_name(file.name(), TILE_WIDTH - 2.0 * TILE_PADDING),
            size::SMALL_FONT,
            TextLayout::new(Justify::Center, LineBreak::WordOrCharacter),
        ),
        ThemeTextColor(tokens::LISTROW_TEXT),
        ChildOf(tile),
    ));
}

fn list_row(
    commands: &mut Commands,
    tile: Entity,
    file: &ProjectFile,
    ty: Option<&FileType>,
    badge: String,
    folder: Option<&str>,
    assets: &AssetServer,
) {
    commands.entity(tile).insert(Node {
        width: percent(100),
        height: px(ROW_HEIGHT),
        align_items: AlignItems::Center,
        column_gap: px(8),
        border_radius: BorderRadius::all(px(4)),
        overflow: Overflow::clip(),
        ..Default::default()
    });
    let picture = commands
        .spawn((
            Node {
                width: px(44),
                flex_shrink: 0.0,
                justify_content: JustifyContent::Center,
                ..Default::default()
            },
            Pickable::IGNORE,
            ChildOf(tile),
        ))
        .id();
    symbol(commands, picture, file, ty, badge, LIST_SYMBOL, assets);
    commands.spawn((
        text(file.name(), size::SMALL_FONT, ONE_LINE),
        ThemeTextColor(tokens::LISTROW_TEXT),
        ChildOf(tile),
    ));
    if let Some(folder) = folder {
        commands.spawn((
            text(folder, size::SMALL_FONT, ONE_LINE),
            ThemeTextColor(tokens::TEXT_DIM),
            ChildOf(tile),
        ));
    }
}

/// The heights of images and icons.
pub(super) struct SymbolSize {
    image: f32,
    icon: f32,
}

const GRID_SYMBOL: SymbolSize = SymbolSize {
    image: PREVIEW_HEIGHT,
    icon: 32.0,
};
pub(super) const LIST_SYMBOL: SymbolSize = SymbolSize {
    image: 18.0,
    icon: 15.0,
};

/// The image of a type, or else its icon or its badge.
pub(super) fn symbol(
    commands: &mut Commands,
    parent: Entity,
    file: &ProjectFile,
    ty: Option<&FileType>,
    badge: String,
    size: SymbolSize,
    assets: &AssetServer,
) -> Entity {
    if let Some(image) = ty.and_then(FileType::image) {
        let node = Node {
            height: px(size.image),
            max_width: percent(100),
            ..Default::default()
        };
        let image = ImageNode::new(assets.load(image.to_owned()));
        let image = match file.asset_path() {
            Some(_) => image,
            None => image.with_color(Color::WHITE.with_alpha(DIMMED)),
        };
        let symbol = commands.spawn((node, image, Pickable::IGNORE, ChildOf(parent)));
        return symbol.id();
    }
    let symbol = match ty.and_then(FileType::icon) {
        Some(icon) => {
            let mut symbol = commands.spawn((
                Node {
                    width: px(size.icon),
                    height: px(size.icon),
                    ..Default::default()
                },
                ThemedIcon,
                ThemedText,
                Pickable::IGNORE,
                ChildOf(parent),
            ));
            match icon.ends_with(".svg") {
                true => symbol.insert(SvgIcon {
                    svg: assets.load(icon.to_owned()),
                }),
                false => symbol.insert(ImageNode::new(assets.load(icon.to_owned()))),
            };
            symbol
        }
        None => commands.spawn((
            text(badge, size::SMALL_FONT, ONE_LINE),
            ThemeTextColor(tokens::TEXT_DIM),
            ChildOf(parent),
        )),
    };
    symbol.id()
}

/// Marks what is selected and what the pointer is over.
pub(super) fn color_rows(
    files: Res<ProjectFiles>,
    tiles: Query<(Entity, &FileTile, &Hovered, &ThemeBackgroundColor)>,
    folders: Query<(Entity, &FolderRow, &Hovered, &ThemeBackgroundColor)>,
    mut commands: Commands,
) {
    let folders_of = &folders;
    let tiles = tiles.iter().map(|(entity, tile, hovered, color)| {
        let is_selected = files.selected() == Some(tile.0.as_str());
        (entity, is_selected, hovered.0, color)
    });
    let folders = folders.iter().map(|(entity, row, hovered, color)| {
        (entity, files.open_folder == row.0, hovered.0, color)
    });
    for (entity, is_selected, is_hovered, color) in tiles.chain(folders) {
        let token = match (is_selected, is_hovered) {
            (true, _) if folders_of.contains(entity) => tokens::TREE_ROW_BG_SELECTED,
            (true, _) => tokens::LISTROW_BG_SELECTED,
            (false, true) => tokens::LISTROW_BG_HOVER,
            _ => tokens::LISTROW_BG,
        };
        if color.0 != token {
            commands.entity(entity).insert(ThemeBackgroundColor(token));
        }
    }
}

pub(super) fn sync_toolbar(
    files: Res<ProjectFiles>,
    types: Res<FileTypes>,
    shown: Res<ShownFiles>,
    mut buttons: Query<(&ViewButton, &mut ButtonVariant)>,
    mut scope_buttons: Query<(&ScopeButton, &mut ButtonVariant), Without<ViewButton>>,
    mut switches: Query<&mut Node, With<ScopeSwitch>>,
    mut menus: Query<(Entity, &mut TypeMenu)>,
    items: Query<(Entity, &TypeMenuItem, Has<Checked>)>,
    mut menu_buttons: Query<
        (Entity, &AccessibleLabel, &mut ButtonVariant),
        (
            With<TypeMenuButton>,
            Without<ViewButton>,
            Without<ScopeButton>,
        ),
    >,
    mut notes: Query<&mut Text, With<FilesNote>>,
    mut commands: Commands,
) {
    for (button, mut variant) in &mut buttons {
        variant.set_if_neq(ButtonVariant::selected(button.0 == files.view));
    }
    for (button, mut variant) in &mut scope_buttons {
        variant.set_if_neq(ButtonVariant::selected(button.0 == files.scope));
    }
    let display = match files.project {
        Some(_) => Display::Flex,
        None => Display::None,
    };
    for mut switch in &mut switches {
        if switch.display != display {
            switch.display = display;
        }
    }
    let listed = || types.iter().map(|(key, ty)| (key, ty.label()));
    for (entity, mut menu) in &mut menus {
        let mut known = menu.0.iter();
        let is_known = listed().all(|(key, label)| {
            let known = known.next();
            known.is_some_and(|known| known.0 == key && known.1 == label)
        });
        if !is_known || known.next().is_some() {
            menu.0 = listed()
                .map(|(key, label)| (key.to_owned(), label.to_owned()))
                .collect();
            let items = menu.0.iter().map(|(key, label)| type_item(key, label));
            let items = items.collect::<Vec<_>>();
            commands
                .entity(entity)
                .despawn_children()
                .queue_spawn_related_scenes::<Children>(items);
        }
    }
    for (entity, item, is_checked) in &items {
        match (files.shown_types.contains(&item.0), is_checked) {
            (true, false) => {
                commands.entity(entity).insert(Checked);
            }
            (false, true) => {
                commands.entity(entity).remove::<Checked>();
            }
            _ => {}
        }
    }
    let mut chosen = listed().filter(|(key, _)| files.shown_types.contains(*key));
    let caption = match (chosen.next(), chosen.count()) {
        (None, _) => ALL_TYPES.to_owned(),
        (Some((_, label)), 0) => label.to_owned(),
        (Some(_), others) => format!("{} Types", others + 1),
    };
    for (entity, label, mut variant) in &mut menu_buttons {
        variant.set_if_neq(match files.shown_types.is_empty() {
            true => ButtonVariant::Plain,
            false => ButtonVariant::Primary,
        });
        if label.0 != caption {
            let label = AccessibleLabel::new(caption.clone());
            commands.entity(entity).insert(label);
        }
    }
    for mut text in &mut notes {
        text.set_if_neq(Text::new(note(&files, shown.files.len())));
    }
}

fn type_item(key: &str, label: &str) -> impl Scene + use<> {
    let item = TypeMenuItem(key.to_owned());
    let run = RunOperation::new::<ToggleFileType>().with_args(ToggleFileType::args(key));
    let label = label.to_owned();
    bsn! {
        @FeathersMenuItemCheckbox {
            @caption: bsn! { @caption(label) },
        }
        item
        run
    }
}

fn note(files: &ProjectFiles, count: usize) -> String {
    let folder = files.listing.folder(&files.open_folder);
    if let Some(problem) = folder.and_then(|folder| folder.problem.as_ref()) {
        return format!("This folder cannot be read: {problem}");
    }
    if let Some(refusal) = &files.refusal {
        return refusal.clone();
    }
    let count = match count {
        1 => "1 file".to_owned(),
        count => format!("{count} files"),
    };
    let more = match files.listing.is_cut_off {
        true => ". There are more files in the project than can be listed",
        false => "",
    };
    match files.selected() {
        Some(selected) => {
            let selected = files.shown_path(selected);
            format!("{count}, {selected} is selected{more}")
        }
        None => format!("{count}{more}"),
    }
}

pub(super) fn press_tile(
    press: On<PointerPress>,
    tiles: Query<&FileTile>,
    mut files: ResMut<ProjectFiles>,
) {
    if let Ok(tile) = tiles.get(press.entity)
        && press.button != PointerButton::Middle
        && (files.selected() != Some(tile.0.as_str()) || files.refusal.is_some())
    {
        files.select(Some(tile.0.clone()));
    }
}

/// Opens a file, or shows in the panel why it cannot be opened.
fn open_file(path: String) -> impl Command {
    move |world: &mut World| {
        let args = OpenFile::args(path.clone());
        if let Err(error) = world.run_operation_with::<OpenFile>(args.clone()) {
            let problem = cannot_open(world, &args).unwrap_or_else(|| error.to_string());
            world.resource_mut::<ProjectFiles>().refuse(&path, &problem);
        }
    }
}

pub(super) fn click_tile(click: On<PointerClick>, tiles: Query<&FileTile>, mut commands: Commands) {
    if let Ok(tile) = tiles.get(click.entity)
        && click.button == PointerButton::Primary
        && click.count == 2
    {
        commands.queue(open_file(tile.0.clone()));
    }
}

pub(super) fn press_folder(
    press: On<PointerPress>,
    rows: Query<&FolderRow>,
    mut files: ResMut<ProjectFiles>,
) {
    if let Ok(row) = rows.get(press.entity)
        && press.button == PointerButton::Primary
        && files.open_folder != row.0
    {
        files.open_folder.clone_from(&row.0);
    }
}

pub(super) fn click_folder_arrow(
    click: On<PointerClick>,
    arrows: Query<&FolderArrow>,
    rows: Query<&FolderRow>,
    mut files: ResMut<ProjectFiles>,
) {
    if click.button != PointerButton::Primary {
        return;
    }
    let is_on_arrow = arrows.contains(click.original_event_target());
    let path = match (arrows.get(click.entity), rows.get(click.entity)) {
        (Ok(arrow), _) => &arrow.0,
        (_, Ok(row)) if click.count == 2 && !is_on_arrow => &row.0,
        _ => return,
    };
    let is_open = files.expanded.contains(path);
    files.expand(path, !is_open);
}

impl ProjectFiles {
    fn expand(&mut self, path: &str, is_open: bool) {
        if is_open {
            self.expanded.insert(path.to_owned());
        } else {
            self.expanded.remove(path);
        }
    }
}

fn pressed_key(key: &FocusedInput<KeyboardInput>) -> Option<KeyCode> {
    (key.input.state == ButtonState::Pressed).then_some(key.input.key_code)
}

/// The item that a key moves to in a list with `count` items.
fn moved(
    key: KeyCode,
    current: Option<usize>,
    count: usize,
    view: &VirtualListView,
) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let page = view.visible_rows * view.columns;
    let is_grid = view.columns > 1;
    let step = |back: bool, step: usize| match current {
        Some(current) if back => current.checked_sub(step).unwrap_or(current),
        Some(current) if current + step <= last => current + step,
        Some(current) => current,
        None => 0,
    };
    Some(match key {
        KeyCode::ArrowUp => step(true, view.columns),
        KeyCode::ArrowDown => step(false, view.columns),
        KeyCode::ArrowLeft if is_grid => step(true, 1),
        KeyCode::ArrowRight if is_grid => step(false, 1),
        KeyCode::PageUp => current.unwrap_or(0).saturating_sub(page),
        KeyCode::PageDown => (current.unwrap_or(0) + page).min(last),
        KeyCode::Home => 0,
        KeyCode::End => last,
        _ => return None,
    })
}

fn press_file_key(
    mut key: On<FocusedInput<KeyboardInput>>,
    lists: Query<&VirtualListView, With<FileList>>,
    shown: Res<ShownFiles>,
    mut files: ResMut<ProjectFiles>,
    mut commands: Commands,
) {
    let list = key.event_target();
    let (Some(pressed), Ok(view)) = (pressed_key(&key), lists.get(list)) else {
        return;
    };
    let selected = files.selected();
    let current = shown
        .files
        .iter()
        .position(|file| Some(file.path.as_str()) == selected);
    if matches!(pressed, KeyCode::Enter | KeyCode::NumpadEnter) {
        if let Some(current) = current
            && !key.input.repeat
        {
            let path = shown.files[current].path.clone();
            commands.queue(open_file(path));
            key.propagate(false);
        }
        return;
    }
    let Some(index) = moved(pressed, current, shown.files.len(), view) else {
        return;
    };
    key.propagate(false);
    if current != Some(index) {
        files.select(Some(shown.files[index].path.clone()));
    }
    commands.trigger(ScrollToVirtualItem { list, index });
}

fn press_folder_key(
    mut key: On<FocusedInput<KeyboardInput>>,
    lists: Query<&VirtualListView, With<FolderList>>,
    shown: Res<ShownFiles>,
    mut files: ResMut<ProjectFiles>,
    mut commands: Commands,
) {
    let list = key.event_target();
    let (Some(pressed), Ok(view)) = (pressed_key(&key), lists.get(list)) else {
        return;
    };
    let current = shown
        .folders
        .iter()
        .position(|folder| folder.path == files.open_folder);
    let index = match (pressed, current.map(|index| &shown.folders[index])) {
        (KeyCode::ArrowRight, Some(folder)) if folder.has_folders && !folder.is_open => {
            files.expand(&folder.path, true);
            None
        }
        (KeyCode::ArrowLeft, Some(folder)) if folder.has_folders && folder.is_open => {
            files.expand(&folder.path, false);
            None
        }
        (KeyCode::ArrowLeft, Some(folder)) if files.above(&folder.path).is_some() => {
            let above = files.above(&folder.path);
            let mut folders = shown.folders.iter();
            folders.position(|other| Some(other.path.as_str()) == above)
        }
        _ => match moved(pressed, current, shown.folders.len(), view) {
            Some(index) => Some(index),
            None => return,
        },
    };
    key.propagate(false);
    if let Some(index) = index {
        if current != Some(index) {
            files.open_folder.clone_from(&shown.folders[index].path);
        }
        commands.trigger(ScrollToVirtualItem { list, index });
    }
}
