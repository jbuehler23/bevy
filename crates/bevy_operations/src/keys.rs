//! Key chords bound to operations with the [`OperationKeymap`].

use alloc::{borrow::Cow, string::String, vec::Vec};
use core::{fmt, str::FromStr};

use bevy_app::{App, PreUpdate};
use bevy_ecs::message::MessageReader;
#[cfg(feature = "ui")]
use bevy_ecs::{observer::On, query::With, system::Query};
use bevy_ecs::{
    resource::Resource,
    schedule::{IntoScheduleConfigs, SystemSet},
    system::{Commands, Res, ResMut},
    world::World,
};
use bevy_input::{
    keyboard::{Key, KeyCode, KeyboardInput, NativeKeyCode},
    ButtonInput, ButtonState, InputSystems,
};
use bevy_reflect::{
    enums::{DynamicEnum, DynamicVariant, VariantInfo},
    FromReflect, TypeInfo, Typed,
};
use log::debug;
use thiserror::Error;

use crate::{
    args::OperationArgs,
    operation::Operation,
    run::{run_queued, OperationError, OperationsWorldExt},
};

/// The modifier keys of a [`KeyChord`]. A left and a right key count as the same modifier.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct KeyModifiers {
    /// Either Control key.
    pub ctrl: bool,
    /// Either Shift key.
    pub shift: bool,
    /// Either Alt key, which is Option on macOS.
    pub alt: bool,
    /// Either Super key, which is Command on macOS and the Windows key on Windows.
    pub super_key: bool,
}

impl KeyModifiers {
    /// No modifier keys.
    pub const NONE: Self = Self {
        ctrl: false,
        shift: false,
        alt: false,
        super_key: false,
    };

    /// The modifier keys held in `keys`.
    pub fn held(keys: &ButtonInput<KeyCode>) -> Self {
        Self {
            ctrl: keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]),
            shift: keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]),
            alt: keys.any_pressed([KeyCode::AltLeft, KeyCode::AltRight]),
            super_key: keys.any_pressed([KeyCode::SuperLeft, KeyCode::SuperRight]),
        }
    }
}

/// The key of a [`KeyChord`]: the character a key produces in the current keyboard layout, or a
/// physical key.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ChordKey {
    /// The key that produces this character in the current layout, compared without case against
    /// [`KeyboardInput::logical_key`]. Letters, digits and punctuation use this form.
    Character(char),
    /// The physical key, compared against [`KeyboardInput::key_code`]. Function keys, arrows,
    /// Escape, Enter, Space and the other keys that produce no character use this form.
    Code(KeyCode),
}

/// A key pressed while an exact set of modifier keys is held, such as `Ctrl+Shift+P`.
///
/// A [`ChordKey::Character`] follows the keyboard layout: `Ctrl+Q` fires for the key that
/// produces `q`, wherever it is. A character without case, such as `+` or `1`, already reflects
/// whether Shift was held, so Shift is not compared for it. A [`ChordKey::Code`] is the physical
/// key, and all four modifiers are compared.
///
/// It parses from and formats to the readable form, and parsing what it formats gives the same
/// chord back. A single character is a character key, `Plus` names `+`, `SpaceChar` names the
/// space character, and `U` followed by a hexadecimal code point, such as `U0041`, names any other
/// character, which formats that way when its plain form would not parse back to it. The names
/// `F1` to `F24`, `Up`, `Down`, `Left`, `Right`, `Enter`, `Escape`, `Tab`, `Space`, `Backspace`,
/// `Delete`, `Insert`, `Home`, `End`, `PageUp`, `PageDown`, and every [`KeyCode`] variant name,
/// such as `KeyW` or `Backquote`, are physical keys. A key the platform does not identify formats
/// and parses as `Unidentified(Xkb(42))`, with its native code.
///
/// ```
/// # use bevy_operations::keys::KeyChord;
/// # use bevy_input::keyboard::KeyCode;
/// let chord: KeyChord = "ctrl+shift+p".parse().unwrap();
/// assert_eq!(chord, KeyChord::character('p').with_ctrl().with_shift());
/// assert_eq!(chord.to_string(), "Ctrl+Shift+P");
/// assert_eq!("F10".parse(), Ok(KeyChord::code(KeyCode::F10)));
/// ```
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct KeyChord {
    /// The key whose press fires the chord.
    pub key: ChordKey,
    /// The modifier keys that must be held, and no others.
    pub modifiers: KeyModifiers,
}

impl KeyChord {
    /// The chord of `key` with no modifier keys.
    pub const fn new(key: ChordKey) -> Self {
        Self {
            key,
            modifiers: KeyModifiers::NONE,
        }
    }

    /// The chord of the key that produces `character`, with no modifier keys.
    pub const fn character(character: char) -> Self {
        Self::new(ChordKey::Character(character.to_ascii_lowercase()))
    }

    /// The chord of the physical key `code`, with no modifier keys.
    pub const fn code(code: KeyCode) -> Self {
        Self::new(ChordKey::Code(code))
    }

    /// Adds Ctrl to the chord.
    pub const fn with_ctrl(mut self) -> Self {
        self.modifiers.ctrl = true;
        self
    }

    /// Adds Shift to the chord.
    pub const fn with_shift(mut self) -> Self {
        self.modifiers.shift = true;
        self
    }

    /// Adds Alt to the chord.
    pub const fn with_alt(mut self) -> Self {
        self.modifiers.alt = true;
        self
    }

    /// Adds Super to the chord.
    pub const fn with_super(mut self) -> Self {
        self.modifiers.super_key = true;
        self
    }

    /// Whether a focused text input uses the chord. It has no Ctrl, Alt or Super, and its key
    /// enters or edits text or moves the caret. Or it is one of the chords for selecting all,
    /// copying, cutting, pasting, undo and redo, or for moving and deleting by words, with Ctrl or
    /// Super.
    pub fn edits_text(&self) -> bool {
        match self.key {
            ChordKey::Character(character) => edits_text(None, Some(character), self.modifiers),
            ChordKey::Code(code) => edits_text(Some(code), None, self.modifiers),
        }
    }

    fn matches(&self, code: KeyCode, character: Option<char>, modifiers: KeyModifiers) -> bool {
        match self.key {
            ChordKey::Code(key) => key == code && self.modifiers == modifiers,
            ChordKey::Character(key) => {
                let mut wanted = self.modifiers;
                let mut held = modifiers;
                if !has_case(key) {
                    wanted.shift = false;
                    held.shift = false;
                }
                character == Some(fold(key)) && wanted == held
            }
        }
    }
}

fn edits_text(code: Option<KeyCode>, character: Option<char>, modifiers: KeyModifiers) -> bool {
    let is_in = |keys: &[KeyCode]| code.is_some_and(|code| keys.contains(&code));
    if !modifiers.has_command() {
        return character.is_some() || is_in(&TEXT_KEYS);
    }
    if modifiers.alt || modifiers.ctrl == modifiers.super_key {
        return false;
    }
    is_in(&TEXT_COMMAND_KEYS)
        || match character {
            Some('z') => true,
            Some('a' | 'c' | 'v' | 'x' | 'y') => !modifiers.shift,
            _ => false,
        }
}

impl KeyModifiers {
    const fn has_command(&self) -> bool {
        self.ctrl || self.alt || self.super_key
    }
}

fn fold(character: char) -> char {
    character.to_lowercase().next().unwrap_or(character)
}

fn has_case(character: char) -> bool {
    character.to_lowercase().ne(character.to_uppercase())
}

fn pressed_character(key: &Key) -> Option<char> {
    let Key::Character(text) = key else {
        return None;
    };
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(character), None) => Some(fold(character)),
        _ => None,
    }
}

const MODIFIER_KEYS: [KeyCode; 8] = [
    KeyCode::ControlLeft,
    KeyCode::ControlRight,
    KeyCode::ShiftLeft,
    KeyCode::ShiftRight,
    KeyCode::AltLeft,
    KeyCode::AltRight,
    KeyCode::SuperLeft,
    KeyCode::SuperRight,
];

const TEXT_KEYS: [KeyCode; 15] = [
    KeyCode::Space,
    KeyCode::Backspace,
    KeyCode::Delete,
    KeyCode::Enter,
    KeyCode::NumpadEnter,
    KeyCode::Tab,
    KeyCode::ArrowUp,
    KeyCode::ArrowDown,
    KeyCode::ArrowLeft,
    KeyCode::ArrowRight,
    KeyCode::Home,
    KeyCode::End,
    KeyCode::PageUp,
    KeyCode::PageDown,
    KeyCode::Escape,
];

/// The keys that edit text or move the caret together with Ctrl or Super.
const TEXT_COMMAND_KEYS: [KeyCode; 8] = [
    KeyCode::Backspace,
    KeyCode::Delete,
    KeyCode::ArrowUp,
    KeyCode::ArrowDown,
    KeyCode::ArrowLeft,
    KeyCode::ArrowRight,
    KeyCode::Home,
    KeyCode::End,
];

const CODE_NAMES: &[(KeyCode, &str)] = &[
    (KeyCode::F1, "F1"),
    (KeyCode::F2, "F2"),
    (KeyCode::F3, "F3"),
    (KeyCode::F4, "F4"),
    (KeyCode::F5, "F5"),
    (KeyCode::F6, "F6"),
    (KeyCode::F7, "F7"),
    (KeyCode::F8, "F8"),
    (KeyCode::F9, "F9"),
    (KeyCode::F10, "F10"),
    (KeyCode::F11, "F11"),
    (KeyCode::F12, "F12"),
    (KeyCode::F13, "F13"),
    (KeyCode::F14, "F14"),
    (KeyCode::F15, "F15"),
    (KeyCode::F16, "F16"),
    (KeyCode::F17, "F17"),
    (KeyCode::F18, "F18"),
    (KeyCode::F19, "F19"),
    (KeyCode::F20, "F20"),
    (KeyCode::F21, "F21"),
    (KeyCode::F22, "F22"),
    (KeyCode::F23, "F23"),
    (KeyCode::F24, "F24"),
    (KeyCode::ArrowUp, "Up"),
    (KeyCode::ArrowDown, "Down"),
    (KeyCode::ArrowLeft, "Left"),
    (KeyCode::ArrowRight, "Right"),
    (KeyCode::Enter, "Enter"),
    (KeyCode::Escape, "Escape"),
    (KeyCode::Tab, "Tab"),
    (KeyCode::Space, "Space"),
    (KeyCode::Backspace, "Backspace"),
    (KeyCode::Delete, "Delete"),
    (KeyCode::Insert, "Insert"),
    (KeyCode::Home, "Home"),
    (KeyCode::End, "End"),
    (KeyCode::PageUp, "PageUp"),
    (KeyCode::PageDown, "PageDown"),
    (KeyCode::Numpad0, "Numpad0"),
    (KeyCode::Numpad1, "Numpad1"),
    (KeyCode::Numpad2, "Numpad2"),
    (KeyCode::Numpad3, "Numpad3"),
    (KeyCode::Numpad4, "Numpad4"),
    (KeyCode::Numpad5, "Numpad5"),
    (KeyCode::Numpad6, "Numpad6"),
    (KeyCode::Numpad7, "Numpad7"),
    (KeyCode::Numpad8, "Numpad8"),
    (KeyCode::Numpad9, "Numpad9"),
    (KeyCode::NumpadAdd, "NumpadAdd"),
    (KeyCode::NumpadSubtract, "NumpadSubtract"),
    (KeyCode::NumpadMultiply, "NumpadMultiply"),
    (KeyCode::NumpadDivide, "NumpadDivide"),
    (KeyCode::NumpadDecimal, "NumpadDecimal"),
    (KeyCode::NumpadEnter, "NumpadEnter"),
];

const CHARACTER_NAMES: &[(char, &str)] = &[('+', "Plus"), (' ', "SpaceChar")];

/// The physical key named by a [`KeyCode`] variant name, without case, or by
/// `Unidentified(..)` with a native code in the form [`KeyCode`]'s `Debug` writes it.
fn code_by_variant_name(name: &str) -> Option<KeyCode> {
    let lower = name.to_ascii_lowercase();
    if let Some(native) = lower
        .strip_prefix("unidentified(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return native_code(native).map(KeyCode::Unidentified);
    }
    let TypeInfo::Enum(info) = KeyCode::type_info() else {
        return None;
    };
    let variant = info.iter().find(|variant| {
        matches!(variant, VariantInfo::Unit(_)) && variant.name().eq_ignore_ascii_case(name)
    })?;
    KeyCode::from_reflect(&DynamicEnum::new(variant.name(), DynamicVariant::Unit))
}

fn native_code(lower: &str) -> Option<NativeKeyCode> {
    if lower == "unidentified" {
        return Some(NativeKeyCode::Unidentified);
    }
    let (kind, number) = lower.split_once('(')?;
    let number = number.strip_suffix(')')?;
    match kind {
        "android" => number.parse().ok().map(NativeKeyCode::Android),
        "macos" => number.parse().ok().map(NativeKeyCode::MacOS),
        "windows" => number.parse().ok().map(NativeKeyCode::Windows),
        "xkb" => number.parse().ok().map(NativeKeyCode::Xkb),
        _ => None,
    }
}

/// The character named by `U` and a hexadecimal code point.
fn character_by_code_point(name: &str) -> Option<char> {
    let digits = name.strip_prefix(['U', 'u'])?;
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    char::from_u32(u32::from_str_radix(digits, 16).ok()?)
}

/// The single character that formats `character` and parses back to it, if there is one.
fn plain_form(character: char) -> Option<char> {
    let mut upper = character.to_uppercase();
    let upper = match (upper.next(), upper.next()) {
        (Some(upper), None) => Some(upper),
        _ => None,
    };
    [upper, Some(character)]
        .into_iter()
        .flatten()
        .find(|&shown| {
            !shown.is_whitespace()
                && !shown.is_control()
                && shown != '+'
                && fold(shown) == character
        })
}

/// Why a [`KeyChord`] did not parse.
#[derive(Error, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeyChordParseError {
    /// The text names no key after its modifiers.
    #[error("the chord names no key")]
    MissingKey,
    /// A part before the key is not a modifier name.
    #[error("`{0}` is not a modifier key")]
    UnknownModifier(String),
    /// A modifier is named twice.
    #[error("the modifier `{0}` is named twice")]
    DuplicateModifier(String),
    /// The last part is not a key name.
    #[error("`{0}` is not a key name")]
    UnknownKey(String),
}

impl FromStr for KeyChord {
    type Err = KeyChordParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
        let key = parts.pop().filter(|key| !key.is_empty());
        let Some(key) = key else {
            return Err(KeyChordParseError::MissingKey);
        };
        let mut modifiers = KeyModifiers::NONE;
        for part in parts {
            let flag = match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => &mut modifiers.ctrl,
                "shift" => &mut modifiers.shift,
                "alt" | "option" => &mut modifiers.alt,
                "super" | "cmd" | "command" | "meta" | "win" => &mut modifiers.super_key,
                _ => return Err(KeyChordParseError::UnknownModifier(part.into())),
            };
            if *flag {
                return Err(KeyChordParseError::DuplicateModifier(part.into()));
            }
            *flag = true;
        }
        let mut chars = key.chars();
        let key = match (chars.next(), chars.next()) {
            (Some(character), None) => Some(ChordKey::Character(fold(character))),
            _ => CODE_NAMES
                .iter()
                .find(|(_, name)| name.eq_ignore_ascii_case(key))
                .map(|(code, _)| ChordKey::Code(*code))
                .or_else(|| code_by_variant_name(key).map(ChordKey::Code))
                .or_else(|| {
                    CHARACTER_NAMES
                        .iter()
                        .find(|(_, name)| name.eq_ignore_ascii_case(key))
                        .map(|(character, _)| ChordKey::Character(*character))
                })
                .or_else(|| character_by_code_point(key).map(ChordKey::Character)),
        }
        .ok_or_else(|| KeyChordParseError::UnknownKey(key.into()))?;
        Ok(Self { key, modifiers })
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let KeyModifiers {
            ctrl,
            shift,
            alt,
            super_key,
        } = self.modifiers;
        for (held, name) in [
            (ctrl, "Ctrl+"),
            (shift, "Shift+"),
            (alt, "Alt+"),
            (super_key, "Super+"),
        ] {
            if held {
                f.write_str(name)?;
            }
        }
        match self.key {
            ChordKey::Code(code) => match CODE_NAMES.iter().find(|(known, _)| *known == code) {
                Some((_, name)) => f.write_str(name),
                None => write!(f, "{code:?}"),
            },
            ChordKey::Character(character) => {
                if let Some((_, name)) = CHARACTER_NAMES.iter().find(|(c, _)| *c == character) {
                    return f.write_str(name);
                }
                match plain_form(character) {
                    Some(shown) => write!(f, "{shown}"),
                    None => write!(f, "U{:04X}", u32::from(character)),
                }
            }
        }
    }
}

/// One binding of an [`OperationKeymap`]: a chord that runs an operation with fixed arguments while
/// its context is active.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyBinding {
    /// The chord that runs the operation.
    pub chord: KeyChord,
    /// The id of the operation.
    pub operation: Cow<'static, str>,
    /// The arguments to run it with.
    pub args: OperationArgs,
    /// The context the binding belongs to, see [`ActiveOperationContexts`].
    pub context: Cow<'static, str>,
}

impl KeyBinding {
    /// Binds `chord` to the operation registered under `operation`, with no arguments, in the
    /// [`GLOBAL`](ActiveOperationContexts::GLOBAL) context.
    pub fn new(chord: KeyChord, operation: impl Into<Cow<'static, str>>) -> Self {
        Self {
            chord,
            operation: operation.into(),
            args: OperationArgs::new(),
            context: Cow::Borrowed(ActiveOperationContexts::GLOBAL),
        }
    }

    /// Binds `chord` to `A`, with no arguments, in the global context.
    pub fn of<A: Operation>(chord: KeyChord) -> Self {
        Self::new(chord, A::ID)
    }

    /// Sets the arguments the operation runs with.
    pub fn with_args(mut self, args: OperationArgs) -> Self {
        self.args = args;
        self
    }

    /// Puts the binding in `context`.
    pub fn in_context(mut self, context: impl Into<Cow<'static, str>>) -> Self {
        self.context = context.into();
        self
    }

    fn runs(&self, operation: &str, args: &OperationArgs) -> bool {
        self.operation == operation && self.args == *args
    }

    fn same_target(&self, other: &KeyBinding) -> bool {
        self.runs(&other.operation, &other.args) && self.context == other.context
    }
}

/// A default binding of an [`OperationKeymap`] that is bound to another chord or removed, from
/// [`OperationKeymap::overrides`].
#[derive(Clone, Debug, PartialEq)]
pub struct KeyBindingOverride {
    /// The default binding.
    pub default: KeyBinding,
    /// The chord its operation is bound to instead, or `None` when the binding was removed.
    pub chord: Option<KeyChord>,
}

/// The key bindings that run operations, in registration order.
///
/// Presses are read from [`KeyboardInput`] messages, without repeats, and the modifier keys from
/// [`ButtonInput<KeyCode>`]. For each press, the bindings whose chord matches and whose context is
/// active are tried from the last registered to the first, and the first whose operation is available
/// with its arguments runs. The press is then taken from [`ButtonInput<KeyCode>`], so systems from
/// `Update` on do not see it. While [`TextInputFocus`] is set, presses that a text input uses, see
/// [`KeyChord::edits_text`], do not fire. With the `ui` feature, neither do presses that the focused
/// widget uses, which stops their [`FocusedInput`](bevy_input_focus::FocusedInput) before the window.
///
/// Bindings added with [`add_default`](Self::add_default) are the defaults that
/// [`reset`](Self::reset) restores.
#[derive(Resource, Clone, Debug, Default)]
pub struct OperationKeymap {
    bindings: Vec<KeyBinding>,
    defaults: Vec<KeyBinding>,
}

impl OperationKeymap {
    /// Adds `binding` as the last binding, and as a default binding.
    pub fn add_default(&mut self, binding: KeyBinding) -> &mut Self {
        self.defaults.push(binding.clone());
        self.bindings.push(binding);
        self
    }

    /// Adds `binding` as the last binding. [`reset`](Self::reset) removes it.
    pub fn insert(&mut self, binding: KeyBinding) -> &mut Self {
        self.bindings.push(binding);
        self
    }

    /// Binds every binding of `operation` with `args` to `chord` instead. Returns whether there was
    /// one.
    pub fn replace(&mut self, operation: &str, args: &OperationArgs, chord: KeyChord) -> bool {
        let mut found = false;
        for binding in self.bindings.iter_mut().filter(|b| b.runs(operation, args)) {
            binding.chord = chord;
            found = true;
        }
        found
    }

    /// Removes every binding of `operation` with `args`. Returns whether there was one.
    pub fn remove(&mut self, operation: &str, args: &OperationArgs) -> bool {
        let before = self.bindings.len();
        self.bindings
            .retain(|binding| !binding.runs(operation, args));
        self.bindings.len() != before
    }

    /// Restores the default bindings.
    pub fn reset(&mut self) {
        self.bindings.clone_from(&self.defaults);
    }

    /// Changes the chord of the default bindings of `operation` with `args`, and of the current
    /// bindings that still use their old chord. Returns whether anything changed.
    pub fn set_default_chord(
        &mut self,
        operation: &str,
        args: &OperationArgs,
        chord: KeyChord,
    ) -> bool {
        let mut changed = false;
        for default in self.defaults.iter_mut().filter(|b| b.runs(operation, args)) {
            let old = default.chord;
            if old == chord {
                continue;
            }
            default.chord = chord;
            changed = true;
            for binding in self.bindings.iter_mut().filter(|b| {
                b.runs(operation, args) && b.chord == old && b.context == default.context
            }) {
                binding.chord = chord;
            }
        }
        changed
    }

    /// The bindings, in registration order.
    pub fn iter(&self) -> impl Iterator<Item = &KeyBinding> {
        self.bindings.iter()
    }

    /// The default bindings, in registration order.
    pub fn defaults(&self) -> impl Iterator<Item = &KeyBinding> {
        self.defaults.iter()
    }

    /// The default bindings that are no longer bound as added: each with the chord a binding of
    /// the same operation, arguments and context uses instead, or with `None` when there is none.
    /// Bindings added with [`insert`](Self::insert) that take no default's place are left out.
    pub fn overrides(&self) -> Vec<KeyBindingOverride> {
        let mut used = alloc::vec![false; self.bindings.len()];
        let mut changed = Vec::new();
        for default in &self.defaults {
            match (0..self.bindings.len()).find(|&i| !used[i] && self.bindings[i] == *default) {
                Some(index) => used[index] = true,
                None => changed.push(default),
            }
        }
        changed
            .into_iter()
            .map(|default| {
                let replacement = (0..self.bindings.len())
                    .find(|&i| !used[i] && self.bindings[i].same_target(default));
                if let Some(index) = replacement {
                    used[index] = true;
                }
                KeyBindingOverride {
                    default: default.clone(),
                    chord: replacement.map(|index| self.bindings[index].chord),
                }
            })
            .collect()
    }

    /// Rebinds or removes the binding equal to `change.default`. Returns whether there was one.
    pub fn apply_override(&mut self, change: &KeyBindingOverride) -> bool {
        let Some(index) = self.bindings.iter().position(|b| *b == change.default) else {
            return false;
        };
        match change.chord {
            Some(chord) => self.bindings[index].chord = chord,
            None => {
                self.bindings.remove(index);
            }
        }
        true
    }

    /// The chord that runs `operation` with `args`, for display. When several bindings do, it is
    /// the chord of the last registered one.
    pub fn chord_for(&self, operation: &str, args: &OperationArgs) -> Option<KeyChord> {
        self.bindings
            .iter()
            .rev()
            .find(|binding| binding.runs(operation, args))
            .map(|binding| binding.chord)
    }
}

/// The contexts whose key bindings can fire.
///
/// [`GLOBAL`](Self::GLOBAL) is always active. Other crates activate and deactivate contexts of
/// their own, such as one that is active while a tool is shown.
#[derive(Resource, Clone, Debug, Default)]
pub struct ActiveOperationContexts {
    active: Vec<Cow<'static, str>>,
}

impl ActiveOperationContexts {
    /// The context of bindings that fire everywhere.
    pub const GLOBAL: &'static str = "global";

    /// Whether the bindings of `context` can fire.
    pub fn is_active(&self, context: &str) -> bool {
        context == Self::GLOBAL || self.active.iter().any(|active| active == context)
    }

    /// Activates or deactivates `context`. The global context stays active.
    pub fn set(&mut self, context: impl Into<Cow<'static, str>>, active: bool) {
        let context = context.into();
        let position = self.active.iter().position(|c| *c == context);
        match (active, position) {
            (true, None) => self.active.push(context),
            (false, Some(position)) => {
                self.active.remove(position);
            }
            _ => {}
        }
    }

    /// The contexts activated with [`set`](Self::set), without the global one.
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.active.iter().map(AsRef::as_ref)
    }
}

/// Whether a text input has keyboard focus. While it does, presses that a text input uses, see
/// [`KeyChord::edits_text`], do not fire.
///
/// With the `ui` feature it follows the focused `TextInput` widget. Without it, the app sets it.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextInputFocus(pub bool);

/// The system set in [`PreUpdate`], after [`InputSystems`], that runs the operations of pressed
/// chords. Systems that change [`TextInputFocus`] for this frame run before it.
///
/// With the `ui` feature, whether an operation is available is checked before the focused widget gets
/// the key, and the operation runs after that. A widget that the operation focuses does not get the key.
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub struct OperationKeymapSystems;

/// The system set in [`PreUpdate`], before [`OperationKeymapSystems`], for systems that activate and
/// deactivate their own contexts in [`ActiveOperationContexts`].
///
/// The systems in it run in any order relative to each other, so each changes only the contexts
/// it owns.
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub struct OperationContextSystems;

/// Binds key chords to operations on an [`App`]. The bindings are defaults of the
/// [`OperationKeymap`].
pub trait OperationKeymapAppExt {
    /// Binds `chord` to `A`, with no arguments, in the global context.
    fn bind_operation<A: Operation>(&mut self, chord: KeyChord) -> &mut Self;

    /// Binds `chord` to the operation registered under `id`, with `args`, in the global context.
    fn bind_operation_by_id(
        &mut self,
        id: impl Into<Cow<'static, str>>,
        args: OperationArgs,
        chord: KeyChord,
    ) -> &mut Self;

    /// Adds `binding`, which also sets its context.
    fn add_key_binding(&mut self, binding: KeyBinding) -> &mut Self;
}

impl OperationKeymapAppExt for App {
    fn bind_operation<A: Operation>(&mut self, chord: KeyChord) -> &mut Self {
        self.add_key_binding(KeyBinding::of::<A>(chord))
    }

    fn bind_operation_by_id(
        &mut self,
        id: impl Into<Cow<'static, str>>,
        args: OperationArgs,
        chord: KeyChord,
    ) -> &mut Self {
        self.add_key_binding(KeyBinding::new(chord, id).with_args(args))
    }

    fn add_key_binding(&mut self, binding: KeyBinding) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<OperationKeymap>()
            .add_default(binding);
        self
    }
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<OperationKeymap>()
        .init_resource::<ActiveOperationContexts>()
        .init_resource::<TextInputFocus>()
        .init_resource::<PressedChords>()
        .add_message::<KeyboardInput>()
        .configure_sets(
            PreUpdate,
            (
                OperationContextSystems.ambiguous_with(OperationContextSystems),
                OperationKeymapSystems.after(InputSystems),
                OperationContextSystems.before(OperationKeymapSystems),
            ),
        )
        .add_systems(
            PreUpdate,
            (
                find_pressed_chords.in_set(FindPressedChords),
                run_pressed_chords.in_set(RunPressedChords),
            ),
        )
        .configure_sets(
            PreUpdate,
            (FindPressedChords, RunPressedChords)
                .chain()
                .in_set(OperationKeymapSystems),
        );
}

#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
struct FindPressedChords;

#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
struct RunPressedChords;

/// The chords that were pressed in this frame and have not run yet.
#[derive(Resource, Default)]
struct PressedChords {
    chords: Vec<PressedChord>,
    /// Whether one of them ran an operation already, which can make others available.
    has_run: bool,
}

struct PressedChord {
    key: KeyCode,
    bindings: Vec<PressedBinding>,
    /// Whether the focused widget did something else with the press.
    is_used: bool,
}

struct PressedBinding {
    operation: Cow<'static, str>,
    args: OperationArgs,
    was_available: bool,
}

fn find_pressed_chords(
    mut presses: MessageReader<KeyboardInput>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    keymap: Res<OperationKeymap>,
    contexts: Res<ActiveOperationContexts>,
    text_focus: Res<TextInputFocus>,
    mut commands: Commands,
) {
    let modifiers = keys
        .as_deref()
        .map_or(KeyModifiers::NONE, KeyModifiers::held);
    for press in presses.read() {
        if press.state != ButtonState::Pressed
            || press.repeat
            || MODIFIER_KEYS.contains(&press.key_code)
        {
            continue;
        }
        let character = pressed_character(&press.logical_key);
        if text_focus.0 && edits_text(Some(press.key_code), character, modifiers) {
            continue;
        }
        let bindings: Vec<PressedBinding> = keymap
            .bindings
            .iter()
            .rev()
            .filter(|binding| {
                binding.chord.matches(press.key_code, character, modifiers)
                    && contexts.is_active(&binding.context)
            })
            .map(|binding| PressedBinding {
                operation: binding.operation.clone(),
                args: binding.args.clone(),
                was_available: false,
            })
            .collect();
        if !bindings.is_empty() {
            let mut chord = PressedChord {
                key: press.key_code,
                bindings,
                is_used: false,
            };
            commands.queue(move |world: &mut World| {
                for binding in &mut chord.bindings {
                    binding.was_available = is_available(world, binding);
                }
                world.resource_mut::<PressedChords>().chords.push(chord);
            });
        }
    }
}

fn is_available(world: &mut World, binding: &PressedBinding) -> bool {
    world
        .is_operation_available_with(&binding.operation, binding.args.clone())
        .unwrap_or_else(|error| {
            debug!("skipped a key binding: {error}");
            false
        })
}

fn run_pressed_chords(mut pressed: ResMut<PressedChords>, mut commands: Commands) {
    if pressed.chords.is_empty() {
        return;
    }
    pressed.has_run = false;
    for chord in pressed.chords.drain(..) {
        commands.queue(move |world: &mut World| run_first_available(world, chord));
    }
}

fn run_first_available(world: &mut World, chord: PressedChord) -> Result<(), OperationError> {
    if chord.is_used {
        return Ok(());
    }
    let has_run = world.resource::<PressedChords>().has_run;
    for binding in chord.bindings {
        if (binding.was_available || has_run) && is_available(world, &binding) {
            world.resource_mut::<PressedChords>().has_run = true;
            if let Some(mut keys) = world.get_resource_mut::<ButtonInput<KeyCode>>() {
                keys.clear_just_pressed(chord.key);
            }
            return run_queued(world, &binding.operation, binding.args);
        }
    }
    Ok(())
}

#[cfg(feature = "ui")]
pub(crate) fn build_text_focus(app: &mut App) {
    app.configure_sets(
        PreUpdate,
        (
            FindPressedChords,
            bevy_input_focus::InputFocusSystems::Dispatch,
            RunPressedChords,
        )
            .chain(),
    )
    .add_systems(
        PreUpdate,
        follow_text_input_focus
            .after(InputSystems)
            .before(OperationKeymapSystems),
    )
    .add_observer(follow_pressed_key);
}

/// Follows a press on its way from the focused widget to the window. A widget that uses it stops it.
#[cfg(feature = "ui")]
fn follow_pressed_key(
    press: On<bevy_input_focus::FocusedInput<KeyboardInput>>,
    windows: Query<(), With<bevy_window::Window>>,
    mut pressed: ResMut<PressedChords>,
) {
    if !press.input.state.is_pressed() || press.input.repeat {
        return;
    }
    let is_used = !windows.contains(press.focused_entity);
    let chords = pressed.chords.iter_mut();
    for chord in chords.filter(|chord| chord.key == press.input.key_code) {
        chord.is_used = is_used;
    }
}

#[cfg(feature = "ui")]
fn follow_text_input_focus(
    focus: Option<Res<bevy_input_focus::InputFocus>>,
    inputs: Query<(), With<bevy_ui_widgets::TextInput>>,
    mut text_focus: ResMut<TextInputFocus>,
) {
    let focused = focus
        .and_then(|focus| focus.get())
        .is_some_and(|entity| inputs.contains(entity));
    if text_focus.0 != focused {
        text_focus.0 = focused;
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::ToString;

    use bevy_ecs::prelude::*;

    use super::*;
    use crate::prelude::*;

    #[derive(Resource, Default)]
    struct Log(Vec<String>);

    #[derive(Resource)]
    struct Allowed(bool);

    struct Say;

    impl Operation for Say {
        const ID: &'static str = "test.say";
        const LABEL: &'static str = "Say";
        const PARAMETERS: &'static [OperationParam] =
            &[OperationParam::new::<String>("word", "").optional()];

        fn system() -> OperationSystem {
            OperationSystem::new(|InRef(args): InRef<OperationArgs>, mut log: ResMut<Log>| {
                log.0.push(
                    args.get::<String>("word")
                        .map_or_else(|| "say".into(), Clone::clone),
                );
                OperationOutcome::Finished
            })
        }
    }

    struct Gated;

    impl Operation for Gated {
        const ID: &'static str = "test.gated";
        const LABEL: &'static str = "Gated";

        fn system() -> OperationSystem {
            OperationSystem::new(|_: InRef<OperationArgs>, mut log: ResMut<Log>| {
                log.0.push("gated".into());
                OperationOutcome::Finished
            })
        }

        fn run_if() -> Option<AvailabilitySystem> {
            Some(AvailabilitySystem::new(
                |_: InRef<OperationArgs>, allowed: Res<Allowed>| allowed.0,
            ))
        }
    }

    fn test_app() -> App {
        let mut app = App::new();
        app.add_plugins(OperationsPlugin)
            .init_resource::<Log>()
            .insert_resource(Allowed(true))
            .init_resource::<ButtonInput<KeyCode>>()
            .register_operation::<Say>()
            .register_operation::<Gated>();
        app
    }

    fn say(word: &str) -> OperationArgs {
        OperationArgs::new().with("word", word.to_string())
    }

    /// The logical key of `code` on a US layout.
    fn us_key(code: KeyCode) -> Key {
        let letter = CODE_LETTERS
            .iter()
            .find(|(known, _)| *known == code)
            .map(|(_, letter)| *letter);
        match letter {
            Some(letter) => Key::Character(letter.into()),
            None => match code {
                KeyCode::Escape => Key::Escape,
                KeyCode::Enter => Key::Enter,
                KeyCode::ArrowUp => Key::ArrowUp,
                _ => Key::Unidentified(bevy_input::keyboard::NativeKey::Unidentified),
            },
        }
    }

    const CODE_LETTERS: &[(KeyCode, &str)] = &[
        (KeyCode::KeyA, "a"),
        (KeyCode::KeyP, "p"),
        (KeyCode::KeyQ, "q"),
        (KeyCode::Digit1, "1"),
        (KeyCode::Equal, "="),
    ];

    fn press_key(app: &mut App, modifiers: &[KeyCode], code: KeyCode, logical_key: Key) {
        let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        for &modifier in modifiers {
            input.press(modifier);
        }
        input.press(code);
        let world = app.world_mut();
        #[cfg(feature = "ui")]
        let window = {
            use bevy_window::{PrimaryWindow, Window};

            world.register_component::<ChildOf>();
            let mut windows = world.query_filtered::<Entity, With<PrimaryWindow>>();
            let window = windows.iter(world).next();
            window.unwrap_or_else(|| world.spawn((Window::default(), PrimaryWindow)).id())
        };
        #[cfg(not(feature = "ui"))]
        let window = Entity::PLACEHOLDER;
        world.write_message(KeyboardInput {
            key_code: code,
            logical_key,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window,
            timestamp: core::time::Duration::ZERO,
        });
        app.update();
        let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        input.release_all();
        input.clear();
    }

    fn press(app: &mut App, keys: &[KeyCode]) {
        let (&key, modifiers) = keys.split_last().unwrap();
        press_key(app, modifiers, key, us_key(key));
    }

    fn log(app: &App) -> Vec<String> {
        app.world().resource::<Log>().0.clone()
    }

    const CTRL_P: KeyChord = KeyChord::character('p').with_ctrl();

    #[cfg(not(feature = "ui"))]
    fn focus_text_input(app: &mut App, focused: bool) {
        app.insert_resource(TextInputFocus(focused));
    }

    #[cfg(feature = "ui")]
    fn focus_text_input(app: &mut App, focused: bool) {
        use bevy_input_focus::{FocusCause, InputFocus};
        use bevy_ui_widgets::TextInput;

        let world = app.world_mut();
        let target = if focused {
            world.spawn(TextInput).id()
        } else {
            world.spawn_empty().id()
        };
        world
            .get_resource_or_init::<InputFocus>()
            .set(target, FocusCause::Navigated);
    }

    #[test]
    fn chords_round_trip_through_their_text() {
        let keys = CODE_NAMES
            .iter()
            .map(|(code, _)| ChordKey::Code(*code))
            .chain("aq1=-[];',./`\\+".chars().map(ChordKey::Character));
        for key in keys {
            for chord in [
                KeyChord::new(key),
                KeyChord::new(key).with_ctrl().with_shift(),
                KeyChord::new(key).with_alt().with_super(),
            ] {
                let text = chord.to_string();
                assert_eq!(text.parse::<KeyChord>(), Ok(chord), "{text}");
            }
        }
        assert_eq!(CTRL_P.with_shift().to_string(), "Ctrl+Shift+P");
        assert_eq!(
            "control + SHIFT + p".parse::<KeyChord>(),
            Ok(CTRL_P.with_shift())
        );
        assert_eq!(
            "Cmd+F12".parse(),
            Ok(KeyChord::code(KeyCode::F12).with_super())
        );
        assert_eq!(
            "Ctrl+Plus".parse(),
            Ok(KeyChord::character('+').with_ctrl())
        );
        assert_eq!(
            KeyChord::character('+').with_ctrl().to_string(),
            "Ctrl+Plus"
        );
        assert_eq!("Ctrl+-".parse(), Ok(KeyChord::character('-').with_ctrl()));
        assert_eq!("F".parse(), Ok(KeyChord::character('f')));
    }

    #[test]
    fn malformed_chords_do_not_parse() {
        assert_eq!(
            "Ctrl+".parse::<KeyChord>(),
            Err(KeyChordParseError::MissingKey)
        );
        assert_eq!(
            "Hyper+P".parse::<KeyChord>(),
            Err(KeyChordParseError::UnknownModifier("Hyper".into()))
        );
        assert_eq!(
            "Ctrl+Nope".parse::<KeyChord>(),
            Err(KeyChordParseError::UnknownKey("Nope".into()))
        );
        assert_eq!(
            "Ctrl+Control+P".parse::<KeyChord>(),
            Err(KeyChordParseError::DuplicateModifier("Control".into()))
        );
    }

    #[test]
    fn a_binding_runs_its_operation_with_its_arguments() {
        let mut app = test_app();
        app.bind_operation_by_id(Say::ID, say("hello"), CTRL_P);
        press(&mut app, &[KeyCode::ControlLeft, KeyCode::KeyP]);
        assert_eq!(log(&app), ["hello"]);
    }

    #[test]
    fn a_character_chord_follows_the_logical_key() {
        let mut app = test_app();
        app.bind_operation::<Say>(KeyChord::character('q').with_ctrl());
        press_key(
            &mut app,
            &[KeyCode::ControlLeft],
            KeyCode::KeyQ,
            Key::Character("a".into()),
        );
        assert!(log(&app).is_empty());
        press_key(
            &mut app,
            &[KeyCode::ControlLeft],
            KeyCode::KeyA,
            Key::Character("q".into()),
        );
        assert_eq!(log(&app), ["say"]);
        press_key(
            &mut app,
            &[KeyCode::ControlLeft, KeyCode::ShiftLeft],
            KeyCode::KeyA,
            Key::Character("Q".into()),
        );
        assert_eq!(log(&app), ["say"]);
    }

    #[test]
    fn a_character_without_case_ignores_shift() {
        let mut app = test_app();
        app.bind_operation::<Say>(KeyChord::character('+').with_ctrl());
        press_key(
            &mut app,
            &[KeyCode::ControlLeft, KeyCode::ShiftLeft],
            KeyCode::Equal,
            Key::Character("+".into()),
        );
        press_key(
            &mut app,
            &[KeyCode::ControlLeft],
            KeyCode::NumpadAdd,
            Key::Character("+".into()),
        );
        press(&mut app, &[KeyCode::ControlLeft, KeyCode::Equal]);
        assert_eq!(log(&app), ["say", "say"]);
    }

    #[test]
    fn a_code_chord_follows_the_physical_key() {
        let mut app = test_app();
        app.bind_operation::<Say>(KeyChord::code(KeyCode::KeyQ));
        press_key(&mut app, &[], KeyCode::KeyQ, Key::Character("a".into()));
        assert_eq!(log(&app), ["say"]);
    }

    #[test]
    fn a_chord_fires_only_when_the_held_modifiers_match() {
        let mut app = test_app();
        app.bind_operation::<Say>(CTRL_P);
        press(&mut app, &[KeyCode::KeyP]);
        press(
            &mut app,
            &[KeyCode::ControlLeft, KeyCode::ShiftLeft, KeyCode::KeyP],
        );
        press(
            &mut app,
            &[KeyCode::ControlLeft, KeyCode::AltLeft, KeyCode::KeyP],
        );
        assert!(log(&app).is_empty());
        press(&mut app, &[KeyCode::ControlLeft, KeyCode::KeyP]);
        assert_eq!(log(&app), ["say"]);
    }

    #[test]
    fn left_and_right_modifiers_are_the_same() {
        let mut app = test_app();
        app.bind_operation::<Say>(CTRL_P.with_shift());
        press(
            &mut app,
            &[KeyCode::ControlRight, KeyCode::ShiftLeft, KeyCode::KeyP],
        );
        press(
            &mut app,
            &[KeyCode::ControlLeft, KeyCode::ShiftRight, KeyCode::KeyP],
        );
        assert_eq!(log(&app), ["say", "say"]);
    }

    #[test]
    fn repeats_of_a_held_key_do_not_fire() {
        let mut app = test_app();
        app.bind_operation::<Say>(KeyChord::code(KeyCode::F5));
        press(&mut app, &[KeyCode::F5]);
        for _ in 0..3 {
            app.world_mut().write_message(KeyboardInput {
                key_code: KeyCode::F5,
                logical_key: us_key(KeyCode::F5),
                state: ButtonState::Pressed,
                text: None,
                repeat: true,
                window: Entity::PLACEHOLDER,
                timestamp: core::time::Duration::ZERO,
            });
            app.update();
        }
        assert_eq!(log(&app), ["say"]);
        press(&mut app, &[KeyCode::F5]);
        assert_eq!(log(&app), ["say", "say"]);
    }

    #[test]
    fn a_fired_chord_is_taken_from_the_key_input() {
        let mut app = test_app();
        app.bind_operation::<Say>(KeyChord::code(KeyCode::F5));
        let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        input.press(KeyCode::F5);
        input.press(KeyCode::F6);
        for key_code in [KeyCode::F5, KeyCode::F6] {
            app.world_mut().write_message(KeyboardInput {
                key_code,
                logical_key: us_key(key_code),
                state: ButtonState::Pressed,
                text: None,
                repeat: false,
                window: Entity::PLACEHOLDER,
                timestamp: core::time::Duration::ZERO,
            });
        }
        app.update();
        let input = app.world().resource::<ButtonInput<KeyCode>>();
        assert!(!input.just_pressed(KeyCode::F5));
        assert!(input.pressed(KeyCode::F5));
        assert!(input.just_pressed(KeyCode::F6));
    }

    #[test]
    fn an_unavailable_binding_lets_an_earlier_one_take_the_chord() {
        let mut app = test_app();
        app.bind_operation::<Say>(CTRL_P)
            .bind_operation::<Gated>(CTRL_P);
        press(&mut app, &[KeyCode::ControlLeft, KeyCode::KeyP]);
        app.world_mut().resource_mut::<Allowed>().0 = false;
        press(&mut app, &[KeyCode::ControlLeft, KeyCode::KeyP]);
        assert_eq!(log(&app), ["gated", "say"]);
    }

    #[test]
    fn a_binding_that_cannot_be_checked_lets_an_earlier_one_take_the_chord() {
        let mut app = test_app();
        app.bind_operation::<Say>(CTRL_P)
            .bind_operation_by_id("test.missing", OperationArgs::new(), CTRL_P)
            .bind_operation_by_id(Say::ID, OperationArgs::new().with("word", 5), CTRL_P);
        press(&mut app, &[KeyCode::ControlLeft, KeyCode::KeyP]);
        assert_eq!(log(&app), ["say"]);
    }

    #[test]
    fn an_unavailable_binding_alone_leaves_the_key_input() {
        let mut app = test_app();
        app.insert_resource(Allowed(false))
            .bind_operation::<Gated>(KeyChord::code(KeyCode::F5));
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::F5);
        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::F5,
            logical_key: us_key(KeyCode::F5),
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
            timestamp: core::time::Duration::ZERO,
        });
        app.update();
        assert!(log(&app).is_empty());
        assert!(app
            .world()
            .resource::<ButtonInput<KeyCode>>()
            .just_pressed(KeyCode::F5));
    }

    #[test]
    fn the_last_registered_binding_wins() {
        let mut app = test_app();
        app.bind_operation_by_id(Say::ID, say("first"), CTRL_P)
            .add_key_binding(
                KeyBinding::of::<Say>(CTRL_P)
                    .with_args(say("second"))
                    .in_context("tool"),
            );
        app.world_mut()
            .resource_mut::<ActiveOperationContexts>()
            .set("tool", true);
        press(&mut app, &[KeyCode::ControlLeft, KeyCode::KeyP]);
        assert_eq!(log(&app), ["second"]);
    }

    #[test]
    fn a_binding_of_an_inactive_context_does_not_fire() {
        let mut app = test_app();
        app.add_key_binding(KeyBinding::of::<Say>(CTRL_P).in_context("tool"));
        press(&mut app, &[KeyCode::ControlLeft, KeyCode::KeyP]);
        assert!(log(&app).is_empty());

        app.world_mut()
            .resource_mut::<ActiveOperationContexts>()
            .set("tool", true);
        press(&mut app, &[KeyCode::ControlLeft, KeyCode::KeyP]);
        assert_eq!(log(&app), ["say"]);

        let mut contexts = app.world_mut().resource_mut::<ActiveOperationContexts>();
        contexts.set("tool", false);
        contexts.set(ActiveOperationContexts::GLOBAL, false);
        assert!(contexts.is_active(ActiveOperationContexts::GLOBAL));
        press(&mut app, &[KeyCode::ControlLeft, KeyCode::KeyP]);
        assert_eq!(log(&app), ["say"]);
    }

    #[test]
    fn bindings_can_be_replaced_removed_and_reset() {
        let mut app = test_app();
        app.bind_operation::<Say>(CTRL_P);
        let f5 = KeyChord::code(KeyCode::F5);
        let mut keymap = app.world_mut().resource_mut::<OperationKeymap>();
        assert!(keymap.replace(Say::ID, &OperationArgs::new(), f5));
        assert!(!keymap.replace(Gated::ID, &OperationArgs::new(), f5));
        assert_eq!(keymap.chord_for(Say::ID, &OperationArgs::new()), Some(f5));
        press(&mut app, &[KeyCode::ControlLeft, KeyCode::KeyP]);
        press(&mut app, &[KeyCode::F5]);
        assert_eq!(log(&app), ["say"]);

        let mut keymap = app.world_mut().resource_mut::<OperationKeymap>();
        assert!(keymap.remove(Say::ID, &OperationArgs::new()));
        assert_eq!(keymap.chord_for(Say::ID, &OperationArgs::new()), None);
        keymap.insert(KeyBinding::of::<Gated>(f5));
        press(&mut app, &[KeyCode::F5]);
        assert_eq!(log(&app), ["say", "gated"]);

        app.world_mut().resource_mut::<OperationKeymap>().reset();
        press(&mut app, &[KeyCode::F5]);
        press(&mut app, &[KeyCode::ControlLeft, KeyCode::KeyP]);
        assert_eq!(log(&app), ["say", "gated", "say"]);
        assert_eq!(
            app.world()
                .resource::<OperationKeymap>()
                .chord_for(Gated::ID, &OperationArgs::new()),
            None
        );
    }

    #[test]
    fn changing_a_default_chord_moves_bindings_that_still_use_it() {
        let mut app = test_app();
        app.bind_operation::<Say>(KeyChord::code(KeyCode::F5))
            .bind_operation::<Gated>(KeyChord::code(KeyCode::F6));
        let mut keymap = app.world_mut().resource_mut::<OperationKeymap>();
        keymap.replace(
            Gated::ID,
            &OperationArgs::new(),
            KeyChord::code(KeyCode::F7),
        );
        let none = OperationArgs::new();
        assert!(keymap.set_default_chord(Say::ID, &none, KeyChord::code(KeyCode::F8)));
        assert!(keymap.set_default_chord(Gated::ID, &none, KeyChord::code(KeyCode::F9)));
        assert!(!keymap.set_default_chord(Gated::ID, &none, KeyChord::code(KeyCode::F9)));
        assert_eq!(
            keymap.chord_for(Say::ID, &none),
            Some(KeyChord::code(KeyCode::F8))
        );
        assert_eq!(
            keymap.chord_for(Gated::ID, &none),
            Some(KeyChord::code(KeyCode::F7))
        );
        keymap.reset();
        assert_eq!(
            keymap.chord_for(Gated::ID, &none),
            Some(KeyChord::code(KeyCode::F9))
        );
    }

    #[test]
    fn only_text_keys_are_held_back_while_a_text_input_has_focus() {
        let mut app = test_app();
        app.bind_operation_by_id(Say::ID, say("plain"), KeyChord::character('p'))
            .bind_operation_by_id(
                Say::ID,
                say("shifted"),
                KeyChord::character('p').with_shift(),
            )
            .bind_operation_by_id(Say::ID, say("escape"), KeyChord::code(KeyCode::Escape))
            .bind_operation_by_id(Say::ID, say("up"), KeyChord::code(KeyCode::ArrowUp))
            .bind_operation_by_id(Say::ID, say("f5"), KeyChord::code(KeyCode::F5))
            .bind_operation_by_id(Say::ID, say("ctrl"), CTRL_P)
            .bind_operation_by_id(Say::ID, say("alt"), KeyChord::character('p').with_alt());
        focus_text_input(&mut app, true);
        for keys in [
            &[KeyCode::KeyP][..],
            &[KeyCode::ShiftLeft, KeyCode::KeyP],
            &[KeyCode::Escape],
            &[KeyCode::ArrowUp],
            &[KeyCode::F5],
            &[KeyCode::ControlLeft, KeyCode::KeyP],
            &[KeyCode::AltLeft, KeyCode::KeyP],
        ] {
            press(&mut app, keys);
        }
        assert_eq!(log(&app), ["f5", "ctrl", "alt"]);
        assert!(KeyChord::character('p').edits_text());
        assert!(KeyChord::code(KeyCode::Escape).with_shift().edits_text());
        assert!(!KeyChord::code(KeyCode::F5).edits_text());
        assert!(!CTRL_P.edits_text());

        focus_text_input(&mut app, false);
        press(&mut app, &[KeyCode::KeyP]);
        assert_eq!(log(&app), ["f5", "ctrl", "alt", "plain"]);
    }

    #[test]
    fn a_focused_text_input_keeps_the_chords_that_edit_text() {
        let ctrl = |key| KeyChord::character(key).with_ctrl();
        for key in "acvxyz".chars() {
            assert!(ctrl(key).edits_text(), "{key}");
        }
        assert!(ctrl('z').with_shift().edits_text());
        assert!(KeyChord::character('z').with_super().edits_text());
        assert!(KeyChord::code(KeyCode::Delete).with_ctrl().edits_text());
        assert!(!ctrl('c').with_shift().edits_text());
        assert!(!ctrl('c').with_alt().edits_text());
        assert!(!ctrl('d').edits_text());
        assert!(!KeyChord::code(KeyCode::Enter).with_ctrl().edits_text());

        let mut app = test_app();
        app.bind_operation::<Say>(ctrl('a'));
        focus_text_input(&mut app, true);
        press(&mut app, &[KeyCode::ControlLeft, KeyCode::KeyA]);
        assert!(log(&app).is_empty());
        focus_text_input(&mut app, false);
        press(&mut app, &[KeyCode::ControlLeft, KeyCode::KeyA]);
        assert_eq!(log(&app), ["say"]);
    }

    #[cfg(feature = "ui")]
    #[test]
    fn the_text_input_focus_follows_the_focused_widget() {
        let mut app = test_app();
        focus_text_input(&mut app, true);
        app.update();
        assert!(app.world().resource::<TextInputFocus>().0);
        focus_text_input(&mut app, false);
        app.update();
        assert!(!app.world().resource::<TextInputFocus>().0);
    }

    #[cfg(feature = "ui")]
    #[test]
    fn a_chord_is_checked_before_the_focused_widget_gets_the_key() {
        use bevy_input::InputPlugin;
        use bevy_input_focus::{FocusedInput, InputDispatchPlugin};

        let mut app = test_app();
        app.add_plugins((InputPlugin, InputDispatchPlugin))
            .insert_resource(Allowed(false))
            .add_observer(
                |_: On<FocusedInput<KeyboardInput>>, mut allowed: ResMut<Allowed>| {
                    allowed.0 = true;
                },
            )
            .bind_operation::<Gated>(KeyChord::code(KeyCode::Escape));
        focus_text_input(&mut app, false);
        press(&mut app, &[KeyCode::Escape]);
        assert!(app.world().resource::<Allowed>().0);
        assert!(log(&app).is_empty());
        press(&mut app, &[KeyCode::Escape]);
        assert_eq!(log(&app), ["gated"]);
    }

    #[cfg(feature = "ui")]
    #[test]
    fn a_widget_that_an_operation_focuses_does_not_get_the_key() {
        use bevy_input::InputPlugin;
        use bevy_input_focus::{FocusCause, FocusedInput, InputDispatchPlugin, InputFocus};
        use bevy_ui_widgets::TextInput;

        struct Search;

        impl Operation for Search {
            const ID: &'static str = "test.search";
            const LABEL: &'static str = "Search";

            fn system() -> OperationSystem {
                OperationSystem::new(|_: InRef<OperationArgs>, world: &mut World| {
                    let input = world.spawn(TextInput).id();
                    let mut focus = world.resource_mut::<InputFocus>();
                    focus.set(input, FocusCause::Navigated);
                    OperationOutcome::Finished
                })
            }
        }

        let mut app = test_app();
        app.add_plugins((InputPlugin, InputDispatchPlugin))
            .register_operation::<Search>()
            .add_observer(
                |input: On<FocusedInput<KeyboardInput>>,
                 inputs: Query<(), With<TextInput>>,
                 mut log: ResMut<Log>| {
                    if inputs.contains(input.focused_entity) {
                        log.0.push("typed".into());
                    }
                },
            )
            .bind_operation::<Search>(KeyChord::code(KeyCode::KeyA));
        focus_text_input(&mut app, false);
        press(&mut app, &[KeyCode::KeyA]);
        assert!(log(&app).is_empty());
        press(&mut app, &[KeyCode::KeyQ]);
        assert_eq!(log(&app), ["typed"]);
    }

    #[cfg(feature = "ui")]
    #[test]
    fn a_chord_does_not_run_if_the_focused_widget_uses_the_key() {
        use bevy_input::InputPlugin;
        use bevy_input_focus::{FocusCause, FocusedInput, InputDispatchPlugin, InputFocus};

        let mut app = test_app();
        app.add_plugins((InputPlugin, InputDispatchPlugin))
            .bind_operation::<Say>(KeyChord::code(KeyCode::End));
        let world = app.world_mut();
        let unused = world.spawn_empty().id();
        let below = world.spawn_empty().id();
        let list = world.spawn_empty().add_child(below).id();
        world
            .entity_mut(list)
            .observe(|mut input: On<FocusedInput<KeyboardInput>>| input.propagate(false));
        for (focused, runs) in [
            (Some(list), false),
            (Some(below), false),
            (Some(unused), true),
            (None, true),
        ] {
            let mut focus = app.world_mut().get_resource_or_init::<InputFocus>();
            match focused {
                Some(focused) => focus.set(focused, FocusCause::Navigated),
                None => focus.clear(),
            }
            app.world_mut().resource_mut::<Log>().0.clear();
            press(&mut app, &[KeyCode::End]);
            assert_eq!(log(&app).len(), usize::from(runs), "{focused:?}");
        }
    }

    #[test]
    fn a_chord_can_use_what_one_before_it_in_the_same_frame_did() {
        struct Allow;

        impl Operation for Allow {
            const ID: &'static str = "test.allow";
            const LABEL: &'static str = "Allow";

            fn system() -> OperationSystem {
                OperationSystem::new(|_: InRef<OperationArgs>, mut allowed: ResMut<Allowed>| {
                    allowed.0 = true;
                    OperationOutcome::Finished
                })
            }
        }

        let mut app = test_app();
        app.insert_resource(Allowed(false))
            .register_operation::<Allow>()
            .bind_operation::<Allow>(KeyChord::code(KeyCode::KeyA))
            .bind_operation::<Gated>(KeyChord::code(KeyCode::KeyQ));
        for code in [KeyCode::KeyA, KeyCode::KeyQ] {
            app.world_mut().write_message(KeyboardInput {
                key_code: code,
                logical_key: us_key(code),
                state: ButtonState::Pressed,
                text: None,
                repeat: false,
                window: Entity::PLACEHOLDER,
                timestamp: core::time::Duration::ZERO,
            });
        }
        app.update();
        assert_eq!(log(&app), ["gated"]);
    }

    #[test]
    fn every_chord_parses_back_from_its_text() {
        let TypeInfo::Enum(info) = KeyCode::type_info() else {
            panic!("KeyCode is an enum");
        };
        let mut keys: Vec<ChordKey> = info
            .iter()
            .filter_map(|variant| code_by_variant_name(variant.name()))
            .map(ChordKey::Code)
            .collect();
        assert!(keys.len() > 150, "{}", keys.len());
        keys.extend(
            [
                NativeKeyCode::Unidentified,
                NativeKeyCode::Android(7),
                NativeKeyCode::MacOS(12),
                NativeKeyCode::Windows(65535),
                NativeKeyCode::Xkb(42),
            ]
            .map(|native| ChordKey::Code(KeyCode::Unidentified(native))),
        );
        keys.extend(
            (0..0x3000)
                .filter_map(char::from_u32)
                .chain([
                    '\u{3000}',
                    '\u{feff}',
                    '\u{1f600}',
                    '\u{10ffff}',
                    '\u{0130}',
                    '\u{1e9e}',
                ])
                .map(ChordKey::Character),
        );
        let modifiers = [
            KeyModifiers::NONE,
            KeyModifiers {
                ctrl: true,
                shift: true,
                alt: true,
                super_key: true,
            },
        ];
        for key in keys {
            for modifiers in modifiers {
                let chord = KeyChord { key, modifiers };
                let text = chord.to_string();
                assert_eq!(text.parse::<KeyChord>(), Ok(chord), "{text:?}");
                assert!(
                    text.is_ascii() || matches!(key, ChordKey::Character(_)),
                    "{text}"
                );
            }
        }
        for (text, chord) in [
            ("KeyW", KeyChord::code(KeyCode::KeyW)),
            (
                "ctrl+backquote",
                KeyChord::code(KeyCode::Backquote).with_ctrl(),
            ),
            ("F25", KeyChord::code(KeyCode::F25)),
            ("Pause", KeyChord::code(KeyCode::Pause)),
            ("SpaceChar", KeyChord::character(' ')),
            ("U0041", KeyChord::new(ChordKey::Character('A'))),
        ] {
            assert_eq!(text.parse(), Ok(chord), "{text}");
        }
        assert_eq!(KeyChord::code(KeyCode::KeyW).to_string(), "KeyW");
        assert_eq!(KeyChord::character(' ').to_string(), "SpaceChar");
    }

    fn sample_keymap() -> OperationKeymap {
        let mut keymap = OperationKeymap::default();
        keymap
            .add_default(KeyBinding::of::<Say>(KeyChord::character('a')))
            .add_default(KeyBinding::of::<Say>(KeyChord::character('a')).in_context("panel"))
            .add_default(KeyBinding::of::<Gated>(KeyChord::code(KeyCode::F5)))
            .add_default(KeyBinding::of::<Say>(KeyChord::character('p')).with_args(say("p")));
        keymap
    }

    #[test]
    fn overrides_list_replaced_and_removed_defaults_only() {
        let mut keymap = sample_keymap();
        assert!(keymap.overrides().is_empty());
        keymap.replace(
            Gated::ID,
            &OperationArgs::new(),
            KeyChord::code(KeyCode::F6),
        );
        keymap.remove(Say::ID, &say("p"));
        keymap.insert(KeyBinding::of::<Say>(KeyChord::character('q')).in_context("other"));
        assert_eq!(
            keymap.overrides(),
            [
                KeyBindingOverride {
                    default: KeyBinding::of::<Gated>(KeyChord::code(KeyCode::F5)),
                    chord: Some(KeyChord::code(KeyCode::F6)),
                },
                KeyBindingOverride {
                    default: KeyBinding::of::<Say>(KeyChord::character('p')).with_args(say("p")),
                    chord: None,
                },
            ]
        );
    }

    #[test]
    fn applying_overrides_to_fresh_defaults_restores_the_changed_keymap() {
        let mut keymap = sample_keymap();
        keymap.replace(Say::ID, &OperationArgs::new(), KeyChord::character('b'));
        keymap.remove(Gated::ID, &OperationArgs::new());
        let overrides = keymap.overrides();
        assert_eq!(overrides.len(), 3);

        let mut fresh = sample_keymap();
        fresh.add_default(KeyBinding::of::<Gated>(KeyChord::code(KeyCode::F7)));
        for change in &overrides {
            assert!(fresh.apply_override(change));
        }
        assert_eq!(fresh.overrides(), overrides);
        assert_eq!(
            fresh.chord_for(Gated::ID, &OperationArgs::new()),
            Some(KeyChord::code(KeyCode::F7))
        );
        assert!(!fresh.apply_override(&overrides[0]));
    }
}
