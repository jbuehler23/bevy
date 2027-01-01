use alloc::{
    borrow::ToOwned,
    string::{String, ToString},
};

use bevy_ecs::prelude::*;
use bevy_feathers::{
    constants::{fonts, icons, size},
    controls::{ButtonVariant, FeathersButton, FeathersToolButton},
    display::{caption, icon},
    font_styles::InheritableFont,
    theme::{ThemeTextColor, ThemedText},
    tokens,
};
use bevy_inspector::{
    entity_tree::InspectorUi,
    operation_tooltip::{described_tooltip, TooltipParts},
};
use bevy_operations::{prelude::*, run::OperationsWorldExt};
use bevy_picking::Pickable;
use bevy_scene::prelude::*;
use bevy_text::{FontSourceTemplate, FontWeight, LineBreak, TextLayout};
use bevy_ui::{px, AlignItems, JustifyContent, Node, Overflow, UiRect};
use bevy_ui_widgets::popover::PopoverSide;

use super::{
    operations::{SetMaterialTextures, SetModelMaterial},
    panel::{choose_slot, is_material_file, MaterialPanel, Slot, SlotRow},
    rows::add,
};
use crate::{
    files::{fill_symbol, name_of, FileDropArea},
    FileTypes,
};

/// Takes an image, and finds the others that belong to it.
pub(super) const TEXTURES_AREA: FileDropArea = FileDropArea {
    problem: |world, _, path| {
        (!is_image(world, path)).then(|| "Drop an image to set the textures".to_owned())
    },
    drop: |world, _, path| {
        let place = world.resource::<MaterialPanel>().subject().place().cloned();
        let place = place.ok_or("No material is shown")?;
        let args = SetMaterialTextures::args(path).with("entity", place.entity);
        run(world, SetMaterialTextures::ID, args)
    },
};

/// Takes a material file for a material of a model.
const SLOT_AREA: FileDropArea = FileDropArea {
    problem: |world, _, path| {
        (!is_material_file(world, path)).then(|| "Drop a material to use it here".to_owned())
    },
    drop: |world, node, path| {
        let Some(SlotRow(Some((entity, slot)))) = world.get::<SlotRow>(node).cloned() else {
            return Ok(());
        };
        let args = SetModelMaterial::args(entity, slot).with("path", path.to_owned());
        run(world, SetModelMaterial::ID, args)
    },
};

pub(super) fn is_image(world: &World, path: &str) -> bool {
    let types = world.get_resource::<FileTypes>();
    let ty = types.and_then(|types| types.of(path));
    ty.is_some_and(|(key, _)| key == FileTypes::IMAGE)
}

fn run(world: &mut World, id: &'static str, args: OperationArgs) -> Result<(), String> {
    let result = world.run_operation_for_reply(id, args);
    let (outcome, reply) = result.map_err(|error| error.to_string())?;
    match (outcome, reply.problem) {
        (OperationOutcome::Canceled, Some(problem)) => Err(problem),
        _ => Ok(()),
    }
}

/// Adds the row for a material of the model of `entity` to `list`.
pub(super) fn show_slot(
    world: &mut World,
    list: Entity,
    entity: Entity,
    slot: &Slot,
    is_shown: bool,
) {
    let row = bsn! {
        InspectorUi
        ThemedText
        Node {
            align_items: AlignItems::Center,
            column_gap: px(2),
        }
    };
    let Some(row) = add(world, list, row) else {
        return;
    };
    let key = (entity, slot.name.clone());
    world
        .entity_mut(row)
        .insert((SlotRow(Some(key.clone())), SLOT_AREA));
    let choose = bsn! {
        InspectorUi
        @FeathersButton {
            @variant: {ButtonVariant::selected(is_shown)},
        }
        Node {
            flex_grow: 1.0,
            flex_basis: px(0),
            min_width: px(0),
            height: px(24),
            justify_content: JustifyContent::Start,
            column_gap: px(6),
            padding: UiRect::horizontal(px(4)),
            overflow: Overflow::clip(),
        }
        InheritableFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: size::SMALL_FONT,
            weight: FontWeight::NORMAL,
        }
        on(choose_slot)
    };
    let Some(choose) = add(world, row, choose) else {
        return;
    };
    world.entity_mut(choose).insert(SlotRow(Some(key.clone())));
    if let Some(path) = &slot.replaced {
        let picture = bsn! {
            ThemedText
            Node {
                width: px(20),
                height: px(20),
                flex_shrink: 0.0,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                overflow: Overflow::clip(),
            }
            Pickable::IGNORE
        };
        if let Some(picture) = add(world, choose, picture) {
            fill_symbol(world, picture, path);
        }
    }
    let name = bsn! {
        @caption(slot.name.clone())
        TextLayout { linebreak: LineBreak::NoWrap }
        Node {
            flex_grow: 1.0,
        }
        Pickable::IGNORE
    };
    add(world, choose, name);
    let (text, color) = match &slot.replaced {
        Some(path) => (name_of(path).to_owned(), tokens::TEXT_MAIN),
        None => ("from the model".to_owned(), tokens::TEXT_DIM),
    };
    let used = bsn! {
        @caption(text)
        TextLayout { linebreak: LineBreak::NoWrap }
        ThemeTextColor({color})
        Pickable::IGNORE
    };
    add(world, choose, used);
    let run = RunOperation::new::<SetModelMaterial>();
    let args = SetModelMaterial::args(entity, slot.name.clone());
    let replace = tool(
        icons::CHEVRON_DOWN,
        run.clone().with_args(args.clone()),
        "Replace Material",
        "Chooses another material for this copy of the model",
    );
    add(world, row, replace);
    if slot.replaced.is_some() {
        let run = run.with_args(args.with("path", String::new()));
        let reset = tool(
            icons::X,
            run,
            "Use the Model's Material",
            "Removes the replacement",
        );
        add(world, row, reset);
    }
}

fn tool(
    svg: &'static str,
    run: RunOperation,
    label: &'static str,
    description: &'static str,
) -> impl Scene {
    let tooltip = described_tooltip(PopoverSide::Bottom, move |_, _| TooltipParts {
        label: Some(label.into()),
        description: Some(description.into()),
        ..Default::default()
    });
    bsn! {
        InspectorUi
        @FeathersToolButton {
            @caption: bsn! { @icon(svg) },
        }
        Node {
            height: px(24),
        }
        template(move |_| Ok(run.clone()))
        @{tooltip}
    }
}
