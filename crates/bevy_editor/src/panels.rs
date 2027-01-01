use bevy_app::{App, Update};
use bevy_ecs::prelude::*;
use bevy_inspector::overlay::InspectorPanels;
use bevy_log::warn;
use bevy_ui_widgets::{DockLeaf, DockTree};

/// The key of a panel whose tab is selected once the dock has it.
#[derive(Resource)]
struct PanelToSelect(&'static str);

pub(crate) fn add_panel_selection(app: &mut App) {
    app.add_systems(
        Update,
        select_panel.run_if(resource_exists::<PanelToSelect>),
    );
}

/// Opens the panel under `key` and selects its tab.
pub fn show_panel(world: &mut World, key: &'static str) {
    if let Some(mut panels) = world.get_resource_mut::<InspectorPanels>() {
        panels.set_open(key, true);
        world.insert_resource(PanelToSelect(key));
    }
}

fn select_panel(
    panel: Res<PanelToSelect>,
    mut docks: Query<&mut DockTree>,
    mut commands: Commands,
) {
    for mut dock in &mut docks {
        if let Some((group, tab)) = dock.find_panel(panel.0) {
            if dock.leaf(group).and_then(DockLeaf::active) != Some(tab)
                && let Err(error) = dock.set_active(group, tab)
            {
                warn!("the panel {} cannot be selected: {error:?}", panel.0);
            }
            commands.remove_resource::<PanelToSelect>();
        }
    }
}
