//! The panel with the lines the game printed.

use alloc::sync::Arc;
use bevy::{
    app::Propagate,
    feathers::{
        constants::fonts,
        containers::subpane_body,
        controls::{FeathersScrollbar, FeathersTextInput, FeathersTextInputContainer},
        display::label_dim,
        theme::{SurfaceLevel, ThemeContext, ThemeTextColor},
        tokens,
    },
    inspector::overlay::{
        InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement, InspectorPanels,
    },
    prelude::*,
    text::{EditableText, Placeholder, TextEditChange},
    ui::UiSystems,
    ui_widgets::{ControlOrientation, DockEdge, VirtualList, VirtualListItem, VirtualListSystems},
};
use core::ops::Range;

use super::{
    output::{Level, Line, Lines},
    Play,
};

/// The key of the Output panel.
pub const OUTPUT_PANEL: &str = "project.output";

const ROW_HEIGHT: f32 = 18.0;
const FONT_SIZE: f32 = 12.0;
/// The width of a character of the monospaced font.
const CHARACTER_WIDTH: f32 = FONT_SIZE * 0.6;
const ERROR_COLOR: Color = Color::srgb(0.96, 0.45, 0.42);
const WARNING_COLOR: Color = Color::srgb(0.93, 0.76, 0.36);

pub fn build(app: &mut App) {
    app.register_inspector_panel(
        OUTPUT_PANEL,
        InspectorPanel::new(
            "Output",
            InspectorPanelPlacement::edge(DockEdge::Bottom),
            output_panel,
        ),
    )
    .add_systems(Startup, close_panel)
    .add_systems(
        PostUpdate,
        (
            list_rows.before(VirtualListSystems),
            fill_rows
                .after(VirtualListSystems)
                .before(UiSystems::Prepare),
        ),
    );
}

fn close_panel(mut panels: ResMut<InspectorPanels>) {
    panels.set_open(OUTPUT_PANEL, false);
}

#[derive(Component, Default, Clone)]
struct OutputSearch;

/// The text with the number of lines.
#[derive(Component, Default, Clone)]
struct OutputNote;

/// The list, with the rows it shows.
#[derive(Component, Default, Clone)]
pub(super) struct OutputList {
    pub(super) rows: Vec<Row>,
    /// The search, the width and the revision of the lines the rows were made for.
    made_for: (String, usize, u64),
}

/// A line, or a part of one that is wider than the panel.
#[derive(Component, Clone, Debug, PartialEq)]
pub(super) struct Row {
    /// The number of the line since the game was started.
    line: usize,
    text: Arc<str>,
    part: Range<usize>,
    level: Level,
}

impl Row {
    pub(super) fn text(&self) -> &str {
        &self.text[self.part.clone()]
    }
}

fn output_panel() -> impl Scene {
    bsn! {
        @subpane_body()
        Node {
            min_height: px(0),
        }
        Children [
            Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                flex_shrink: 0.0,
                column_gap: px(8),
            }
            Children [
                @FeathersTextInputContainer
                Node {
                    flex_grow: 1.0,
                    padding: UiRect::left(px(8)),
                }
                Propagate::<ThemeContext>(ThemeContext(SurfaceLevel::Base))
                Children [
                    OutputSearch
                    @FeathersTextInput
                    template(|_| Ok(Placeholder::new("Search the output...")))
                    on(change_search)
                ]
                --
                OutputNote
                @label_dim("")
                TextLayout { linebreak: LineBreak::NoWrap }
                Node {
                    flex_shrink: 0.0,
                }
            ]
            --
            #list
            OutputList
            VirtualList { item_height: ROW_HEIGHT }
            Node {
                flex_grow: 1.0,
                flex_basis: px(0),
                min_height: px(0),
                flex_direction: FlexDirection::Column,
                padding: UiRect::right(px(12)),
                overflow: Overflow::scroll_y(),
            }
            --
            @FeathersScrollbar {
                @target: #list,
                @orientation: {ControlOrientation::Vertical}
            }
            Node {
                position_type: PositionType::Absolute,
                right: px(2),
                top: px(34),
                bottom: px(2),
                width: px(6),
            }
        ]
    }
}

/// What to search for in the output.
#[derive(Resource, Default)]
pub(super) struct SearchText(pub String);

fn change_search(
    change: On<TextEditChange>,
    inputs: Query<&EditableText, With<OutputSearch>>,
    mut commands: Commands,
) {
    if let Ok(input) = inputs.get(change.event_target()) {
        commands.insert_resource(SearchText(input.value().to_string()));
    }
}

/// The parts of the lines that hold `search`, each with at most `columns` characters.
pub(super) fn rows(lines: &Lines, search: &str, columns: usize) -> Vec<Row> {
    let search = search.trim().to_lowercase();
    let mut rows = Vec::new();
    for (index, Line { text, level }) in lines.kept.iter().enumerate() {
        if !search.is_empty() && !text.to_lowercase().contains(&search) {
            continue;
        }
        let mut starts = text.char_indices().step_by(columns.max(1));
        let mut start = starts.next().map_or(0, |(start, _)| start);
        loop {
            let next = starts.next().map(|(next, _)| next);
            rows.push(Row {
                line: lines.dropped + index,
                text: text.clone(),
                part: start..next.unwrap_or(text.len()),
                level: *level,
            });
            match next {
                Some(next) => start = next,
                None => break,
            }
        }
    }
    rows
}

/// Where to scroll so that the first visible row stays, or the last one if it was visible.
fn scrolled(before: &[Row], after: &[Row], scroll: f32, height: f32) -> f32 {
    let end = |rows: &[Row]| (rows.len() as f32 * ROW_HEIGHT - height).max(0.0);
    if scroll + 1.0 >= end(before) {
        return end(after);
    }
    let first = (scroll / ROW_HEIGHT) as usize;
    let Some(line) = before.get(first).map(|row| row.line) else {
        return scroll;
    };
    let rows_before = first - before.partition_point(|row| row.line < line);
    let row = after.partition_point(|row| row.line < line) + rows_before;
    (row as f32 * ROW_HEIGHT + scroll % ROW_HEIGHT).min(end(after))
}

fn list_rows(
    play: Res<Play>,
    search: Option<Res<SearchText>>,
    mut lists: Query<(
        &mut OutputList,
        &mut VirtualList,
        &mut ScrollPosition,
        &ComputedNode,
    )>,
    mut notes: Query<&mut Text, With<OutputNote>>,
) {
    let search = search.as_ref().map_or("", |search| &*search.0);
    for (mut shown, mut list, mut scroll, node) in &mut lists {
        let size = node.content_box().size() * node.inverse_scale_factor();
        if size.y < 1.0 {
            continue;
        }
        let columns = (size.x / CHARACTER_WIDTH) as usize;
        let lines = play.output.lines();
        let made_for = (search, columns, lines.revision);
        let (search_before, columns_before, revision_before) = &shown.made_for;
        if (search_before.as_str(), *columns_before, *revision_before) == made_for {
            continue;
        }
        let made_for = (search.to_owned(), columns, lines.revision);
        let rows = rows(&lines, search, columns);
        let count = |level| lines.kept.iter().filter(|line| line.level == level).count();
        let note = format!(
            "{}, {}, {}",
            counted(count(Level::Error), "error line"),
            counted(count(Level::Warning), "warning line"),
            counted(lines.kept.len(), "line"),
        );
        drop(lines);
        let y = scrolled(&shown.rows, &rows, scroll.y, size.y);
        if scroll.y != y {
            scroll.y = y;
        }
        list.count = rows.len();
        *shown = OutputList { rows, made_for };
        for mut text in &mut notes {
            text.set_if_neq(Text::new(note.clone()));
        }
    }
}

fn counted(count: usize, name: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {name}{plural}")
}

fn fill_rows(
    items: Query<(Entity, &VirtualListItem, Option<&Row>)>,
    lists: Query<&OutputList>,
    assets: Res<AssetServer>,
    mut commands: Commands,
) {
    for (entity, item, filled) in &items {
        let Ok(list) = lists.get(item.list) else {
            continue;
        };
        let Some(row) = list.rows.get(item.index).filter(|row| Some(*row) != filled) else {
            continue;
        };
        let text = commands
            .spawn((
                Text::new(row.text()),
                TextFont {
                    font: assets.load(fonts::MONO).into(),
                    font_size: FontSize::Px(FONT_SIZE),
                    ..default()
                },
                TextLayout::new(Justify::Left, LineBreak::NoWrap),
                Pickable::IGNORE,
            ))
            .id();
        let mut text = commands.entity(text);
        match row.level {
            Level::Plain => text.insert(ThemeTextColor(tokens::LISTROW_TEXT)),
            Level::Note => text.insert(ThemeTextColor(tokens::TEXT_DIM)),
            Level::Warning => text.insert(TextColor(WARNING_COLOR)),
            Level::Error => text.insert(TextColor(ERROR_COLOR)),
        };
        let text = text.id();
        commands
            .entity(entity)
            .despawn_children()
            .insert(row.clone())
            .add_child(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(texts: impl IntoIterator<Item = String>) -> Lines {
        let kept = texts.into_iter().map(|text| Line {
            text: text.into(),
            level: Level::Plain,
        });
        Lines {
            kept: kept.collect(),
            ..default()
        }
    }

    #[test]
    fn a_wide_line_takes_several_rows_and_the_search_finds_whole_lines() {
        let lines = lines(["", "a wide Lamp", "door"].map(str::to_owned));
        let texts = |search| {
            let rows = rows(&lines, search, 6);
            rows.iter()
                .map(|row| row.text().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(texts(""), ["", "a wide", " Lamp", "door"]);
        assert_eq!(texts(" lamp"), ["a wide", " Lamp"]);
        assert!(texts("lamps").is_empty());
    }

    #[test]
    fn the_list_follows_the_end_and_otherwise_stays() {
        let count = |count: usize| rows(&lines((0..count).map(|line| line.to_string())), "", 80);
        let height = 10.0 * ROW_HEIGHT;
        let (before, after) = (count(50), count(60));
        assert_eq!(scrolled(&[], &before, 0.0, height), 40.0 * ROW_HEIGHT);
        let end = 40.0 * ROW_HEIGHT;
        assert_eq!(scrolled(&before, &after, end, height), 50.0 * ROW_HEIGHT);
        let middle = 20.5 * ROW_HEIGHT;
        assert_eq!(scrolled(&before, &after, middle, height), middle);

        let mut dropped = lines((5..60).map(|line| line.to_string()));
        dropped.dropped = 5;
        let after = rows(&dropped, "", 80);
        assert_eq!(scrolled(&before, &after, middle, height), 15.5 * ROW_HEIGHT);
    }
}
