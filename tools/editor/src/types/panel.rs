//! The panel that lists the component types of the project.

use alloc::collections::BTreeMap;
use bevy::{
    ecs::reflect::AppTypeRegistry,
    feathers::{
        containers::subpane_body,
        controls::{FeathersButton, FeathersTreeItem, FeathersTreeView},
        display::caption,
        theme::ThemeTextColor,
        tokens,
    },
    inspector::overlay::{
        InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement, InspectorPanels,
    },
    operations::operation::Operation,
    platform::collections::HashSet,
    prelude::*,
    remote::schemas::{
        index::{SchemaField, SchemaRegistry, TypeSchema},
        json_schema::SchemaKind,
    },
    scene::WorldSceneExt,
    text::LineBreak,
    ui::Expanded,
    ui_widgets::{tree_view_expand_self_update, TreeItemChildren, TreeItemExpandChange},
};

use super::{Activity, ProjectTypes};
use crate::{
    project::Project,
    trust::{is_trusted, trust_button, ProjectTrust, TrustProject, NOT_TRUSTED},
};

/// The key of the Types panel.
pub const TYPES_PANEL: &str = "project.types";

const LONGEST_VALUE: usize = 60;

pub fn build(app: &mut App) {
    app.init_resource::<ListedCrates>()
        .init_resource::<ToggledRows>()
        .register_inspector_panel(
            TYPES_PANEL,
            InspectorPanel::new(
                "Types",
                InspectorPanelPlacement::within(InspectorPanels::DETAILS),
                types_panel,
            ),
        )
        .add_systems(Update, (list_types, show_rows, show_note).chain())
        .add_observer(row_toggled);
}

/// The components of one crate, as the panel shows them.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ListedCrate {
    pub(super) name: String,
    /// Whether the crate is part of the project's workspace.
    pub(super) own: bool,
    pub(super) components: Vec<ListedType>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ListedType {
    pub(super) type_path: String,
    pub(super) name: String,
    pub(super) value: String,
    pub(super) lines: Vec<ListedField>,
}

/// A field with its type and default, or a variant with its fields.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ListedField {
    pub(super) name: String,
    pub(super) detail: String,
}

/// The crates shown in the panel, with a number that grows with every new answer.
#[derive(Resource, Default)]
struct ListedCrates {
    crates: Vec<ListedCrate>,
    revision: u32,
}

/// The rows the user expanded or collapsed, which show the opposite of how they start.
#[derive(Resource, Default)]
struct ToggledRows(HashSet<String>);

/// The tree in the panel, with the revision of the rows it shows.
#[derive(Component, Default, Clone)]
struct TypesTree {
    revision: Option<u32>,
}

#[derive(Component, Default, Clone)]
struct TypesNote;

/// The button that is shown while the project is not trusted.
#[derive(Component, Default, Clone)]
struct TrustButton;

/// A row of the panel. Holds the name of a crate or the path of a type.
#[derive(Component, Clone)]
struct TypesRow(String);

pub(super) fn types_panel() -> impl Scene {
    bsn! {
        @subpane_body()
        Node {
            min_height: px(0),
        }
        Children [
            @caption("")
            TypesNote
            ThemeTextColor(tokens::LISTROW_TEXT_DISABLED)
            --
            @FeathersButton {
                @caption: bsn! { @caption(TrustProject::LABEL) },
            }
            Node {
                display: Display::None,
                flex_grow: 0.0,
                align_self: AlignSelf::Start,
            }
            TrustButton
            @trust_button()
            --
            @FeathersTreeView
            TypesTree
            Node {
                flex_grow: 1.0,
                min_height: px(0),
            }
            on(tree_view_expand_self_update)
        ]
    }
}

/// Lists the components of `types` by crate, those of the project first. Types that `known` says
/// the editor has itself are left out.
pub(super) fn list_components(
    types: &SchemaRegistry,
    own_crates: &[String],
    known: impl Fn(&str) -> bool,
) -> Vec<ListedCrate> {
    let mut crates = BTreeMap::<(bool, &str), Vec<ListedType>>::new();
    for schema in types.iter() {
        let reflects = |name| schema.reflect_types().iter().any(|own| own == name);
        let component = reflects("Component") || schema.component_info().is_some();
        if !component || reflects("Resource") || known(schema.type_path()) {
            continue;
        }
        let name = schema.crate_name().unwrap_or("other");
        let foreign = !own_crates.iter().any(|own| own == name);
        crates
            .entry((foreign, name))
            .or_default()
            .push(listed_type(&schema));
    }
    crates
        .into_iter()
        .map(|((foreign, name), mut components)| {
            components.sort_by(|a, b| (&a.name, &a.type_path).cmp(&(&b.name, &b.type_path)));
            ListedCrate {
                name: name.to_owned(),
                own: !foreign,
                components,
            }
        })
        .collect()
}

fn listed_type(schema: &TypeSchema) -> ListedType {
    let default = schema.default_value();
    let is_enum = *schema.kind() == SchemaKind::Enum;
    let newtype = matches!(schema.kind(), SchemaKind::TupleStruct)
        && !default.is_some_and(serde_json::Value::is_array);
    let lines = if is_enum {
        schema
            .variants()
            .map(|variant| ListedField {
                name: variant.name.to_owned(),
                detail: variant
                    .fields()
                    .map(|field| format!("{}: {}", field.name, field_type(&field)))
                    .collect::<Vec<_>>()
                    .join(", "),
            })
            .collect()
    } else {
        schema
            .fields()
            .map(|field| {
                let value = default.and_then(|default| {
                    default
                        .get(field.name.as_ref())
                        .or_else(|| default.get(field.index?))
                        .or(newtype.then_some(default))
                });
                let mut detail = field_type(&field);
                if let Some(value) = value {
                    detail.push_str(" = ");
                    detail.push_str(&short_value(value));
                }
                ListedField {
                    name: field.name.into_owned(),
                    detail,
                }
            })
            .collect()
    };
    ListedType {
        type_path: schema.type_path().to_owned(),
        name: schema.short_path().to_owned(),
        value: default
            .filter(|_| is_enum)
            .map(short_value)
            .unwrap_or_default(),
        lines,
    }
}

fn field_type(field: &SchemaField) -> String {
    field
        .ty
        .map_or("unknown type", |ty| ty.short_path())
        .to_owned()
}

fn short_value(value: &serde_json::Value) -> String {
    let text = value.to_string();
    match text.char_indices().nth(LONGEST_VALUE) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text,
    }
}

fn list_types(
    project: Res<Project>,
    project_types: Res<ProjectTypes>,
    registry: Res<AppTypeRegistry>,
    mut listed: ResMut<ListedCrates>,
    mut shown: Local<u32>,
) {
    if *shown == project_types.revision {
        return;
    }
    *shown = project_types.revision;
    let Some(types) = &project_types.types else {
        return;
    };
    let registry = registry.read();
    let crates = list_components(types, &project.crates, |path| {
        registry.get_with_type_path(path).is_some()
    });
    if crates != listed.crates {
        listed.crates = crates;
        listed.revision += 1;
    }
}

fn show_rows(world: &mut World) {
    let revision = world.resource::<ListedCrates>().revision;
    let trees: Vec<Entity> = world
        .query::<(Entity, &TypesTree)>()
        .iter(world)
        .filter(|(_, tree)| tree.revision != Some(revision))
        .map(|(tree, _)| tree)
        .collect();
    for tree in trees {
        let Some(container) = rows_of(world, tree) else {
            continue;
        };
        world.entity_mut(container).despawn_children();
        let crates: Vec<_> = world
            .resource::<ListedCrates>()
            .crates
            .iter()
            .map(|listed| (listed.name.clone(), listed.components.len(), listed.own))
            .collect();
        for (name, count, own) in crates {
            let detail = count.to_string();
            spawn_row(world, container, name.clone(), detail, Some((name, own)));
        }
        if let Some(mut tree) = world.get_mut::<TypesTree>(tree) {
            tree.revision = Some(revision);
        }
    }
}

/// The entity below `row`, or below a tree, that holds its child rows.
fn rows_of(world: &World, row: Entity) -> Option<Entity> {
    let children = world.get::<Children>(row)?;
    children
        .iter()
        .find(|child| world.get::<TreeItemChildren>(*child).is_some())
}

/// Adds a row to `container`. A row that can be expanded has a key, and whether it starts expanded.
fn spawn_row(
    world: &mut World,
    container: Entity,
    label: String,
    detail: String,
    expandable: Option<(String, bool)>,
) {
    let row = match world.spawn_scene(type_row(label, detail, expandable.is_some())) {
        Ok(row) => row.id(),
        Err(error) => {
            warn!("cannot show a row of the types panel: {error}");
            return;
        }
    };
    world.entity_mut(row).insert(ChildOf(container));
    let Some((key, starts_expanded)) = expandable else {
        return;
    };
    let toggled = world.resource::<ToggledRows>().0.contains(&key);
    world.entity_mut(row).insert(TypesRow(key));
    if starts_expanded != toggled {
        world.entity_mut(row).insert(Expanded);
        spawn_child_rows(world, row);
    }
}

fn spawn_child_rows(world: &mut World, row: Entity) {
    let (Some(TypesRow(key)), Some(container)) =
        (world.get::<TypesRow>(row).cloned(), rows_of(world, row))
    else {
        return;
    };
    if world
        .get::<Children>(container)
        .is_some_and(|children| !children.is_empty())
    {
        return;
    }
    let crates = &world.resource::<ListedCrates>().crates;
    let rows: Vec<_> = if let Some(listed) = crates.iter().find(|listed| listed.name == key) {
        listed
            .components
            .iter()
            .map(|component| {
                let expandable = !component.lines.is_empty();
                (
                    component.name.clone(),
                    component.value.clone(),
                    expandable.then(|| (component.type_path.clone(), false)),
                )
            })
            .collect()
    } else {
        crates
            .iter()
            .flat_map(|listed| &listed.components)
            .filter(|component| component.type_path == key)
            .flat_map(|component| &component.lines)
            .map(|line| (line.name.clone(), line.detail.clone(), None))
            .collect()
    };
    for (label, detail, expandable) in rows {
        spawn_row(world, container, label, detail, expandable);
    }
}

fn row_toggled(
    change: On<TreeItemExpandChange>,
    rows: Query<(&TypesRow, Has<Expanded>)>,
    mut toggled: ResMut<ToggledRows>,
    mut commands: Commands,
) {
    let Ok((TypesRow(key), expanded)) = rows.get(change.item) else {
        return;
    };
    if expanded != change.expanded && !toggled.0.remove(key) {
        toggled.0.insert(key.clone());
    }
    if change.expanded {
        let row = change.item;
        commands.queue(move |world: &mut World| spawn_child_rows(world, row));
    }
}

fn type_row(label: String, detail: String, expandable: bool) -> impl Scene {
    bsn! {
        @FeathersTreeItem {
            @expandable: {expandable},
            @label: bsn_list! {
                @caption(label)
                Node {
                    flex_shrink: 0.0,
                }
                TextLayout {
                    linebreak: LineBreak::NoWrap,
                }
                --
                @caption(detail)
                ThemeTextColor(tokens::LISTROW_TEXT_DISABLED)
                Node {
                    min_width: px(0),
                    overflow: Overflow::clip(),
                }
                TextLayout {
                    linebreak: LineBreak::NoWrap,
                }
            },
        }
    }
}

fn show_note(
    types: Res<ProjectTypes>,
    listed: Res<ListedCrates>,
    trust: Option<Res<ProjectTrust>>,
    mut notes: Query<&mut Text, With<TypesNote>>,
    mut buttons: Query<&mut Node, With<TrustButton>>,
) {
    let is_trusted = is_trusted(trust);
    let display = match is_trusted {
        true => Display::None,
        false => Display::Flex,
    };
    for mut node in &mut buttons {
        if node.display != display {
            node.display = display;
        }
    }
    let count: usize = listed
        .crates
        .iter()
        .map(|listed| listed.components.len())
        .sum();
    let note = match (&types.types, &types.activity) {
        _ if !is_trusted => NOT_TRUSTED.to_owned(),
        (None, Activity::Failed) => "The build failed, so no types are known yet".to_owned(),
        (None, _) => "The project is built once to read its types".to_owned(),
        (Some(_), Activity::Failed) => {
            format!("{count} components, from before the last build failed")
        }
        (Some(_), Activity::Ready) => format!("{count} components"),
        (Some(_), _) => format!("{count} components, being read again"),
    };
    for mut text in &mut notes {
        if text.0 != note {
            text.0.clone_from(&note);
        }
    }
}
