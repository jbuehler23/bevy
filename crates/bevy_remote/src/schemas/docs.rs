//! Descriptions of types, from their annotations and doc comments.

use alloc::string::String;

use bevy_annotations::Tooltip;
use bevy_reflect::TypeInfo;

/// What a type is for: its [`Tooltip`], or else the first paragraph of its doc comment as plain text.
///
/// Doc comments need the `reflect_documentation` feature.
pub fn type_description(info: &TypeInfo) -> Option<String> {
    let attributes = match info {
        TypeInfo::Struct(info) => Some(info.custom_attributes()),
        TypeInfo::TupleStruct(info) => Some(info.custom_attributes()),
        TypeInfo::Enum(info) => Some(info.custom_attributes()),
        TypeInfo::Opaque(info) => Some(info.custom_attributes()),
        _ => None,
    };
    if let Some(tooltip) = attributes.and_then(|attributes| attributes.get::<Tooltip>()) {
        return Some(tooltip.0.into());
    }
    #[cfg(feature = "reflect_documentation")]
    return info.docs().and_then(first_paragraph);
    #[cfg(not(feature = "reflect_documentation"))]
    None
}

/// The first paragraph of `docs` on one line and without markup.
#[cfg(any(test, feature = "reflect_documentation"))]
fn first_paragraph(docs: &str) -> Option<String> {
    let is_block = |line: &str| line.starts_with('#') || line.starts_with("```");
    let lines = docs.lines().map(str::trim);
    let paragraph = lines
        .skip_while(|line| line.is_empty())
        .take_while(|line| !line.is_empty() && !is_block(line))
        .collect::<Vec<_>>()
        .join(" ");
    let text = without_markup(&paragraph);
    (!text.is_empty()).then_some(text)
}

/// Keeps the text of links and code and drops the characters that mark them.
#[cfg(any(test, feature = "reflect_documentation"))]
fn without_markup(markdown: &str) -> String {
    let mut text = String::new();
    let mut rest = markdown;
    let mut in_code = false;
    while let Some(next) = rest.chars().next() {
        rest = &rest[next.len_utf8()..];
        match next {
            '`' => in_code = !in_code,
            _ if in_code => text.push(next),
            '\\' => {
                if let Some(escaped) = rest.chars().next() {
                    text.push(escaped);
                    rest = &rest[escaped.len_utf8()..];
                }
            }
            '[' => {}
            ']' => rest = after_link_target(rest),
            '*' if !(text.ends_with(' ') && rest.starts_with(' ')) => {}
            _ => text.push(next),
        }
    }
    text
}

/// What follows the target of a link, such as `(Self::new())` or `[name]`, at the start of `rest`.
#[cfg(any(test, feature = "reflect_documentation"))]
fn after_link_target(rest: &str) -> &str {
    let (open, close) = match rest.chars().next() {
        Some('(') => ('(', ')'),
        Some('[') => ('[', ']'),
        _ => return rest,
    };
    let mut depth = 0;
    for (index, letter) in rest.char_indices() {
        if letter == open {
            depth += 1;
        } else if letter == close {
            depth -= 1;
            if depth == 0 {
                return &rest[index + 1..];
            }
        }
    }
    rest
}

#[cfg(test)]
mod tests {
    use bevy_ecs::component::Components;
    use bevy_reflect::{Reflect, TypePath, TypeRegistry};

    use super::*;
    use crate::schemas::{index::SchemaRegistry, SchemaTypesMetadata};

    #[test]
    fn the_first_paragraph_of_a_doc_comment_becomes_plain_text() {
        for (docs, expected) in [
            (" A lamp.", Some("A lamp.")),
            (
                "\n A lamp\n in a room.\n\n More.",
                Some("A lamp in a room."),
            ),
            (" A lamp.\n # Example", Some("A lamp.")),
            (" A lamp.\n ```\n code\n ```", Some("A lamp.")),
            (
                " Overrides [`Lamp`] and [`Lamp::on()`](Self::on()), see [this][docs].",
                Some("Overrides Lamp and Lamp::on(), see this."),
            ),
            (
                " A `Vec<[f32; 3]>` with *2 * 3* values in cd/m\\^2.",
                Some("A Vec<[f32; 3]> with 2 * 3 values in cd/m^2."),
            ),
            (" An [open](end", Some("An open(end")),
            (" \n", None),
            ("# Lamp", None),
        ] {
            assert_eq!(first_paragraph(docs).as_deref(), expected, "{docs}");
        }
    }

    /// A lamp that is not described by this.
    #[derive(Reflect)]
    #[reflect(@Tooltip("Lights a [room]"))]
    struct Lamp;

    /// A shelf for `books`.
    ///
    /// It is made of wood.
    #[derive(Reflect)]
    struct Shelf;

    #[test]
    fn a_schema_has_the_tooltip_or_else_the_doc_comment_of_its_type() {
        let mut registry = TypeRegistry::empty();
        registry.register::<Lamp>();
        registry.register::<Shelf>();
        let (metadata, components) = (SchemaTypesMetadata::default(), Components::default());
        let schemas = SchemaRegistry::from_type_registry(&registry, &metadata, &components);
        let lamp = schemas.get(Lamp::type_path()).unwrap();
        assert_eq!(lamp.description(), Some("Lights a [room]"));
        let shelf = schemas.get(Shelf::type_path()).unwrap();
        let expected = cfg!(feature = "reflect_documentation").then_some("A shelf for books.");
        assert_eq!(shelf.description(), expected);
    }
}
