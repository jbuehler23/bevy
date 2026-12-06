use alloc::{borrow::Cow, string::String, vec::Vec};

use bevy_ecs::entity::Entity;
use thiserror::Error;

use crate::{OperationParam, OperationValueKind};

/// A single argument value passed to an operation.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum OperationValue {
    /// A boolean.
    Bool(bool),
    /// A signed integer.
    Int(i64),
    /// A floating point number.
    Float(f64),
    /// A string.
    String(String),
    /// An entity.
    Entity(Entity),
}

impl OperationValue {
    /// The kind of this value.
    pub fn kind(&self) -> OperationValueKind {
        match self {
            Self::Bool(_) => OperationValueKind::Bool,
            Self::Int(_) => OperationValueKind::Int,
            Self::Float(_) => OperationValueKind::Float,
            Self::String(_) => OperationValueKind::String,
            Self::Entity(_) => OperationValueKind::Entity,
        }
    }

    /// Returns the value if it is a [`OperationValue::Bool`].
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    /// Returns the value if it is a [`OperationValue::Int`].
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            _ => None,
        }
    }

    /// Returns the value if it is a [`OperationValue::Float`].
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(value) => Some(*value),
            _ => None,
        }
    }

    /// Returns the value if it is a [`OperationValue::String`].
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    /// Returns the value if it is a [`OperationValue::Entity`].
    pub fn as_entity(&self) -> Option<Entity> {
        match self {
            Self::Entity(value) => Some(*value),
            _ => None,
        }
    }
}

impl From<bool> for OperationValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i64> for OperationValue {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<i32> for OperationValue {
    fn from(value: i32) -> Self {
        Self::Int(value.into())
    }
}

impl From<f64> for OperationValue {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

impl From<f32> for OperationValue {
    fn from(value: f32) -> Self {
        Self::Float(value.into())
    }
}

impl From<String> for OperationValue {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<&str> for OperationValue {
    fn from(value: &str) -> Self {
        Self::String(value.into())
    }
}

impl From<Entity> for OperationValue {
    fn from(value: Entity) -> Self {
        Self::Entity(value)
    }
}

/// Named arguments for a run of an operation, kept in insertion order.
///
/// ```
/// # use bevy_operations::OperationArgs;
/// let args = OperationArgs::new().with("count", 3).with("relative", true);
/// assert_eq!(args.get_i64("count"), Some(3));
/// assert_eq!(args.get_bool("relative"), Some(true));
/// assert_eq!(args.get_f64("count"), None);
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OperationArgs {
    values: Vec<(Cow<'static, str>, OperationValue)>,
}

impl OperationArgs {
    /// Creates an empty set of arguments.
    pub const fn new() -> Self {
        Self { values: Vec::new() }
    }

    /// Returns these arguments with `name` set to `value`.
    pub fn with(
        mut self,
        name: impl Into<Cow<'static, str>>,
        value: impl Into<OperationValue>,
    ) -> Self {
        self.set(name, value);
        self
    }

    /// Sets `name` to `value`, keeping its position if it was already set.
    pub fn set(&mut self, name: impl Into<Cow<'static, str>>, value: impl Into<OperationValue>) {
        let name = name.into();
        let value = value.into();
        match self.values.iter_mut().find(|(key, _)| *key == name) {
            Some((_, slot)) => *slot = value,
            None => self.values.push((name, value)),
        }
    }

    /// Returns the value of `name`.
    pub fn get(&self, name: &str) -> Option<&OperationValue> {
        self.values
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }

    /// Returns the value of `name` if it is a bool.
    pub fn get_bool(&self, name: &str) -> Option<bool> {
        self.get(name).and_then(OperationValue::as_bool)
    }

    /// Returns the value of `name` if it is an integer.
    pub fn get_i64(&self, name: &str) -> Option<i64> {
        self.get(name).and_then(OperationValue::as_i64)
    }

    /// Returns the value of `name` if it is a float.
    pub fn get_f64(&self, name: &str) -> Option<f64> {
        self.get(name).and_then(OperationValue::as_f64)
    }

    /// Returns the value of `name` if it is a string.
    pub fn get_str(&self, name: &str) -> Option<&str> {
        self.get(name).and_then(OperationValue::as_str)
    }

    /// Returns the value of `name` if it is an entity.
    pub fn get_entity(&self, name: &str) -> Option<Entity> {
        self.get(name).and_then(OperationValue::as_entity)
    }

    /// Iterates over the arguments in insertion order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &OperationValue)> {
        self.values.iter().map(|(key, value)| (key.as_ref(), value))
    }

    /// The number of arguments.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Returns true if there are no arguments.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

/// Why an argument does not match the parameters an operation declares.
#[derive(Error, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ArgumentProblem {
    /// The operation declares no parameter with this name.
    #[error("the operation declares no parameter with this name")]
    Undeclared,
    /// The value has a different kind than the parameter.
    #[error("expected {expected:?}, found {found:?}")]
    WrongKind {
        /// The kind the parameter declares.
        expected: OperationValueKind,
        /// The kind of the value passed.
        found: OperationValueKind,
    },
    /// A required argument was not passed.
    #[error("the argument is required")]
    Missing,
}

impl OperationValueKind {
    /// Whether a parameter of this kind accepts `value`. A [`Float`](Self::Float) parameter also
    /// accepts an [`OperationValue::Int`].
    pub fn accepts(self, value: &OperationValue) -> bool {
        value.kind() == self || (self == Self::Float && value.kind() == Self::Int)
    }
}

impl OperationArgs {
    pub(crate) fn check(
        &mut self,
        parameters: &[OperationParam],
    ) -> Result<(), (Cow<'static, str>, ArgumentProblem)> {
        for (name, value) in &mut self.values {
            let Some(parameter) = parameters.iter().find(|p| p.name() == name) else {
                return Err((name.clone(), ArgumentProblem::Undeclared));
            };
            let expected = parameter.kind();
            match *value {
                OperationValue::Int(int) if expected == OperationValueKind::Float => {
                    *value = OperationValue::Float(int as f64);
                }
                _ if value.kind() != expected => {
                    let found = value.kind();
                    return Err((name.clone(), ArgumentProblem::WrongKind { expected, found }));
                }
                _ => {}
            }
        }
        match parameters
            .iter()
            .find(|p| p.is_required() && self.get(p.name()).is_none())
        {
            Some(missing) => Err((missing.name.clone(), ArgumentProblem::Missing)),
            None => Ok(()),
        }
    }
}
