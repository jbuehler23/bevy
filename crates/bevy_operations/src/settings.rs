//! Saves the bindings of the [`OperationKeymap`] that differ from its defaults with `bevy_settings`,
//! for apps that add [`KeyBindingSettingsPlugin`].

use alloc::{
    borrow::Cow,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::{App, AppExit, Last, Plugin, PreStartup};
use bevy_ecs::{
    change_detection::DetectChangesMut,
    message::MessageReader,
    reflect::ReflectResource,
    resource::Resource,
    schedule::{
        common_conditions::{resource_changed, resource_exists},
        IntoScheduleConfigs,
    },
    system::{Commands, Res, ResMut},
};
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_settings::{
    ReflectSettingsGroup, SaveSettingsDeferred, SaveSettingsSync, SettingsGroup, SettingsPlugin,
};
use log::{debug, warn};

use crate::{
    args::OperationArgs,
    keys::{KeyBinding, KeyBindingOverride, KeyChord, OperationKeymap},
    OperationsPlugin,
};

/// Saves the bindings of the [`OperationKeymap`] that differ from its defaults in the
/// [`SavedKeyBindings`] settings group, between runs.
///
/// It needs `SettingsPlugin`, added after it, which loads the settings when it is added. Without this plugin the group is not a
/// settings group, so an app that uses `SettingsPlugin` for its own settings saves no key
/// bindings. It is not part of `DefaultPlugins`.
///
/// The saved changes are applied in `PreStartup`, and a change whose default binding is added
/// later is applied when it appears. The group is updated only when the bindings change after
/// that, by the user or the app; `bevy_settings` then writes it a second after the last change,
/// and when the app writes [`AppExit`]. A saved change that cannot be read as a binding, or whose
/// default binding never appears, is written back as it was.
#[derive(Default)]
pub struct KeyBindingSettingsPlugin;

impl Plugin for KeyBindingSettingsPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<OperationsPlugin>() {
            app.add_plugins(OperationsPlugin);
        }
        app.register_type::<SavedKeyBindings>()
            .register_type_data::<SavedKeyBindings, ReflectSettingsGroup>()
            .init_resource::<KeyBindingSettingsState>();
    }

    fn finish(&self, app: &mut App) {
        if !app.is_plugin_added::<SettingsPlugin>() {
            warn!("KeyBindingSettingsPlugin needs SettingsPlugin, so key bindings are not saved");
            return;
        }
        if !app.world().contains_resource::<SavedKeyBindings>() {
            warn!("SettingsPlugin was added before KeyBindingSettingsPlugin, so key bindings are not saved");
            return;
        }
        app.add_systems(
            PreStartup,
            apply_saved_key_bindings.run_if(resource_exists::<SavedKeyBindings>),
        )
        .add_systems(
            Last,
            (
                (apply_pending_key_bindings, store_key_bindings)
                    .chain()
                    .run_if(resource_changed::<OperationKeymap>),
                save_settings_on_exit,
            )
                .chain()
                .run_if(resource_exists::<SavedKeyBindings>),
        );
    }
}

/// The default key bindings that are bound to another chord or removed, kept in the
/// `keybindings` settings group by [`KeyBindingSettingsPlugin`].
///
/// Only changes are kept, so a default binding added by a later version still applies.
#[derive(Resource, SettingsGroup, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Resource, Default)]
#[settings_group(group = "keybindings")]
pub struct SavedKeyBindings {
    /// Default bindings bound to another chord.
    pub replaced: Vec<ReplacedKeyBinding>,
    /// Default bindings that were removed.
    pub removed: Vec<RemovedKeyBinding>,
}

/// A default binding bound to another chord, in [`SavedKeyBindings`].
#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Default)]
pub struct ReplacedKeyBinding {
    /// The id of the operation.
    pub operation: String,
    /// The context of the binding.
    pub context: String,
    /// The arguments the operation runs with.
    pub args: Vec<SavedOperationArg>,
    /// The default chord, as [`KeyChord`] formats it.
    pub default: String,
    /// The chord it is bound to instead.
    pub chord: String,
}

/// A default binding that was removed, in [`SavedKeyBindings`].
#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Default)]
pub struct RemovedKeyBinding {
    /// The id of the operation.
    pub operation: String,
    /// The context of the binding.
    pub context: String,
    /// The arguments the operation runs with.
    pub args: Vec<SavedOperationArg>,
    /// The default chord, as [`KeyChord`] formats it.
    pub chord: String,
}

/// One argument of a saved binding.
#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Default)]
pub struct SavedOperationArg {
    /// The parameter name.
    pub name: String,
    /// The value.
    pub value: SavedOperationValue,
}

/// The value of a [`SavedOperationArg`]. Arguments of other types are not saved.
#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default)]
pub enum SavedOperationValue {
    /// A boolean.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// A floating point number.
    Float(f64),
    /// A string.
    String(String),
}

impl Default for SavedOperationValue {
    fn default() -> Self {
        Self::Bool(false)
    }
}

impl ReplacedKeyBinding {
    /// The change this describes, or `None` when a chord does not parse.
    pub fn to_override(&self) -> Option<KeyBindingOverride> {
        Some(KeyBindingOverride {
            default: binding(&self.operation, &self.context, &self.args, &self.default)?,
            chord: Some(self.chord.parse().ok()?),
        })
    }
}

impl RemovedKeyBinding {
    /// The change this describes, or `None` when the chord does not parse.
    pub fn to_override(&self) -> Option<KeyBindingOverride> {
        Some(KeyBindingOverride {
            default: binding(&self.operation, &self.context, &self.args, &self.chord)?,
            chord: None,
        })
    }
}

impl SavedKeyBindings {
    /// The saved form of `overrides`. Bindings with an argument that is not a
    /// [`SavedOperationValue`] are left out.
    pub fn from_overrides<'a>(overrides: impl IntoIterator<Item = &'a KeyBindingOverride>) -> Self {
        let mut saved = Self::default();
        for change in overrides {
            let binding = &change.default;
            let Some(args) = saved_args(&binding.args) else {
                debug!(
                    "did not save the binding of `{}`: it has an argument of a type that is not saved",
                    binding.operation
                );
                continue;
            };
            let (operation, context) = (binding.operation.to_string(), binding.context.to_string());
            match change.chord {
                Some(chord) => saved.replaced.push(ReplacedKeyBinding {
                    operation,
                    context,
                    args,
                    default: binding.chord.to_string(),
                    chord: chord.to_string(),
                }),
                None => saved.removed.push(RemovedKeyBinding {
                    operation,
                    context,
                    args,
                    chord: binding.chord.to_string(),
                }),
            }
        }
        saved
    }

    /// The changes these bindings describe, leaving out the ones whose chords do not parse.
    pub fn to_overrides(&self) -> Vec<KeyBindingOverride> {
        let replaced = self
            .replaced
            .iter()
            .filter_map(ReplacedKeyBinding::to_override);
        let removed = self
            .removed
            .iter()
            .filter_map(RemovedKeyBinding::to_override);
        replaced.chain(removed).collect()
    }
}

fn saved_args(args: &OperationArgs) -> Option<Vec<SavedOperationArg>> {
    args.iter()
        .map(|(name, value)| {
            let value = if let Some(value) = value.try_downcast_ref::<bool>() {
                SavedOperationValue::Bool(*value)
            } else if let Some(value) = value.try_downcast_ref::<i64>() {
                SavedOperationValue::Int(*value)
            } else if let Some(value) = value.try_downcast_ref::<f64>() {
                SavedOperationValue::Float(*value)
            } else {
                SavedOperationValue::String(value.try_downcast_ref::<String>()?.clone())
            };
            Some(SavedOperationArg {
                name: name.into(),
                value,
            })
        })
        .collect()
}

fn binding(
    operation: &str,
    context: &str,
    args: &[SavedOperationArg],
    chord: &str,
) -> Option<KeyBinding> {
    let mut operation_args = OperationArgs::new();
    for arg in args {
        let name = arg.name.clone();
        match &arg.value {
            SavedOperationValue::Bool(value) => operation_args.set(name, *value),
            SavedOperationValue::Int(value) => operation_args.set(name, *value),
            SavedOperationValue::Float(value) => operation_args.set(name, *value),
            SavedOperationValue::String(value) => operation_args.set(name, value.clone()),
        }
    }
    let chord: KeyChord = chord.parse().ok()?;
    Some(
        KeyBinding::new(chord, Cow::Owned(operation.into()))
            .with_args(operation_args)
            .in_context(Cow::Owned(context.into())),
    )
}

/// The saved changes waiting for their default binding, and the changes the keymap had after the
/// last load or save, which a later difference is measured against.
#[derive(Resource, Default)]
struct KeyBindingSettingsState {
    pending: Vec<KeyBindingOverride>,
    baseline: Vec<KeyBindingOverride>,
}

fn apply_saved_key_bindings(
    saved: Res<SavedKeyBindings>,
    mut keymap: ResMut<OperationKeymap>,
    mut state: ResMut<KeyBindingSettingsState>,
) {
    for replaced in saved.replaced.iter().filter(|r| r.to_override().is_none()) {
        warn!(
            "Kept a saved key binding of `{}` that could not be read: `{}` to `{}`",
            replaced.operation, replaced.default, replaced.chord
        );
    }
    for removed in saved.removed.iter().filter(|r| r.to_override().is_none()) {
        warn!(
            "Kept a saved key binding of `{}` that could not be read: `{}`",
            removed.operation, removed.chord
        );
    }
    state.pending = saved
        .to_overrides()
        .into_iter()
        .filter(|change| !keymap.apply_override(change))
        .collect();
    state.baseline = keymap.overrides();
}

fn apply_pending_key_bindings(
    mut keymap: ResMut<OperationKeymap>,
    mut state: ResMut<KeyBindingSettingsState>,
) {
    let before = state.pending.len();
    let pending = core::mem::take(&mut state.pending);
    for change in pending {
        if keymap.defaults().any(|default| *default == change.default) {
            if !keymap.apply_override(&change) {
                debug!(
                    "a saved key binding of `{}` met a binding changed in this run",
                    change.default.operation
                );
            }
        } else {
            state.pending.push(change);
        }
    }
    if state.pending.len() != before {
        state.baseline = keymap.overrides();
    }
}

fn store_key_bindings(
    keymap: Res<OperationKeymap>,
    mut saved: ResMut<SavedKeyBindings>,
    mut state: ResMut<KeyBindingSettingsState>,
    mut commands: Commands,
) {
    let current = keymap.overrides();
    if current == state.baseline {
        return;
    }
    let bound = |change: Option<KeyBindingOverride>| {
        change.is_some_and(|change| keymap.defaults().any(|d| *d == change.default))
    };
    let mut next = SavedKeyBindings::from_overrides(&current);
    next.replaced.extend(
        saved
            .replaced
            .iter()
            .filter(|r| !bound(r.to_override()))
            .cloned(),
    );
    next.removed.extend(
        saved
            .removed
            .iter()
            .filter(|r| !bound(r.to_override()))
            .cloned(),
    );
    state.baseline = current;
    if saved.set_if_neq(next) {
        commands.queue(SaveSettingsDeferred::default());
    }
}

/// Saves changed settings when the app writes [`AppExit`].
fn save_settings_on_exit(mut exits: MessageReader<AppExit>, mut commands: Commands) {
    if exits.read().count() > 0 {
        commands.queue(SaveSettingsSync::IfChanged);
    }
}

#[cfg(test)]
mod tests {
    use core::time::Duration;
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    use bevy_app::TaskPoolPlugin;
    use bevy_ecs::prelude::*;
    use bevy_input::keyboard::KeyCode;
    use bevy_time::TimeUpdateStrategy;

    use super::*;
    use crate::prelude::*;

    struct Open;

    impl Operation for Open {
        const ID: &'static str = "test.open";
        const LABEL: &'static str = "Open";

        fn system() -> OperationSystem {
            OperationSystem::new(|_: InRef<OperationArgs>| OperationOutcome::Finished)
        }
    }

    fn settings_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(alloc::format!(
            "bevy_operations_{name}_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn write_settings(dir: &Path, text: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("settings.toml"), text).unwrap();
    }

    fn read_settings(dir: &Path) -> Option<String> {
        fs::read_to_string(dir.join("settings.toml")).ok()
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Setup {
        NoSettings,
        SettingsOnly,
        Saved,
    }

    fn keys_app(dir: &Path, setup: Setup) -> App {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            bevy_time::TimePlugin,
            OperationsPlugin,
        ))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            100,
        )))
        .register_operation::<Open>()
        .bind_operation::<Open>(KeyChord::character('o').with_ctrl())
        .add_key_binding(KeyBinding::of::<Open>(KeyChord::code(KeyCode::F2)).in_context("panel"))
        .bind_operation_by_id(
            Open::ID,
            OperationArgs::new()
                .with("path", String::from("a.txt"))
                .with("lines", 3_i64),
            KeyChord::character('a').with_alt(),
        );
        let settings = SettingsPlugin::new(dir.to_str().unwrap());
        match setup {
            Setup::NoSettings => {}
            Setup::SettingsOnly => {
                app.add_plugins(settings);
            }
            Setup::Saved => {
                app.add_plugins((KeyBindingSettingsPlugin, settings));
            }
        }
        app.finish();
        app.cleanup();
        app.update();
        app
    }

    fn exit(app: &mut App) {
        app.world_mut().write_message(AppExit::Success);
        app.update();
    }

    fn frames(app: &mut App, count: usize) {
        for _ in 0..count {
            app.update();
        }
    }

    fn chords(app: &App) -> Vec<(String, String)> {
        app.world()
            .resource::<OperationKeymap>()
            .iter()
            .map(|binding| (binding.context.to_string(), binding.chord.to_string()))
            .collect()
    }

    fn keymap(app: &mut App) -> Mut<'_, OperationKeymap> {
        app.world_mut().resource_mut::<OperationKeymap>()
    }

    #[test]
    fn changed_bindings_are_restored_in_a_fresh_app() {
        let dir = settings_dir("restored");
        let mut app = keys_app(&dir, Setup::Saved);
        keymap(&mut app).replace(
            Open::ID,
            &OperationArgs::new()
                .with("path", String::from("a.txt"))
                .with("lines", 3_i64),
            KeyChord::code(KeyCode::KeyW).with_alt(),
        );
        keymap(&mut app).remove(Open::ID, &OperationArgs::new());
        app.update();
        exit(&mut app);
        let text = read_settings(&dir).unwrap();
        assert!(text.contains("[[keybindings.replaced]]"), "{text}");
        assert!(text.contains("Alt+KeyW"), "{text}");
        let changed = chords(&app);

        let fresh = keys_app(&dir, Setup::Saved);
        assert_eq!(chords(&fresh), changed);
        assert_eq!(
            chords(&fresh),
            [("global".to_string(), "Alt+KeyW".to_string())]
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_run_without_changes_writes_nothing_and_one_change_writes_once() {
        let dir = settings_dir("no_change");
        let mut app = keys_app(&dir, Setup::Saved);
        frames(&mut app, 30);
        exit(&mut app);
        assert_eq!(read_settings(&dir), None);

        let mut app = keys_app(&dir, Setup::Saved);
        frames(&mut app, 5);
        keymap(&mut app).remove(Open::ID, &OperationArgs::new());
        frames(&mut app, 5);
        assert_eq!(read_settings(&dir), None);
        frames(&mut app, 10);
        assert!(read_settings(&dir).is_some());
        fs::remove_file(dir.join("settings.toml")).unwrap();
        frames(&mut app, 30);
        assert_eq!(read_settings(&dir), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    const UNREADABLE: &str = "[[keybindings.replaced]]\noperation = \"test.open\"\ncontext = \"global\"\nargs = []\ndefault = \"Ctrl+O\"\nchord = \"Ctrl+Nope\"\n";
    const UNBOUND: &str = "[[keybindings.removed]]\noperation = \"later.operation\"\ncontext = \"global\"\nargs = []\nchord = \"F3\"\n";
    const WITH_UNKNOWN_KEY: &str = "[[keybindings.replaced]]\nunknown = \"test.open\"\ncontext = \"global\"\nargs = []\ndefault = \"Ctrl+O\"\nchord = \"Alt+KeyW\"\n\n[[keybindings.removed]]\noperation = \"test.open\"\ncontext = \"panel\"\nargs = []\nchord = \"F2\"\n";

    #[test]
    fn saved_changes_that_cannot_be_used_are_written_back_untouched() {
        let dir = settings_dir("kept");
        write_settings(&dir, &alloc::format!("{UNREADABLE}{UNBOUND}"));
        let defaults = {
            let app = keys_app(&dir, Setup::NoSettings);
            chords(&app)
        };
        let mut app = keys_app(&dir, Setup::Saved);
        assert_eq!(chords(&app), defaults);
        frames(&mut app, 3);
        exit(&mut app);
        assert_eq!(
            read_settings(&dir).unwrap(),
            alloc::format!("{UNREADABLE}{UNBOUND}")
        );

        let mut app = keys_app(&dir, Setup::Saved);
        keymap(&mut app).remove(
            Open::ID,
            &OperationArgs::new()
                .with("path", String::from("a.txt"))
                .with("lines", 3_i64),
        );
        app.update();
        exit(&mut app);
        let saved = app.world().resource::<SavedKeyBindings>();
        let replaced: Vec<&str> = saved.replaced.iter().map(|r| r.chord.as_str()).collect();
        let removed: Vec<&str> = saved.removed.iter().map(|r| r.operation.as_str()).collect();
        assert_eq!(replaced, ["Ctrl+Nope"]);
        assert_eq!(removed, [Open::ID, "later.operation"]);
        let text = read_settings(&dir).unwrap();
        assert!(
            text.contains("Ctrl+Nope") && text.contains("later.operation"),
            "{text}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_entry_with_an_unknown_key_is_ignored_and_the_other_list_still_loads() {
        let dir = settings_dir("unknown_key");
        write_settings(&dir, WITH_UNKNOWN_KEY);
        let app = keys_app(&dir, Setup::Saved);
        let chords = chords(&app);
        assert!(!chords.contains(&("global".to_string(), "Alt+KeyW".to_string())));
        assert!(!chords.contains(&("panel".to_string(), "F2".to_string())));
        assert_eq!(app.world().resource::<SavedKeyBindings>().removed.len(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_saved_change_applies_when_its_default_binding_appears() {
        let dir = settings_dir("later");
        write_settings(&dir, UNBOUND);
        let mut app = keys_app(&dir, Setup::Saved);
        app.add_key_binding(KeyBinding::new(
            KeyChord::code(KeyCode::F3),
            "later.operation",
        ));
        frames(&mut app, 3);
        assert_eq!(
            app.world()
                .resource::<OperationKeymap>()
                .chord_for("later.operation", &OperationArgs::new()),
            None
        );
        exit(&mut app);
        assert_eq!(read_settings(&dir).unwrap(), UNBOUND);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn nothing_is_saved_without_the_key_binding_settings_plugin() {
        let dir = settings_dir("not_opted_in");
        let mut app = keys_app(&dir, Setup::SettingsOnly);
        keymap(&mut app).remove(Open::ID, &OperationArgs::new());
        app.update();
        exit(&mut app);
        assert!(!app.world().contains_resource::<SavedKeyBindings>());
        assert_eq!(read_settings(&dir), None);
    }
}
