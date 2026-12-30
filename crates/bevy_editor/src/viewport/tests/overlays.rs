use bevy_feathers::controls::FeathersMenuItemCheckbox;
use bevy_operations::{operation::Operation, ui::RunOperation};
use bevy_ui::{Checked, InteractionDisabled};

use super::*;

fn overlays(app: &App) -> &EditorOverlays {
    app.world().resource()
}

fn toggle(app: &mut App, key: &str) {
    app.world_mut()
        .run_operation_with::<ToggleOverlay>(ToggleOverlay::args(key))
        .unwrap();
    app.update();
    app.update();
}

fn toggle_all(app: &mut App) {
    app.world_mut().run_operation::<ToggleOverlays>().unwrap();
    app.update();
    app.update();
}

/// The entries of the menu, whether they are checked and whether they can be chosen.
fn entries(app: &mut App) -> Vec<(String, bool, bool)> {
    let world = app.world_mut();
    let mut items = world.query_filtered::<(
        &RunOperation,
        Has<Checked>,
        Has<InteractionDisabled>,
    ), With<FeathersMenuItemCheckbox>>();
    let mut entries = items
        .iter(world)
        .filter(|(run, ..)| run.id == ToggleOverlay::ID)
        .map(|(run, is_checked, is_disabled)| {
            let key = run.args.get::<String>("overlay").unwrap().clone();
            (key, is_checked, !is_disabled)
        })
        .collect::<Vec<_>>();
    entries.sort();
    entries
}

fn sees_outlines(app: &mut App) -> bool {
    let camera = viewport_camera(app);
    let layers = app.world().get::<RenderLayers>(camera).unwrap();
    layers.intersects(&RenderLayers::layer(OUTLINE_LAYER))
}

#[test]
fn the_menu_has_an_entry_for_each_registered_overlay() {
    let mut app = viewport_app();
    app.update();
    let built_in = [
        EditorOverlays::HANDLES,
        EditorOverlays::MARKERS,
        EditorOverlays::OUTLINES,
    ];
    let all_shown = built_in.map(|key| (key.into(), true, true));
    assert_eq!(entries(&mut app), all_shown);

    app.register_viewport_overlay("test.paths", "Paths");
    app.update();
    app.update();
    toggle(&mut app, "test.paths");
    assert!(!overlays(&app).is_shown("test.paths"));
    let shown = entries(&mut app);
    assert_eq!(shown[..3], all_shown);
    assert_eq!(shown[3], ("test.paths".into(), false, true));
    toggle(&mut app, "test.paths");
    assert!(overlays(&app).is_shown("test.paths"));
}

#[test]
fn the_button_hides_all_overlays_and_brings_the_chosen_ones_back() {
    let mut app = viewport_app();
    toggle(&mut app, EditorOverlays::OUTLINES);
    toggle_all(&mut app);
    for key in [
        EditorOverlays::HANDLES,
        EditorOverlays::MARKERS,
        EditorOverlays::OUTLINES,
    ] {
        assert!(!overlays(&app).is_shown(key));
    }
    assert!(entries(&mut app).iter().all(|(.., enabled)| !enabled));
    let args = ToggleOverlay::args(EditorOverlays::HANDLES);
    assert!(app
        .world_mut()
        .run_operation_with::<ToggleOverlay>(args)
        .is_err());

    toggle_all(&mut app);
    assert!(overlays(&app).is_shown(EditorOverlays::HANDLES));
    assert!(!overlays(&app).is_shown(EditorOverlays::OUTLINES));
}

#[test]
fn an_overlay_nobody_registered_is_named_in_the_reason() {
    let mut app = viewport_app();
    let world = app.world_mut();
    let args = ToggleOverlay::args("nothing");
    assert!(world
        .run_operation_with::<ToggleOverlay>(args.clone())
        .is_err());
    let reason = world.operation_unavailable_reason(ToggleOverlay::ID, args);
    assert!(reason.unwrap().unwrap().contains("no overlay nothing"));
}

#[test]
fn hidden_handles_are_gone_until_they_are_shown() {
    let mut app = viewport_app();
    let entity = cube(&mut app, Vec3::ZERO);
    select(&mut app, entity);
    app.update();
    assert_eq!(count::<With<HandlePivot>>(&mut app), 1);
    toggle(&mut app, EditorOverlays::HANDLES);
    assert_eq!(count::<With<HandlePivot>>(&mut app), 0);
    toggle(&mut app, EditorOverlays::HANDLES);
    assert_eq!(count::<With<HandlePivot>>(&mut app), 1);
}

#[test]
fn outlines_are_hidden_from_the_cameras_of_the_viewports() {
    let mut app = viewport_app();
    assert!(sees_outlines(&mut app));
    toggle(&mut app, EditorOverlays::OUTLINES);
    assert!(!sees_outlines(&mut app));
    toggle(&mut app, EditorOverlays::OUTLINES);
    toggle_all(&mut app);
    assert!(!sees_outlines(&mut app));
}
