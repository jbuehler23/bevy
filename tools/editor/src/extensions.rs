//! Shows which extensions could not be loaded and why.

use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
};

use bevy::{
    editor::{
        extension::{check_editor_extension, EditorExtensions, RefusedExtension},
        remote::{EditorProblem, EditorRemoteAppExt},
    },
    feathers::{
        controls::{
            ButtonVariant, FeathersButton, FeathersDialog, FeathersDialogBody, FeathersDialogClose,
            FeathersDialogFooter, FeathersDialogHeader,
        },
        display::{caption, label, label_dim},
    },
    inspector::overlay::InspectorOverlay,
    prelude::*,
    ui_widgets::{Activate, RequestClose},
};

use crate::{shell::spawn_dialog, SETTINGS};

/// Shows a dialog with the [`EditorExtensions`] that were refused and lists them as problems.
pub struct ExtensionsPlugin;

impl Plugin for ExtensionsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<EditorExtensions>()
            .add_editor_problems(extension_problems)
            .add_systems(Update, show_refused);
    }
}

/// Marker for the dialog that lists the extensions that were not loaded.
#[derive(Component, Default, Clone)]
pub struct RefusedDialog;

/// The folder that the libraries of extensions are unpacked in.
pub fn cache_folder() -> Option<PathBuf> {
    Some(own_caches(|name| env::var_os(name))?.join("extensions"))
}

/// Opens the extension in `file` without adding its plugin. Returns its name, or why it does not fit.
#[expect(unsafe_code, reason = "The compiler cannot check the library.")]
pub fn check_extension(file: &Path) -> Result<String, String> {
    let cache = own_caches(|name| env::var_os(name)).map(|caches| caches.join("checked"));
    let editor = bevy::editor_build!();
    // SAFETY: The user named the file to open it, so its code is trusted like a program they start.
    let result = unsafe { check_editor_extension(file, cache.as_deref(), editor.as_ref()) };
    result
        .map(|info| format!("{} {}", info.name, info.version))
        .map_err(|error| error.to_string())
}

/// The folder for files the editor can make again. There is none when `variable` names no folder of the
/// user.
fn own_caches(variable: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let folder = |name: &str| {
        let folder = variable(name).map(PathBuf::from);
        folder.filter(|folder| folder.is_absolute())
    };
    let caches = if cfg!(windows) {
        folder("LOCALAPPDATA")
    } else if cfg!(target_vendor = "apple") {
        folder("HOME").map(|home| home.join("Library/Caches"))
    } else {
        folder("XDG_CACHE_HOME").or_else(|| Some(folder("HOME")?.join(".cache")))
    };
    Some(caches?.join(SETTINGS))
}

fn extension_problems(world: &mut World) -> Vec<EditorProblem> {
    let refused = world.resource::<EditorExtensions>().refused.iter();
    refused
        .map(|refused| EditorProblem {
            kind: "extension".into(),
            message: format!("The extension {} was not loaded", refused.name()),
            details: refused.error.to_string(),
            file: Some(refused.file.display().to_string()),
            line: None,
            column: None,
            entity: None,
        })
        .collect()
}

fn show_refused(
    extensions: Res<EditorExtensions>,
    overlay: Single<Entity, With<InspectorOverlay>>,
    mut shown: Local<bool>,
    mut commands: Commands,
) {
    if !*shown && !extensions.refused.is_empty() {
        spawn_dialog(&mut commands, *overlay, refused_dialog(&extensions.refused));
    }
    *shown = true;
}

fn refused_dialog(refused: &[RefusedExtension]) -> impl Scene + use<> {
    let rows: Vec<_> = refused
        .iter()
        .map(|refused| refused_row(refused.name(), refused.error.to_string()))
        .collect();
    bsn! {
        @FeathersDialog {
            @width: px(620),
            @contents: bsn_list! {
                @FeathersDialogHeader Children [
                    @caption("Extensions that were not loaded")
                    --
                    @FeathersDialogClose
                ]
                --
                @FeathersDialogBody
                Node {
                    row_gap: px(12),
                }
                Children [
                    {rows}
                ]
                --
                @FeathersDialogFooter Children [
                    @FeathersButton {
                        @caption: bsn! { @caption("Continue") },
                        @variant: ButtonVariant::Primary,
                    }
                    on(|activate: On<Activate>, mut commands: Commands| {
                        commands.trigger(RequestClose { source: activate.event_target() });
                    })
                ]
            }
        }
        RefusedDialog
        on(|close: On<RequestClose>, mut commands: Commands| {
            commands.entity(close.event_target()).despawn();
        })
    }
}

fn refused_row(name: String, reason: String) -> impl Scene {
    bsn! {
        Node {
            flex_direction: FlexDirection::Column,
            row_gap: px(4),
        }
        Children [
            @label(name)
            --
            @label_dim(reason)
        ]
    }
}

#[cfg(test)]
mod tests {
    use bevy::editor::extension::EditorExtensionAppExt;

    use super::*;

    #[test]
    #[cfg(not(any(windows, target_vendor = "apple")))]
    fn libraries_are_only_unpacked_in_a_folder_of_the_user() {
        let folder = |variables: &'static [(&str, &str)]| {
            own_caches(|name| {
                let found = variables.iter().find(|(other, _)| *other == name);
                found.map(|(_, value)| value.into())
            })
        };
        let expected = |start: &str| Some(Path::new(start).join(SETTINGS));
        assert_eq!(
            folder(&[("HOME", "/home/ann")]),
            expected("/home/ann/.cache")
        );
        let both = &[("HOME", "/home/ann"), ("XDG_CACHE_HOME", "/caches")];
        assert_eq!(folder(both), expected("/caches"));
        assert_eq!(folder(&[]), None);
        assert_eq!(folder(&[("HOME", ""), ("XDG_CACHE_HOME", "caches")]), None);
    }

    #[test]
    fn a_check_names_what_is_wrong() {
        let error = check_extension(Path::new("missing.bext")).unwrap_err();
        assert!(error.contains("cannot load extensions"), "{error}");
    }

    #[test]
    #[expect(
        unsafe_code,
        reason = "The function that loads extensions trusts them."
    )]
    fn a_refused_extension_is_shown_with_its_reason_and_the_editor_goes_on() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::scene::ScenePlugin,
            ExtensionsPlugin,
        ))
        .init_asset::<Image>()
        .init_asset::<bevy::image::Svg>()
        .init_asset::<Font>();
        // SAFETY: There is no such file, so no code runs.
        unsafe {
            app.load_editor_extensions([PathBuf::from("missing")], None, bevy::editor_build!());
        }
        app.world_mut().spawn((Node::default(), InspectorOverlay));
        for _ in 0..3 {
            app.update();
        }

        let reason = app.world().resource::<EditorExtensions>().refused[0]
            .error
            .to_string();
        let world = app.world_mut();
        let texts: Vec<_> = world.query::<&Text>().iter(world).collect();
        assert!(texts.iter().any(|text| text.0 == "missing"));
        assert!(texts.iter().any(|text| text.0 == reason));

        let problems = extension_problems(world);
        assert_eq!(problems[0].message, "The extension missing was not loaded");
        assert_eq!(problems[0].details, reason);

        let mut dialogs = world.query_filtered::<Entity, With<RefusedDialog>>();
        let dialog = dialogs.single(world).unwrap();
        world.trigger(RequestClose { source: dialog });
        app.update();
        app.update();
        assert!(dialogs.iter(app.world()).next().is_none());
    }
}
