use crate::{
    lex::Token,
    parse_stream::{Parse, ParseError, ParseStream, Peek},
    span::Span,
};
use core::{
    fmt::Display,
    ops::{Deref, DerefMut},
    str::FromStr,
};

/// A comment, without its delimiters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Comment {
    /// A comment that ends with the line: // hello
    Line(String),
    /// A comment that can span lines: /* hello */
    Block(String),
}

/// The comments that belong to a part of a scene.
///
/// Comments in front of the first entry of a [`Bsn`] belong to the [`Bsn`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Comments {
    /// Comments in front of the part.
    pub before: Vec<Comment>,
    /// Comments after the last item inside the part, or after the last entry of a [`Bsn`].
    pub inside: Vec<Comment>,
    /// Comments behind the part, at the end of its line.
    pub after: Vec<Comment>,
}

impl Comments {
    /// Returns true if there are no comments.
    pub fn is_empty(&self) -> bool {
        self.before.is_empty() && self.inside.is_empty() && self.after.is_empty()
    }
}

/// A place in BSN text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Location {
    /// The line number. Starts at 1.
    pub line: u32,
    /// The column within the line, counted in characters. Starts at 1.
    pub column: u32,
}

impl Display for Location {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "line {}, column {}", self.line, self.column)
    }
}

/// A part of a scene together with its comments.
#[derive(Debug, Clone, Default)]
pub struct Commented<T> {
    /// The part of the scene.
    pub node: T,
    /// The comments that belong to the part.
    pub comments: Comments,
    /// Where the part starts in the text it was parsed from. This is ignored when comparing parts.
    pub location: Option<Location>,
}

impl<T: PartialEq> PartialEq for Commented<T> {
    fn eq(&self, other: &Self) -> bool {
        self.node == other.node && self.comments == other.comments
    }
}

impl<T> From<T> for Commented<T> {
    fn from(node: T) -> Self {
        Self {
            node,
            comments: Comments::default(),
            location: None,
        }
    }
}

impl<T> Deref for Commented<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.node
    }
}

impl<T> DerefMut for Commented<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.node
    }
}

/// The root of a BSN document.
#[derive(Debug, Clone, PartialEq)]
pub struct BsnRoot(pub Commented<Bsn>);

/// A BSN definition for a single entity.
#[derive(Debug, Clone, PartialEq)]
pub struct Bsn {
    /// The entries in this BSN definition.
    pub entries: Vec<Commented<BsnEntry>>,
}

impl Bsn {
    /// The largest number of brackets, braces, parentheses and angle brackets that are open at once in the text of this
    /// definition.
    pub fn nesting(&self) -> usize {
        let entries = self.entries.iter().map(|entry| match &entry.node {
            BsnEntry::Name(_) | BsnEntry::CachedScene(_) => 0,
            BsnEntry::FromTemplatePatch(patch) => patch.nesting(),
            BsnEntry::RelatedSceneList {
                relationship_target_path,
                scene_list,
            } => {
                let scenes = scene_list.0 .0.iter();
                let scenes = 1 + scenes.map(|scene| scene.nesting()).max().unwrap_or(0);
                scenes.max(relationship_target_path.nesting())
            }
        });
        entries.max().unwrap_or(0)
    }
}

/// An entry within a [`Bsn`] that defines something inside of it.
#[derive(Debug, Clone, PartialEq)]
pub enum BsnEntry {
    /// A named entity reference
    Name(Ident),
    /// An included cached scene
    CachedScene(BsnScene),
    /// A patch of a `FromTemplate` type
    FromTemplatePatch(BsnType),
    /// Related scene definitions.
    RelatedSceneList {
        /// The type path of the relationship target.
        relationship_target_path: Path,
        /// The list of related scene definitions.
        scene_list: BsnSceneList,
    },
}

/// Another BSN definition to include in the current scene.
#[derive(Debug, Clone, PartialEq)]
pub enum BsnScene {
    /// A "scene asset" path
    Asset(StringLit),
}

/// A list of BSN documents (each item in the list corresponding to a different entity), bounded by
/// brackets.
#[derive(Debug, Clone, PartialEq)]
pub struct BsnSceneList(pub BsnSceneListItems);

/// A flat list of BSN documents (each item in the list corresponding to a different entity).
#[derive(Debug, Clone, PartialEq)]
pub struct BsnSceneListItems(pub Vec<Commented<Bsn>>);

/// A definition of a type in BSN. This maps to a Rust datatype.
#[derive(Debug, Clone, PartialEq)]
pub struct BsnType {
    /// The type path of the type.
    pub path: Path,
    /// The enum variant, if one exists.
    pub variant: Option<Ident>,
    /// The fields of the type.
    pub fields: BsnFields,
}

/// The fields of a [`BsnType`].
#[derive(Debug, Clone, PartialEq)]
pub enum BsnFields {
    /// Named fields: { field: "value" }
    NamedFields(Vec<Commented<BsnNamedField>>),
    /// Unnamed fields: ("value1", value"2)
    UnnamedFields(Vec<Commented<BsnValue>>),
    /// No fields
    Unit,
}

impl BsnFields {
    fn nesting(&self) -> usize {
        match self {
            BsnFields::NamedFields(fields) => {
                1 + fields
                    .iter()
                    .map(|field| field.value.nesting())
                    .max()
                    .unwrap_or(0)
            }
            BsnFields::UnnamedFields(items) => 1 + nesting_of(items),
            BsnFields::Unit => 0,
        }
    }
}

/// A named field. Ex: field: "value"
#[derive(Debug, Clone, PartialEq)]
pub struct BsnNamedField {
    /// The name of the field
    pub name: String,
    /// The value of the field
    pub value: BsnValue,
}

/// The BSN value type.
#[derive(Debug, Clone, PartialEq)]
pub enum BsnValue {
    /// A floating point number
    Float(f64),
    /// An integer number
    Int(i128),
    /// A boolean: true or false
    Bool(bool),
    /// A string literal
    String(String),
    /// A BSN type
    Type(BsnType),
    /// A list of values: [1.0, 2.0]
    List(Vec<Commented<BsnValue>>),
}

impl BsnValue {
    fn nesting(&self) -> usize {
        match self {
            BsnValue::Float(_) | BsnValue::Int(_) | BsnValue::Bool(_) | BsnValue::String(_) => 0,
            BsnValue::Type(value) => value.nesting(),
            BsnValue::List(items) => 1 + nesting_of(items),
        }
    }
}

fn nesting_of(items: &[Commented<BsnValue>]) -> usize {
    items.iter().map(|item| item.nesting()).max().unwrap_or(0)
}

/// A path to a type. This follows Rust conventions.
#[derive(Debug, Clone, PartialEq)]
pub struct Path {
    /// Whether or not this path has a leading colon.
    pub leading_colon: bool,
    /// The segments of the path.
    pub segments: Vec<PathSegment>,
}

/// A segment of a path, corresponding to a single identifier and the generic arguments after it.
#[derive(Debug, Clone, PartialEq)]
pub struct PathSegment {
    /// The identifier of the segment.
    pub ident: Ident,
    /// The types between the angle brackets, as in `Foo<Bar>` or `Foo::<Bar>`.
    pub generics: Vec<Path>,
}

impl BsnType {
    fn nesting(&self) -> usize {
        self.path.nesting().max(self.fields.nesting())
    }

    /// Creates a new [`BsnType`] from the given `path` and `fields`.
    pub fn new(path: impl Into<Path>, fields: impl Into<BsnFields>) -> Self {
        BsnType {
            path: path.into(),
            variant: None,
            fields: fields.into(),
        }
    }

    /// Creates a new [`BsnType`] from the given `path`
    pub fn path(path: impl Into<Path>) -> Self {
        BsnType {
            path: path.into(),
            variant: None,
            fields: BsnFields::Unit,
        }
    }
}

impl<I: Into<String>> From<I> for PathSegment {
    fn from(value: I) -> Self {
        PathSegment {
            ident: Ident(value.into()),
            generics: Vec::new(),
        }
    }
}

impl Path {
    /// Converts the `Path` to the equivalent type path (which is a canonical, Rust-like path to the type.)
    pub fn to_type_path(&self) -> String {
        // NOTE: skipping leading_colon here as type paths are normalized
        // PERF: could probably accurately reserve space here
        let mut value = String::default();
        for (index, segment) in self.segments.iter().enumerate() {
            value.push_str(&segment.ident.0);
            if !segment.generics.is_empty() {
                let generics = segment.generics.iter().map(Path::to_type_path);
                value.push('<');
                value.push_str(&generics.collect::<Vec<_>>().join(", "));
                value.push('>');
            }
            if index != self.segments.len() - 1 {
                value.push_str("::");
            }
        }
        value
    }

    /// Splits off the last segment, which is the variant in the path of an enum variant. Returns `None` for a path with a
    /// single segment, or if the last one has generic arguments.
    pub fn split_variant(&self) -> Option<(Path, &Ident)> {
        let (last, segments) = self.segments.split_last()?;
        if segments.is_empty() || !last.generics.is_empty() {
            return None;
        }
        let path = Path {
            leading_colon: self.leading_colon,
            segments: segments.to_vec(),
        };
        Some((path, &last.ident))
    }

    /// Whether this path stands for the type with the path `full`. This and each generic argument can leave out the modules.
    pub fn is_path_of(&self, full: &Path) -> bool {
        let is_same = |(segment, full): (&PathSegment, &PathSegment)| {
            segment.ident == full.ident
                && segment.generics.len() == full.generics.len()
                && segment
                    .generics
                    .iter()
                    .zip(&full.generics)
                    .all(|(generic, full)| generic.is_path_of(full))
        };
        match self.segments.as_slice() {
            [segment] => full
                .segments
                .last()
                .is_some_and(|full| is_same((segment, full))),
            segments => {
                segments.len() == full.segments.len()
                    && segments.iter().zip(&full.segments).all(is_same)
            }
        }
    }

    fn nesting(&self) -> usize {
        let generics = self.segments.iter().flat_map(|segment| &segment.generics);
        generics.map(|path| 1 + path.nesting()).max().unwrap_or(0)
    }
}

impl FromStr for Path {
    type Err = ParseError;

    fn from_str(path: &str) -> Result<Self, ParseError> {
        let mut input = ParseStream::from(Span::from(path));
        let path = input.parse::<Path>()?;
        match input.next_token()? {
            Some(token) => Err(ParseError::UnexpectedToken(token.into())),
            None => Ok(path),
        }
    }
}

impl From<Vec<PathSegment>> for Path {
    fn from(segments: Vec<PathSegment>) -> Self {
        Self {
            leading_colon: false,
            segments,
        }
    }
}

impl<const LEN: usize, I: Into<String>> From<[I; LEN]> for Path {
    fn from(segments: [I; LEN]) -> Self {
        Self {
            leading_colon: false,
            segments: segments
                .into_iter()
                .map(|i| PathSegment::from(i))
                .collect::<Vec<_>>(),
        }
    }
}

impl BsnNamedField {
    /// Creates a new instance with the given `name` and `value`.
    pub fn new(name: impl Into<String>, value: BsnValue) -> Self {
        Self {
            name: name.into(),
            value,
        }
    }
}

macro_rules! impl_parse_token {
    ($token:ident) => {
        impl Parse for $token {
            fn parse<'a>(input: &mut ParseStream<'a>) -> Result<Self, ParseError> {
                match input.next_token()? {
                    Some(token) => {
                        if matches!(token.token, Token::$token) {
                            Ok($token)
                        } else {
                            Err(ParseError::UnexpectedToken(token.into()))
                        }
                    }
                    None => Err(ParseError::EndOfInput),
                }
            }
        }

        impl Peek for $token {
            fn peek(input: &mut ParseStream) -> bool {
                if let Some(token) = input.peek_token() {
                    matches!(token.token, Token::$token)
                } else {
                    false
                }
            }
        }
    };
}

macro_rules! impl_parse_arg_token {
    ($token:ident) => {
        impl Parse for $token {
            fn parse<'a>(input: &mut ParseStream<'a>) -> Result<Self, ParseError> {
                match input.next_token()? {
                    Some(token) => {
                        if let Token::$token(value) = token.token {
                            Ok($token(value))
                        } else {
                            Err(ParseError::UnexpectedToken(token.into()))
                        }
                    }
                    None => Err(ParseError::EndOfInput),
                }
            }
        }

        impl Peek for $token {
            fn peek(input: &mut ParseStream) -> bool {
                if let Some(token) = input.peek_token() {
                    matches!(token.token, Token::$token(_))
                } else {
                    false
                }
            }
        }
    };
}

/// Boolean value: true, false.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bool(pub bool);
impl_parse_arg_token!(Bool);

/// Identifier: `Foo`, `bar`, `Baz12`, `FooBar`
// PERF: Consider borrowing this from the source input
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ident(pub String);
impl_parse_arg_token!(Ident);

impl From<&str> for Ident {
    fn from(value: &str) -> Self {
        Ident(value.into())
    }
}

/// String literal: "hello world"
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StringLit(pub String);
impl_parse_arg_token!(StringLit);

/// Integer: 1, 10, -10
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Int(pub i128);
impl_parse_arg_token!(Int);

/// Floating point: 0.1, .1, 10.1
#[derive(Debug, Clone, PartialEq)]
pub struct Float(pub f64);
impl_parse_arg_token!(Float);

/// Left bracket: [
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LBracket;
impl_parse_token!(LBracket);

/// Right bracket: ]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RBracket;
impl_parse_token!(RBracket);

/// Left Paren: (
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LParen;
impl_parse_token!(LParen);

/// Right Paren: )
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RParen;
impl_parse_token!(RParen);

/// Left Brace: {
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LBrace;
impl_parse_token!(LBrace);

/// Right Brace: }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RBrace;
impl_parse_token!(RBrace);

/// Left angle bracket: <
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LAngle;
impl_parse_token!(LAngle);

/// Right angle bracket: >
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RAngle;
impl_parse_token!(RAngle);

/// Comma: ,
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comma;
impl_parse_token!(Comma);

/// Double Colon: ::
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoubleColon;
impl_parse_token!(DoubleColon);

/// Double Minus: --
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoubleMinus;
impl_parse_token!(DoubleMinus);

/// Colon: :
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Colon;
impl_parse_token!(Colon);

/// Hash: #
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hash;
impl_parse_token!(Hash);

/// At: @
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct At;
impl_parse_token!(At);
