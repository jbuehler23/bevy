use alloc::{
    borrow::ToOwned,
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::time::Duration;
use std::time::SystemTime;

use bevy_asset::{AssetPath, AssetServer};
use bevy_ecs::{
    change_detection::{DetectChanges, Tick},
    prelude::*,
};
use bevy_feathers::{
    constants::{fonts, size},
    containers::subpane_body,
    controls::{
        ButtonVariant, FeathersButton, FeathersScrollbar, FeathersTextInput,
        FeathersTextInputContainer, FeathersToolButton,
    },
    display::{caption, icon, label},
    font_styles::InheritableFont,
    rounded_corners::RoundedCorners,
    theme::{ThemeBackgroundColor, ThemeBorderColor, ThemeTextColor, ThemedText},
    tokens,
};
use bevy_input::{mouse::MouseButton, ButtonInput};
use bevy_inspector::{
    details_panel::FieldValue,
    entity_tree::InspectorUi,
    icons,
    operation_tooltip::{described_tooltip, operation_tooltip, TooltipParts},
    InspectorSelection,
};
use bevy_operations::prelude::*;
use bevy_pbr::{is_mirrored_mesh, material_slot, model_meshes, ReplacedMaterials, ShaderSetting};
use bevy_picking::{events::PointerClick, pointer::PointerButton};
use bevy_platform::{collections::HashMap, time::Instant};
use bevy_scene::prelude::*;
use bevy_scene_document::{preview_of, scene_entities, scene_root, SceneNode};
use bevy_text::{
    EditableText, FontSourceTemplate, FontWeight, LineBreak, Placeholder, TextEditChange, TextFont,
    TextLayout,
};
use bevy_ui::{
    percent, px,
    widget::{ImageNode, Text},
    AlignItems, BorderRadius, Display, FlexDirection, Node, Overflow, PositionType, UiRect,
};
use bevy_ui_widgets::{popover::PopoverSide, Activate, ControlOrientation, ScrollArea};
use bevy_world_serialization::WorldAssetRoot;

use super::{
    live::{SavedMaterial, SavedMaterials},
    operations::{NewMaterial, SaveMaterial, SaveMaterialAsFile, SelectMaterialUsers},
    preview::{
        object_of, turn_preview, zoom_preview, MaterialPreview, PreviewNode, PreviewShape,
        Previewed,
    },
    rows::{add, fields_at, small_text, ShownSections},
    sections::EnteredTransform,
    sections::{sections, Row, RowValue, Section},
    settings::{settings_at, settings_section, shader_problem},
    slots,
    value::{held_materials, material_components, MATERIALS},
    MaterialFiles,
};
use crate::{
    files::{name_of, FileDrag, FileDropArea, FileTile, FilesTools},
    is_document_unsaved,
    scene::{active_scene, details_groups, label_of, selected},
    EditorDocument, FileTypes, ProjectFiles,
};

/// The longest time between two looks at what the panel shows. Models are loaded, and files change.
const PAUSE: Duration = Duration::from_millis(250);

/// The component of an entity of a scene that holds the material.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Edited {
    pub(super) entity: Entity,
    /// The type path.
    pub(super) component: String,
}

/// Where the shown material is.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum Subject {
    #[default]
    Nothing,
    /// The selected entity has a mesh or a component for a material, and no material.
    Missing(Entity),
    /// The document of a file.
    File { place: Edited, path: String },
    /// The material is written in the scene.
    Written(Edited),
    /// The material is a part of another file, such as a model, and cannot be changed. The name is that of
    /// the material in the model the entity shows.
    Fixed {
        entity: Entity,
        slot: Option<String>,
    },
}

impl Subject {
    pub(super) fn place(&self) -> Option<&Edited> {
        match self {
            Self::File { place, .. } | Self::Written(place) => Some(place),
            _ => None,
        }
    }
}

/// A material of the model that an entity shows.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Slot {
    pub(super) name: String,
    /// The path of the material that is used in place of the model's.
    pub(super) replaced: Option<String>,
    /// An entity of the preview that is drawn with the material.
    pub(super) mesh: Entity,
}

/// What the panel shows.
#[derive(Clone, Debug, Default, PartialEq)]
struct Content {
    subject: Subject,
    title: String,
    is_unsaved: bool,
    note: String,
    model: Option<Entity>,
    slots: Vec<Slot>,
    slot: Option<String>,
    users: Option<usize>,
}

/// What the Material panel shows, and what of it is open.
#[derive(Resource, Default)]
pub(super) struct MaterialPanel {
    /// The file that was chosen after the selected entity.
    file: Option<String>,
    slot: Option<String>,
    last_entity: Option<Entity>,
    /// When the selection changed last.
    last_selected: Option<Tick>,
    last_file: Option<String>,
    filter: String,
    open: HashMap<String, bool>,
    /// Why a file could not be opened, and how it was then.
    problem: Option<(String, FileStamp, String)>,
    /// How many entities use a file, and when they were counted.
    users: Option<(String, Instant, usize)>,
    last_look: Option<(Instant, LookKey)>,
    content: Content,
    body: Option<Entity>,
    sections: ShownSections,
}

/// When a file was changed last, and its size.
type FileStamp = Option<(SystemTime, u64)>;

fn stamp_of(world: &World, path: &str) -> FileStamp {
    let file = world.get_resource::<ProjectFiles>()?.place(path);
    let data = file.metadata().ok()?;
    Some((data.modified().ok()?, data.len()))
}

#[derive(Clone, Debug, PartialEq)]
struct LookKey {
    entity: Option<Entity>,
    file: Option<String>,
    slot: Option<String>,
    filter: String,
    open: HashMap<String, bool>,
    changed: Option<Tick>,
}

impl MaterialPanel {
    pub(super) fn open_section(&mut self, name: &str, is_open: bool) {
        self.open.insert(name.to_owned(), is_open);
    }

    /// Shows the material file at `path` until something else is selected.
    pub(super) fn show_file(&mut self, path: String) {
        self.file = Some(path);
        self.problem = None;
        self.users = None;
        self.last_look = None;
    }

    pub(super) fn subject(&self) -> &Subject {
        &self.content.subject
    }

    /// Shows a material of the selected model.
    fn show_slot(&mut self, slot: String) {
        self.file = None;
        self.slot = Some(slot);
        self.last_look = None;
    }
}

#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct PanelBody;

#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct TitleText;

/// The dot beside the title of a file with unsaved changes.
#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct UnsavedDot;

#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct NoteText;

/// The buttons beside the title, and those below the preview.
#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct Actions;

#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct SlotList;

#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct PreviewBox;

#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct FilterBox;

#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct SectionList;

#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct ShapeButton(PreviewShape);

/// The material of a model that a row of the list is for.
#[derive(Component, Clone, Debug, Default)]
pub(super) struct SlotRow(pub(super) Option<(Entity, String)>);

pub(super) fn material_panel() -> impl Scene {
    bsn! {
        InspectorUi
        PanelBody
        @subpane_body()
        Node {
            min_height: px(0),
            row_gap: px(6),
        }
        Children [
            Node {
                align_items: AlignItems::Center,
                column_gap: px(4),
                min_height: px(24),
                flex_shrink: 0.0,
            }
            Children [
                @label("")
                TitleText
                TextLayout { linebreak: LineBreak::NoWrap }
                Node {
                    flex_grow: 1.0,
                    flex_basis: px(0),
                    min_width: px(0),
                    overflow: Overflow::clip_x(),
                }
                --
                UnsavedDot
                Node {
                    display: Display::None,
                    width: px(8),
                    height: px(8),
                    flex_shrink: 0.0,
                    border_radius: BorderRadius::MAX,
                }
                ThemeBackgroundColor(tokens::TEXT_MAIN)
                --
                Actions
                Node {
                    column_gap: px(4),
                    flex_shrink: 0.0,
                }
            ]
            --
            SlotList
            Node {
                display: Display::None,
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Stretch,
                row_gap: px(2),
                flex_shrink: 0.0,
            }
            --
            @preview_box()
            --
            @small_text("")
            NoteText
            ThemeTextColor(tokens::TEXT_DIM)
            --
            @FeathersTextInputContainer
            FilterBox
            Node {
                flex_grow: 0.0,
                flex_shrink: 0.0,
                padding: UiRect {
                    left: px(8),
                    right: px(6),
                },
            }
            Children [
                @FeathersTextInput
                TextFont {
                    font_size: size::SMALL_FONT,
                }
                template(|_| Ok(Placeholder::new("Filter...")))
                on(change_filter)
                --
                @icon(icons::FILTER)
                Node {
                    flex_shrink: 0.0,
                }
            ]
            --
            #sections
            SectionList
            ThemedText
            Node {
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Stretch,
                row_gap: px(6),
                flex_grow: 1.0,
                flex_basis: px(0),
                min_height: px(0),
                overflow: Overflow::scroll_y(),
            }
            ScrollArea
            --
            @FeathersScrollbar {
                @target: #sections,
                @orientation: {ControlOrientation::Vertical}
            }
            Node {
                position_type: PositionType::Absolute,
                right: px(1),
                top: px(6),
                bottom: px(6),
                width: px(4),
            }
        ]
    }
}

fn preview_box() -> impl Scene {
    let light = described_tooltip(PopoverSide::Top, |_, _| TooltipParts {
        label: Some("Change the Light".into()),
        description: Some("Shows the material in another light".into()),
        ..Default::default()
    });
    let background = described_tooltip(PopoverSide::Top, |_, _| TooltipParts {
        label: Some("Change the Background".into()),
        description: Some("Shows the material in front of another color".into()),
        ..Default::default()
    });
    bsn! {
        PreviewBox
        Node {
            height: px(220),
            flex_shrink: 0.0,
            border: px(1),
            overflow: Overflow::clip(),
        }
        ThemeBorderColor(tokens::CARD_BORDER)
        Children [
            PreviewNode
            ImageNode
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                top: px(0),
                width: percent(100),
                height: percent(100),
            }
            on(turn_preview)
            on(zoom_preview)
            --
            Node {
                position_type: PositionType::Absolute,
                left: px(6),
                bottom: px(6),
                column_gap: px(1),
            }
            Children [
                @shape_button("Sphere", PreviewShape::Sphere, RoundedCorners::Left)
                --
                @shape_button("Cube", PreviewShape::Cube, RoundedCorners::None)
                --
                @shape_button("Plane", PreviewShape::Plane, RoundedCorners::None)
                --
                @shape_button("Selected", PreviewShape::Selected, RoundedCorners::Right)
            ]
            --
            Node {
                position_type: PositionType::Absolute,
                right: px(6),
                bottom: px(6),
                column_gap: px(2),
            }
            Children [
                @FeathersToolButton {
                    @caption: bsn! { @icon(icons::LIGHT) },
                }
                @{light}
                on(change_light)
                --
                @FeathersToolButton {
                    @caption: bsn! { @icon(icons::SCENE_VIEW) },
                }
                @{background}
                on(change_background)
            ]
        ]
    }
}

fn shape_button(text: &'static str, shape: PreviewShape, corners: RoundedCorners) -> impl Scene {
    bsn! {
        @FeathersToolButton {
            @caption: bsn! { @caption(text) },
            @corners: {corners},
        }
        ShapeButton({shape})
        InheritableFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: size::SMALL_FONT,
            weight: FontWeight::NORMAL,
        }
        on(change_shape)
    }
}

fn change_shape(
    activate: On<Activate>,
    buttons: Query<&ShapeButton>,
    mut preview: ResMut<MaterialPreview>,
) {
    if let Ok(button) = buttons.get(activate.event_target()) {
        preview.shape = button.0;
    }
}

fn change_light(_: On<Activate>, mut preview: ResMut<MaterialPreview>) {
    preview.next_light();
}

fn change_background(_: On<Activate>, mut preview: ResMut<MaterialPreview>) {
    preview.next_background();
}

fn change_filter(
    change: On<TextEditChange>,
    inputs: Query<&EditableText>,
    mut panel: ResMut<MaterialPanel>,
) {
    if let Ok(input) = inputs.get(change.event_target())
        && input.value() != panel.filter.as_str()
    {
        panel.filter = input.value().to_string();
    }
}

pub(super) fn color_shape_buttons(
    preview: Res<MaterialPreview>,
    mut buttons: Query<(&ShapeButton, &mut ButtonVariant)>,
) {
    for (button, mut variant) in &mut buttons {
        variant.set_if_neq(ButtonVariant::selected(button.0 == preview.shape));
    }
}

/// Whether a material can be read from the file at `path`.
pub(crate) fn is_material_file(world: &World, path: &str) -> bool {
    let types = world.get_resource::<FileTypes>();
    let ty = types.and_then(|types| types.of(path));
    ty.is_some_and(|(key, _)| key == FileTypes::MATERIAL)
}

/// Shows what was selected last, an entity or a material file, in the panel.
pub(super) fn show_material(world: &mut World, bodies: &mut QueryState<Entity, With<PanelBody>>) {
    let Some(body) = bodies.iter(world).next() else {
        return;
    };
    world.resource_scope(|world, mut panel: Mut<MaterialPanel>| {
        let panel = &mut *panel;
        if panel.body != Some(body) {
            panel.body = Some(body);
            panel.content = Content::default();
            panel.sections = ShownSections::default();
            panel.last_look = None;
            show_content(world, body, &Content::default());
        }
        follow_selection(world, panel);
        let shown = match panel.subject() {
            Subject::File { place, .. } => Some(place.entity),
            _ => panel.last_entity,
        };
        let node = shown.and_then(|entity| world.get_entity(entity).ok());
        let changed = node.and_then(|entity| Some(entity.get_ref::<SceneNode>()?.last_changed()));
        let key = LookKey {
            entity: panel.last_entity,
            file: panel.file.clone(),
            slot: panel.slot.clone(),
            filter: panel.filter.clone(),
            open: panel.open.clone(),
            changed,
        };
        let now = Instant::now();
        let is_known = panel.last_look.as_ref();
        if is_known.is_some_and(|(last, known)| *known == key && now - *last < PAUSE) {
            return;
        }
        panel.last_look = Some((now, key));
        look(world, panel, body);
    });
}

/// Goes on with the material file at `path` after the selection that was just made.
pub(super) fn keep_file(world: &mut World, path: String) {
    world.resource_scope(|world, mut panel: Mut<MaterialPanel>| {
        follow_selection(world, &mut panel);
        panel.show_file(path);
    });
}

fn follow_selection(world: &World, panel: &mut MaterialPanel) {
    let selection = world.get_resource_ref::<InspectorSelection>();
    let changed = selection.as_ref().map(DetectChanges::last_changed);
    let entity = selection.and_then(|selection| selected(&selection));
    if changed != panel.last_selected {
        panel.last_selected = changed;
        if entity != panel.last_entity {
            panel.last_entity = entity;
            panel.slot = None;
        }
        if entity.is_some() {
            panel.file = None;
        }
    }
    let file = world.get_resource::<ProjectFiles>();
    let file = file.and_then(ProjectFiles::selected);
    let buttons = world.get_resource::<ButtonInput<MouseButton>>();
    let is_dragged = world.contains_resource::<FileDrag>();
    let is_pressed = buttons.is_some_and(|buttons| buttons.pressed(MouseButton::Left));
    if file != panel.last_file.as_deref() && (is_dragged || !is_pressed) {
        panel.last_file = file.map(ToOwned::to_owned);
        let file = file.filter(|file| !is_dragged && is_material_file(world, file));
        if let Some(file) = file {
            panel.show_file(file.to_owned());
        }
    }
}

fn look(world: &mut World, panel: &mut MaterialPanel, body: Entity) {
    let content = content(world, panel);
    let place = content.subject.place().cloned();
    let entries = place.as_ref().map(|place| fields_at(world, place));
    let mut entries = entries.unwrap_or_default();
    let settings = place
        .as_ref()
        .and_then(|place| settings_section(world, place, &mut entries, &panel.filter, &panel.open));

    let entered = world.resource::<EnteredTransform>();
    let entered = place.as_ref().and_then(|place| entered.of(place.entity));
    let sections = sections(&entries, &panel.filter, entered);
    let sections = settings.into_iter().chain(sections).collect::<Vec<_>>();
    let set = place.as_ref().and_then(|place| settings_at(world, place));
    let set = set.unwrap_or_default();
    let saved = world.resource::<SavedMaterials>();
    let saved = match &content.subject {
        Subject::File { place, .. } if content.is_unsaved => saved.get(place.entity),
        _ => None,
    };
    let changed = sections.iter().map(|section| {
        let rows = section.rows.iter();
        rows.map(|row| saved.is_some_and(|saved| is_changed(row, saved, &set)))
            .collect()
    });
    let changed = changed.collect();

    let shown_mesh = match &content.subject {
        Subject::File { place, .. } | Subject::Written(place) => object_of(world, place.entity),
        Subject::Fixed { slot: None, entity } => object_of(world, *entity),
        Subject::Fixed { .. } => {
            let mut slots = content.slots.iter();
            let slot = slots.find(|slot| Some(&slot.name) == content.slot.as_ref());
            slot.map(|slot| slot.mesh)
        }
        _ => None,
    };
    let held = shown_mesh.map_or_else(Vec::new, |mesh| held_materials(world, mesh));
    let object = panel
        .last_entity
        .and_then(|entity| object_of(world, entity));
    let material = held.into_iter().next().map(|held| held.handle);
    let file = match &content.subject {
        Subject::File { path, .. } => Some(path.clone()),
        _ => None,
    };
    world.insert_resource(Previewed {
        material,
        file,
        object,
    });

    if content != panel.content {
        show_content(world, body, &content);
        panel.content = content;
    }
    let Some(list) = part::<SectionList>(world, body) else {
        return;
    };
    world.insert_resource(OpenSections {
        open: panel.open.clone(),
        is_filtered: !panel.filter.is_empty(),
    });
    panel
        .sections
        .show(world, list, place.as_ref(), sections, changed);
}

/// Which sections the user opened or closed.
#[derive(Resource, Default)]
pub(super) struct OpenSections {
    open: HashMap<String, bool>,
    is_filtered: bool,
}

impl OpenSections {
    pub(super) fn is_open(&self, section: &Section) -> bool {
        let is_open = self.open.get(&section.name).copied();
        self.is_filtered || is_open.unwrap_or_else(|| section.is_open_at_start())
    }
}

/// Whether a value of `row` is not the one in `saved`. `settings` are those of the shader.
fn is_changed(row: &Row, saved: &SavedMaterial, settings: &[ShaderSetting]) -> bool {
    if let Some(part) = &row.setting {
        let is_named = |set: &&ShaderSetting| set.name == part.name;
        return saved.settings.iter().find(is_named) != settings.iter().find(is_named);
    }
    let saved = &saved.fields;
    let differs = |path: &str, value: &FieldValue| saved.get(path) != Some(value);
    let texture = row.texture.as_ref();
    let is_texture_changed =
        texture.is_some_and(|texture| differs(&texture.field.path, &texture.field.value));
    is_texture_changed
        || match &row.value {
            RowValue::Nothing => false,
            RowValue::Field(entry) => differs(&entry.path, &entry.value),
            RowValue::Axes(axes) => axes.iter().any(|axis| differs(&axis.path, &axis.value)),
            RowValue::Transform(part, transform) => {
                let old = transform.read_again(saved);
                let new = transform.part(*part).into_iter();
                old.is_none_or(|old| {
                    let old = old.part(*part).into_iter();
                    new.zip(old).any(|(new, old)| (new - old).abs() > 1e-4)
                })
            }
        }
}

fn content(world: &mut World, panel: &mut MaterialPanel) -> Content {
    let entity = panel.last_entity;
    let entity = entity.filter(|entity| scene_root(world, *entity).is_some());
    let mut content = Content::default();
    if let Some(entity) = entity {
        content.slots = slots_of(world, entity);
        content.model = (!content.slots.is_empty()).then_some(entity);
    }
    if let Some(path) = panel.file.clone() {
        show_file_in(world, panel, &mut content, &path);
        let mut slots = content.slots.iter();
        let slot = slots.find(|slot| slot.replaced.as_ref() == Some(&path));
        content.slot = slot.map(|slot| slot.name.clone());
        if content.slot.is_none() {
            content.slots.clear();
            content.model = None;
        }
        return content;
    }
    let Some(entity) = entity else {
        content.title = "Material".into();
        content.note = "Select an object in the scene or a material in Project Files".into();
        return content;
    };
    if content.model.is_some() {
        let chosen = panel.slot.as_ref();
        let slot = content.slots.iter().find(|slot| Some(&slot.name) == chosen);
        let Some(slot) = slot.or(content.slots.first()).cloned() else {
            return content;
        };
        content.slot = Some(slot.name.clone());
        if let Some(path) = slot.replaced {
            show_file_in(world, panel, &mut content, &path);
        } else {
            content.title = slot.name.clone();
            content.note =
                "This material is part of the model. Edit a copy to change it on this object"
                    .into();
            content.subject = Subject::Fixed {
                entity,
                slot: Some(slot.name),
            };
        }
        return content;
    }
    let groups = details_groups(world, entity).into_iter();
    let mut groups = groups.filter(|group| group.key.0.starts_with(MATERIALS));
    let Some(group) = groups.next() else {
        content.title = label_of(world, entity);
        content.note = "This object has no material".into();
        let has_mesh = preview_of(world, entity)
            .is_some_and(|object| world.get::<bevy_mesh::Mesh3d>(object).is_some());
        if has_mesh {
            content.subject = Subject::Missing(entity);
        }
        return content;
    };
    let place = Edited {
        entity,
        component: group.key.0.to_string(),
    };
    match group.fields.first().map(|entry| &entry.value) {
        Some(FieldValue::Asset {
            path: Some(path), ..
        }) => {
            if path.contains('#') || !is_material_file(world, path) {
                content.title = name_of(path).to_owned();
                content.note =
                    "This material is part of another file. Edit a copy to change it".into();
                content.subject = Subject::Fixed { entity, slot: None };
            } else {
                let path = path.clone();
                show_file_in(world, panel, &mut content, &path);
            }
        }
        Some(FieldValue::Asset { value: Some(_), .. }) => {
            content.title = format!("Material of {}", label_of(world, entity));
            content.note =
                "Only this object uses the material, which is saved with the scene".into();
            content.subject = Subject::Written(place);
        }
        _ => {
            content.title = label_of(world, entity);
            content.note = "This object has no material".into();
            content.subject = Subject::Missing(entity);
        }
    }
    content
}

/// Opens the file at `path` if it is not open, and shows it in `content`.
fn show_file_in(world: &mut World, panel: &mut MaterialPanel, content: &mut Content, path: &str) {
    content.title = name_of(path).to_owned();
    let known = panel.problem.as_ref();
    let known = known.filter(|(failed, ..)| failed == path);
    if let Some((.., problem)) = known.filter(|(_, stamp, _)| *stamp == stamp_of(world, path)) {
        content.note.clone_from(problem);
        return;
    }
    let Some(files) = world.get_resource::<MaterialFiles>().copied() else {
        content.note = "Material files cannot be edited here".into();
        return;
    };
    let opened = (files.open)(world, path).and_then(|root| {
        let place = material_place(world, root);
        place.ok_or_else(|| "The type of the material is not known".to_owned())
    });
    match opened {
        Ok(place) => {
            content.is_unsaved = is_document_unsaved(world, place.entity);
            let note = world.get::<EditorDocument>(place.entity);
            let note = note.map(|document| &*document.note);
            if let Some(note) = note.filter(|note| !note.is_empty()) {
                content.note = format!("{}: {note}", content.title);
            }
            if let Some(problem) = shader_problem(world, &place) {
                content.note = problem;
            }
            let known = panel.users.as_ref();
            let known = known.filter(|(of, when, _)| of == path && when.elapsed() < PAUSE);
            let users = match known {
                Some((.., count)) => *count,
                None => {
                    let count = users_of(world, path).len();
                    panel.users = Some((path.to_owned(), Instant::now(), count));
                    count
                }
            };
            content.users = Some(users);
            content.subject = Subject::File {
                place,
                path: path.to_owned(),
            };
        }
        Err(problem) => {
            content.note.clone_from(&problem);
            panel.problem = Some((path.to_owned(), stamp_of(world, path), problem));
        }
    }
}

/// Where the material in the document of a file is.
pub(super) fn material_place(world: &World, root: Entity) -> Option<Edited> {
    let mut groups = details_groups(world, root).into_iter();
    let group = groups.find(|group| group.key.0.starts_with(MATERIALS))?;
    Some(Edited {
        entity: root,
        component: group.key.0.to_string(),
    })
}

/// The entities of the open scene that use the material file at `path`.
pub(super) fn users_of(world: &World, path: &str) -> Vec<Entity> {
    let Some(scene) = active_scene(world) else {
        return Vec::new();
    };
    let Some(assets) = world.get_resource::<AssetServer>() else {
        return Vec::new();
    };
    let wanted = AssetPath::from(path.to_owned());
    let mut components = material_components(world);
    components.extend(world.component_id::<ReplacedMaterials>());
    let is_used = |entity: &Entity| {
        let Some(object) = preview_of(world, *entity) else {
            return false;
        };
        let has_one = world.get_entity(object).is_ok_and(|object| {
            components
                .iter()
                .any(|component| object.contains_id(*component))
        });
        if !has_one {
            return false;
        }
        let held = held_materials(world, object).into_iter();
        let mut held = held.filter_map(|held| assets.get_path(held.handle.id()));
        let replaced = world.get::<ReplacedMaterials>(object);
        let mut replaced = replaced.into_iter().flat_map(|replaced| &replaced.0);
        held.any(|path| path == wanted)
            || replaced.any(|it| assets.get_path(it.material.id()).as_ref() == Some(&wanted))
    };
    let entities = scene_entities(world, scene).into_iter();
    entities.filter(is_used).collect()
}

/// The materials of the model that `entity` shows, by name.
pub(super) fn slots_of(world: &World, entity: Entity) -> Vec<Slot> {
    let Some(object) = preview_of(world, entity) else {
        return Vec::new();
    };
    let (Some(_), Some(assets)) = (
        world.get::<WorldAssetRoot>(object),
        world.get_resource::<AssetServer>(),
    ) else {
        return Vec::new();
    };
    let replaced = world.get::<ReplacedMaterials>(object);
    let mut slots = Vec::<Slot>::new();
    for mesh in model_meshes(world, object) {
        let Some(name) = material_slot(world.entity(mesh), assets) else {
            continue;
        };
        let known = slots.iter_mut().find(|slot| slot.name == name);
        if let Some(known) = known {
            let is_mirrored = |mesh| is_mirrored_mesh(world.entity(mesh), assets);
            if is_mirrored(known.mesh) && !is_mirrored(mesh) {
                known.mesh = mesh;
            }
            continue;
        }
        let replaced = replaced.into_iter().flat_map(|replaced| &replaced.0);
        let mut replaced = replaced.filter(|replaced| replaced.slot == name);
        let replaced = replaced
            .next()
            .and_then(|it| assets.get_path(it.material.id()));
        slots.push(Slot {
            name,
            replaced: replaced.map(|path| path.to_string()),
            mesh,
        });
    }
    slots.sort_by(|a, b| a.name.cmp(&b.name));
    slots
}

/// The entity with the component `C` in the panel `body`.
fn part<C: Component>(world: &World, body: Entity) -> Option<Entity> {
    let mut waiting = Vec::from([body]);
    while let Some(entity) = waiting.pop() {
        if world.get::<C>(entity).is_some() {
            return Some(entity);
        }
        waiting.extend(world.get::<Children>(entity).into_iter().flatten());
    }
    None
}

fn set_text(world: &mut World, entity: Option<Entity>, text: &str) {
    if let Some(mut shown) = entity.and_then(|entity| world.get_mut::<Text>(entity))
        && shown.0 != text
    {
        shown.0 = text.to_owned();
    }
}

fn set_shown(world: &mut World, entity: Option<Entity>, is_shown: bool) {
    let display = if is_shown {
        Display::Flex
    } else {
        Display::None
    };
    if let Some(mut node) = entity.and_then(|entity| world.get_mut::<Node>(entity))
        && node.display != display
    {
        node.display = display;
    }
}

fn show_content(world: &mut World, body: Entity, content: &Content) {
    let title = part::<TitleText>(world, body);
    set_text(world, title, &content.title);
    let dot = part::<UnsavedDot>(world, body);
    set_shown(world, dot, content.is_unsaved);
    let note = part::<NoteText>(world, body);
    set_text(world, note, &content.note);
    set_shown(world, note, !content.note.is_empty());
    let has_rows = content.subject.place().is_some();
    let has_preview = has_rows || matches!(content.subject, Subject::Fixed { .. });
    let preview = part::<PreviewBox>(world, body);
    set_shown(world, preview, has_preview);
    if let Some(preview) = preview {
        let mut preview = world.entity_mut(preview);
        match has_rows {
            true => preview.insert(slots::TEXTURES_AREA),
            false => preview.remove::<FileDropArea>(),
        };
    }
    let filter = part::<FilterBox>(world, body);
    set_shown(world, filter, has_rows);

    if let Some(actions) = part::<Actions>(world, body) {
        world.entity_mut(actions).despawn_children();
        show_actions(world, actions, content);
    }
    let list = part::<SlotList>(world, body);
    set_shown(world, list, content.model.is_some());
    if let (Some(list), Some(model)) = (list, content.model) {
        world.entity_mut(list).despawn_children();
        for slot in &content.slots {
            let is_shown = content.slot.as_ref() == Some(&slot.name);
            slots::show_slot(world, list, model, slot, is_shown);
        }
    }
}

fn show_actions(world: &mut World, parent: Entity, content: &Content) {
    let plain = || ButtonVariant::Normal;
    match &content.subject {
        Subject::File { path, .. } => {
            let run = RunOperation::new::<SelectMaterialUsers>()
                .with_args(OperationArgs::new().with("path", path.clone()));
            let count = content.users.unwrap_or_default();
            action(world, parent, &format!("Used by {count}"), plain(), run);
            let run = RunOperation::new::<SaveMaterial>()
                .with_args(OperationArgs::new().with("path", path.clone()));
            let variant = match content.is_unsaved {
                true => ButtonVariant::Primary,
                false => plain(),
            };
            action(world, parent, "Save", variant, run);
        }
        Subject::Written(Edited { entity, .. }) => {
            let run = RunOperation::new::<SaveMaterialAsFile>()
                .with_args(OperationArgs::new().with("entity", *entity));
            action(world, parent, "Save as File", plain(), run);
        }
        Subject::Fixed { entity, slot } => {
            let mut args = OperationArgs::new().with("entity", *entity);
            if let Some(slot) = slot {
                args = args.with("material", slot.clone());
            }
            let run = RunOperation::new::<SaveMaterialAsFile>().with_args(args);
            action(world, parent, "Edit a Copy", ButtonVariant::Primary, run);
        }
        Subject::Missing(entity) => {
            let run = RunOperation::new::<NewMaterial>()
                .with_args(OperationArgs::new().with("entity", *entity));
            action(world, parent, "New Material", ButtonVariant::Primary, run);
        }
        Subject::Nothing => {
            action(
                world,
                parent,
                "New Material",
                plain(),
                RunOperation::new::<NewMaterial>(),
            );
        }
    }
}

pub(super) fn action(
    world: &mut World,
    parent: Entity,
    text: &str,
    variant: ButtonVariant,
    run: RunOperation,
) -> Option<Entity> {
    let text = text.to_owned();
    let button = bsn! {
        InspectorUi
        @FeathersButton {
            @caption: bsn! { @caption(text) },
            @variant: {variant},
        }
        Node {
            height: px(22),
            flex_grow: 0.0,
            flex_shrink: 0.0,
            padding: UiRect::horizontal(px(8)),
        }
        InheritableFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: size::SMALL_FONT,
            weight: FontWeight::NORMAL,
        }
        template(move |_| Ok(run.clone()))
        @operation_tooltip(PopoverSide::Bottom)
    };
    add(world, parent, button)
}

/// Shows the material of a model whose row is clicked.
pub(super) fn choose_slot(
    activate: On<Activate>,
    rows: Query<&SlotRow>,
    mut panel: ResMut<MaterialPanel>,
) {
    if let Ok(SlotRow(Some((_, slot)))) = rows.get(activate.event_target()) {
        panel.show_slot(slot.clone());
    }
}

/// Shows a material file again that was already selected.
pub(super) fn show_clicked_file(
    click: On<PointerClick>,
    tiles: Query<&FileTile>,
    mut commands: Commands,
) {
    if let Ok(tile) = tiles.get(click.entity)
        && click.button == PointerButton::Primary
    {
        let path = tile.0.clone();
        commands.queue(move |world: &mut World| {
            if is_material_file(world, &path)
                && let Some(mut panel) = world.get_resource_mut::<MaterialPanel>()
            {
                panel.show_file(path);
            }
        });
    }
}

/// Adds the button for a new material to the toolbar of Project Files.
pub(super) fn add_new_button(tools: On<Add<FilesTools>>, mut commands: Commands) {
    let tools = tools.entity;
    commands.queue(move |world: &mut World| {
        let run = RunOperation::new::<NewMaterial>();
        action(world, tools, "New Material", ButtonVariant::Normal, run);
    });
}
