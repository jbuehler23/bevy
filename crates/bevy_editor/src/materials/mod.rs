//! The Material panel, which shows and edits the materials of a project.
//!
//! See [`MaterialsPlugin`].

mod live;
mod operations;
mod panel;
mod preview;
mod rows;
mod sections;
mod settings;
mod slots;
mod textures;
mod value;

#[cfg(test)]
mod tests;

pub(crate) use operations::{name_loader, show_material_file, use_file};
pub use operations::{
    NewMaterial, NewMaterialFromShader, NewMaterialFromTextures, SaveMaterial, SaveMaterialAsFile,
    SelectMaterialUsers, SetMaterialTextures, SetModelMaterial,
};
pub(crate) use panel::is_material_file;
pub use preview::{MaterialPreview, PreviewShape};
pub(crate) use settings::{set_texture, texture_at};
pub(crate) use textures::settle_images;
pub(crate) use value::{give_material, material_type, MATERIALS};

use alloc::string::String;

use bevy_app::{App, Plugin, PostUpdate, Update};
use bevy_ecs::prelude::*;
use bevy_inspector::{
    icons,
    overlay::{InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement, InspectorPanels},
};
use bevy_operations::{menu::OperationContextMenuAppExt, prelude::*};
use bevy_ui::UiSystems;

use crate::{
    EditorMenuAppExt, EditorMenuEntry, EditorMenus, EditorSceneAppExt, ProjectFilesPlugin,
};

/// Opens and makes the files of materials. A program that edits files adds it, and without it materials can
/// only be written in a scene.
#[derive(Resource, Clone, Copy, Debug)]
pub struct MaterialFiles {
    /// Opens the material file at a path in the asset folder, if it is not open yet, and returns the root of
    /// its document. That is an [`AssetDocument`](bevy_scene_document::AssetDocument) with an
    /// [`EditorDocument`](crate::EditorDocument) without a tab.
    pub open: fn(&mut World, &str) -> Result<Entity, String>,
    /// Writes a text to a new material file at a path, or at a free path like it, and returns where it is.
    pub create: fn(&mut World, &str, &str) -> Result<String, String>,
}

/// Adds a panel next to the details that shows the material of the selected entity or file.
#[derive(Default)]
pub struct MaterialsPlugin;

impl MaterialsPlugin {
    /// The key of the Material panel.
    pub const PANEL: &'static str = "editor.material";
}

impl Plugin for MaterialsPlugin {
    fn build(&self, app: &mut App) {
        app.register_inspector_panel(
            Self::PANEL,
            InspectorPanel::new(
                "Material",
                InspectorPanelPlacement::within(InspectorPanels::DETAILS),
                panel::material_panel,
            )
            .with_icon(icons::MESH),
        )
        .init_resource::<panel::MaterialPanel>()
        .init_resource::<panel::OpenSections>()
        .init_resource::<MaterialPreview>()
        .init_resource::<preview::Previewed>()
        .init_resource::<sections::EnteredTransform>()
        .init_resource::<live::SavedMaterials>()
        .register_operation::<NewMaterial>()
        .register_operation::<NewMaterialFromShader>()
        .register_operation::<NewMaterialFromTextures>()
        .register_operation::<SaveMaterial>()
        .register_operation::<SaveMaterialAsFile>()
        .register_operation::<SelectMaterialUsers>()
        .register_operation::<SetMaterialTextures>()
        .register_operation::<SetModelMaterial>()
        .add_scene_edit_operation::<SaveMaterialAsFile>()
        .add_scene_edit_operation::<SetModelMaterial>()
        .add_editor_menu_entry(
            EditorMenus::FILE,
            EditorMenuEntry::operation::<NewMaterial>(),
        )
        .add_context_menu_entry(
            ProjectFilesPlugin::CONTEXT_MENU,
            EditorMenuEntry::operation::<NewMaterialFromTextures>(),
        )
        .add_context_menu_entry(
            ProjectFilesPlugin::CONTEXT_MENU,
            EditorMenuEntry::operation::<NewMaterialFromShader>(),
        )
        .add_context_menu_entry(
            ProjectFilesPlugin::CONTEXT_MENU,
            EditorMenuEntry::operation::<SelectMaterialUsers>(),
        )
        .add_observer(panel::add_new_button)
        .add_observer(panel::show_clicked_file)
        .add_observer(live::remember_opened)
        .add_observer(rows::end_drag)
        .add_observer(rows::end_typing)
        .add_observer(rows::end_typing_on_enter)
        .add_systems(
            Update,
            (panel::show_material, panel::color_shape_buttons).chain(),
        )
        .add_systems(PostUpdate, preview::draw_preview.after(UiSystems::Layout));
        app.add_systems(
            PostUpdate,
            (live::remember_saved, live::show_open_materials).before(bevy_asset::AssetEventSystems),
        );
    }
}
