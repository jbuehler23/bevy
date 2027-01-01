use crate::{
    lex::Token,
    parse_stream::MAX_NESTING,
    span::Span,
    types::{
        Bsn, BsnEntry, BsnFields, BsnNamedField, BsnRoot, BsnScene, BsnSceneList, BsnType,
        BsnValue, Comment, Commented, Path,
    },
};
use core::{fmt::Write, mem};
use thiserror::Error;

const MAX_WIDTH: usize = 100;

/// An error that occurs when printing something that BSN text cannot express.
#[derive(Error, Debug, Clone, PartialEq)]
pub enum PrintError {
    /// More brackets, braces, parentheses and angle brackets are open at once than [`MAX_NESTING`].
    #[error("The scene is nested more than {MAX_NESTING} levels deep")]
    TooDeep,
    /// A name, field name or path segment is not an identifier.
    #[error("`{0}` is not a valid BSN identifier")]
    InvalidIdent(String),
    /// A path has no segments.
    #[error("A path must have at least one segment")]
    EmptyPath,
    /// A float is infinite or not a number.
    #[error("{0} is not a finite number")]
    NonFiniteFloat(f64),
    /// A comment contains its own end, or a line comment is not the last one on its line.
    #[error("`{0}` cannot be printed as a comment")]
    InvalidComment(String),
}

impl BsnRoot {
    /// Prints the scene as BSN text. A parsed scene prints as text that parses to an equal scene.
    ///
    /// A [`BsnType::variant`] is printed as the last segment of the type's path. The `::` at the start of a path is left out
    /// in a value and after a type without fields, where it would not be read as the start of the path.
    pub fn to_text(&self) -> Result<String, PrintError> {
        if self.0.nesting() > MAX_NESTING {
            return Err(PrintError::TooDeep);
        }
        let mut printer = Printer::default();
        printer.bsn(&self.0)?;
        if !printer.text.is_empty() {
            printer.text.push('\n');
        }
        Ok(printer.text)
    }
}

#[derive(Default)]
struct Printer {
    text: String,
    depth: usize,
    /// Leaves out the `::` at the start of the next path.
    skip_leading_colon: bool,
    /// Keeps everything on the current line, and sets `overflows` if that is not possible.
    single_line: bool,
    overflows: bool,
}

/// Something that is printed together with its comments.
trait Item {
    /// Returns true if the item ends with a pair of delimiters.
    fn has_block(&self) -> bool;

    /// Prints the item, with the `inside` comments at the end of its block.
    fn print(&self, printer: &mut Printer, inside: &[Comment]) -> Result<(), PrintError>;
}

impl Item for BsnEntry {
    fn has_block(&self) -> bool {
        match self {
            BsnEntry::Name(_) | BsnEntry::CachedScene(_) => false,
            BsnEntry::FromTemplatePatch(value) => value.fields != BsnFields::Unit,
            BsnEntry::RelatedSceneList { .. } => true,
        }
    }

    fn print(&self, printer: &mut Printer, inside: &[Comment]) -> Result<(), PrintError> {
        printer.entry(self, inside)
    }
}

impl Item for BsnNamedField {
    fn has_block(&self) -> bool {
        self.value.has_block()
    }

    fn print(&self, printer: &mut Printer, inside: &[Comment]) -> Result<(), PrintError> {
        printer.ident(&self.name)?;
        printer.text.push_str(": ");
        printer.value(&self.value, inside)
    }
}

impl Item for BsnValue {
    fn has_block(&self) -> bool {
        match self {
            BsnValue::Float(_) | BsnValue::Int(_) | BsnValue::Bool(_) | BsnValue::String(_) => {
                false
            }
            BsnValue::Type(value) => value.fields != BsnFields::Unit,
            BsnValue::List(_) => true,
        }
    }

    fn print(&self, printer: &mut Printer, inside: &[Comment]) -> Result<(), PrintError> {
        printer.value(self, inside)
    }
}

impl Printer {
    fn item<T: Item>(&mut self, item: &Commented<T>, separator: &str) -> Result<(), PrintError> {
        self.comment_lines(&item.comments.before)?;
        let mut inside = item.comments.inside.as_slice();
        if !item.has_block() {
            self.comment_lines(inside)?;
            inside = &[];
        }
        self.new_line();
        item.print(self, inside)?;
        self.text.push_str(separator);
        for (index, comment) in item.comments.after.iter().enumerate() {
            if let Comment::Line(text) = comment
                && index + 1 < item.comments.after.len()
            {
                return Err(PrintError::InvalidComment(text.clone()));
            }
            self.text.push(' ');
            self.comment(comment)?;
        }
        Ok(())
    }

    fn comment_lines(&mut self, comments: &[Comment]) -> Result<(), PrintError> {
        for comment in comments {
            self.new_line();
            self.comment(comment)?;
        }
        Ok(())
    }

    fn comment(&mut self, comment: &Comment) -> Result<(), PrintError> {
        let (text, printed) = match comment {
            Comment::Line(text) => (text, format!("//{text}")),
            Comment::Block(text) => (text, format!("/*{text}*/")),
        };
        let is_valid = match comment {
            Comment::Line(text) => !text.contains('\n'),
            Comment::Block(_) => matches!(
                Span::from(printed.as_str()).lex_all().as_deref(),
                Ok([Token::BlockComment(_)])
            ),
        };
        if !is_valid {
            return Err(PrintError::InvalidComment(text.clone()));
        }
        self.text.push_str(&printed);
        Ok(())
    }

    fn bsn(&mut self, bsn: &Commented<Bsn>) -> Result<(), PrintError> {
        self.comment_lines(&bsn.comments.before)?;
        let mut after_unit_type = false;
        for entry in &bsn.entries {
            self.skip_leading_colon = after_unit_type;
            self.item(entry, "")?;
            after_unit_type = matches!(
                &entry.node,
                BsnEntry::FromTemplatePatch(BsnType {
                    fields: BsnFields::Unit,
                    ..
                })
            );
        }
        self.comment_lines(&bsn.comments.inside)?;
        self.comment_lines(&bsn.comments.after)
    }

    fn entry(&mut self, entry: &BsnEntry, inside: &[Comment]) -> Result<(), PrintError> {
        match entry {
            BsnEntry::Name(name) => {
                self.text.push('#');
                self.ident(&name.0)
            }
            BsnEntry::CachedScene(BsnScene::Asset(path)) => {
                self.text.push(':');
                self.string(&path.0);
                Ok(())
            }
            BsnEntry::FromTemplatePatch(value) => self.bsn_type(value, inside),
            BsnEntry::RelatedSceneList {
                relationship_target_path,
                scene_list,
            } => {
                self.path(relationship_target_path)?;
                self.text.push(' ');
                self.scene_list(scene_list, inside)
            }
        }
    }

    fn scene_list(
        &mut self,
        scene_list: &BsnSceneList,
        inside: &[Comment],
    ) -> Result<(), PrintError> {
        let scenes = &scene_list.0 .0;
        self.text.push('[');
        self.depth += 1;
        for (index, scene) in scenes.iter().enumerate() {
            self.bsn(scene)?;
            // An empty scene at the end of the list is only read if a separator follows it.
            if index + 1 < scenes.len() || scene.entries.is_empty() {
                self.new_line();
                self.text.push_str("--");
            }
        }
        self.comment_lines(inside)?;
        self.depth -= 1;
        if !scenes.is_empty() || !inside.is_empty() {
            self.new_line();
        }
        self.text.push(']');
        Ok(())
    }

    fn bsn_type(&mut self, value: &BsnType, inside: &[Comment]) -> Result<(), PrintError> {
        self.path(&value.path)?;
        if let Some(variant) = &value.variant {
            self.text.push_str("::");
            self.ident(&variant.0)?;
        }
        match &value.fields {
            BsnFields::NamedFields(fields) => {
                self.text.push(' ');
                self.items(['{', '}'], " ", fields, inside)
            }
            BsnFields::UnnamedFields(values) => self.items(['(', ')'], "", values, inside),
            BsnFields::Unit => Ok(()),
        }
    }

    fn value(&mut self, value: &BsnValue, inside: &[Comment]) -> Result<(), PrintError> {
        match value {
            BsnValue::Float(value) if !value.is_finite() => {
                return Err(PrintError::NonFiniteFloat(*value));
            }
            BsnValue::Float(value) => self.display(format_args!("{value:?}")),
            BsnValue::Int(value) => self.display(format_args!("{value}")),
            BsnValue::Bool(value) => self.display(format_args!("{value}")),
            BsnValue::String(value) => self.string(value),
            BsnValue::Type(value) => {
                self.skip_leading_colon = true;
                self.bsn_type(value, inside)?;
            }
            BsnValue::List(items) => self.items(['[', ']'], "", items, inside)?,
        }
        Ok(())
    }

    /// Prints comma-separated items on the current line if they fit, otherwise each on its own line.
    fn items<T: Item>(
        &mut self,
        [open, close]: [char; 2],
        padding: &str,
        items: &[Commented<T>],
        inside: &[Comment],
    ) -> Result<(), PrintError> {
        self.text.push(open);
        if self.single_line {
            self.items_on_one_line(padding, items, inside)?;
        } else {
            let start = self.text.len();
            self.single_line = true;
            self.overflows = false;
            self.items_on_one_line(padding, items, inside)?;
            self.single_line = false;

            // Leaves room for the closing delimiter and a comma.
            let has_content = !items.is_empty() || !inside.is_empty();
            if has_content && (self.overflows || self.column() + 2 > MAX_WIDTH) {
                self.text.truncate(start);
                self.depth += 1;
                for item in items {
                    self.item(item, ",")?;
                }
                self.comment_lines(inside)?;
                self.depth -= 1;
                self.new_line();
            }
        }
        self.text.push(close);
        Ok(())
    }

    fn items_on_one_line<T: Item>(
        &mut self,
        padding: &str,
        items: &[Commented<T>],
        inside: &[Comment],
    ) -> Result<(), PrintError> {
        self.overflows |= !inside.is_empty();
        for (index, item) in items.iter().enumerate() {
            self.overflows |= !item.comments.is_empty() || self.column() > MAX_WIDTH;
            if self.overflows {
                return Ok(());
            }
            self.text.push_str(if index == 0 { padding } else { ", " });
            item.print(self, &[])?;
        }
        if !items.is_empty() {
            self.text.push_str(padding);
        }
        Ok(())
    }

    fn path(&mut self, path: &Path) -> Result<(), PrintError> {
        if path.segments.is_empty() {
            return Err(PrintError::EmptyPath);
        }
        let skip_leading_colon = mem::take(&mut self.skip_leading_colon);
        let has_leading_colon = path.leading_colon && !skip_leading_colon;
        for (index, segment) in path.segments.iter().enumerate() {
            if index > 0 || has_leading_colon {
                self.text.push_str("::");
            }
            self.ident(&segment.ident.0)?;
            if segment.generics.is_empty() {
                continue;
            }
            self.text.push('<');
            for (index, generic) in segment.generics.iter().enumerate() {
                if index > 0 {
                    self.text.push_str(", ");
                }
                self.path(generic)?;
            }
            self.text.push('>');
        }
        Ok(())
    }

    fn ident(&mut self, ident: &str) -> Result<(), PrintError> {
        let is_valid = ident.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && ident.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !matches!(ident, "true" | "false");
        if !is_valid {
            return Err(PrintError::InvalidIdent(ident.to_owned()));
        }
        self.text.push_str(ident);
        Ok(())
    }

    fn string(&mut self, value: &str) {
        self.text.push('"');
        for c in value.chars() {
            match c {
                '"' => self.text.push_str("\\\""),
                '\\' => self.text.push_str("\\\\"),
                '\n' => self.text.push_str("\\n"),
                '\r' => self.text.push_str("\\r"),
                '\t' => self.text.push_str("\\t"),
                '\0' => self.text.push_str("\\0"),
                c if c.is_ascii_control() => self.display(format_args!("\\x{:02x}", c as u32)),
                c => self.text.push(c),
            }
        }
        self.text.push('"');
    }

    fn display(&mut self, value: core::fmt::Arguments) {
        let _ = self.text.write_fmt(value);
    }

    fn new_line(&mut self) {
        if !self.text.is_empty() {
            self.text.push('\n');
        }
        for _ in 0..self.depth {
            self.text.push_str("    ");
        }
    }

    fn column(&self) -> usize {
        let line_start = self.text.rfind('\n').map_or(0, |index| index + 1);
        self.text[line_start..].chars().count()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        parse_stream::{ParseStream, MAX_NESTING},
        print::PrintError,
        span::Span,
        types::{
            Bsn, BsnEntry, BsnFields, BsnRoot, BsnSceneList, BsnSceneListItems, BsnType, BsnValue,
            Comment, Commented, Comments, Path,
        },
    };

    fn parse(text: &str) -> BsnRoot {
        ParseStream::from(Span::from(text))
            .parse::<BsnRoot>()
            .unwrap()
    }

    fn assert_prints(text: &str, expected: &str) {
        let root = parse(text);
        let printed = root.to_text().unwrap();
        assert_eq!(printed, expected);
        assert_eq!(parse(&printed), root);
    }

    fn print_entries(entries: Vec<BsnEntry>) -> Result<String, PrintError> {
        let entries = entries.into_iter().map(Commented::from).collect();
        BsnRoot(Bsn { entries }.into()).to_text()
    }

    fn print_value(value: BsnValue) -> Result<String, PrintError> {
        print_entries(vec![BsnEntry::FromTemplatePatch(BsnType::new(
            ["A"],
            BsnFields::UnnamedFields(vec![value.into()]),
        ))])
    }

    #[test]
    fn generic_arguments_are_printed_without_a_double_colon() {
        assert_prints(
            "a::Foo::<::b::Bar,Baz::<Bar>,>::Two(Foo::<Bar>(1)) Foo /* x */ <Bar> [ Foo<Bar> ]",
            "a::Foo<::b::Bar, Baz<Bar>>::Two(Foo<Bar>(1))\n/* x */\nFoo<Bar> [\n    Foo<Bar>\n]\n",
        );
    }

    #[test]
    fn entries_and_children_print_on_their_own_lines() {
        assert_prints(
            r#"#A :"base.bsn" a::B {x:1.0,y:C(1,true),} ::d::D E{} F() Children[#G -- H Children[]]"#,
            r#"#A
:"base.bsn"
a::B { x: 1.0, y: C(1, true) }
::d::D
E {}
F()
Children [
    #G
    --
    H
    Children []
]
"#,
        );
    }

    #[test]
    fn empty_scenes_are_kept() {
        assert_prints("", "");
        assert_prints("A [--]", "A [\n    --\n]\n");
        assert_prints("A [B --]", "A [\n    B\n]\n");
        assert_prints("A [B -- --]", "A [\n    B\n    --\n    --\n]\n");
        assert_prints("A [-- B]", "A [\n    --\n    B\n]\n");
    }

    #[test]
    fn long_lines_break_at_the_outermost_fields() {
        let word = "a".repeat(40);
        assert_prints(
            &format!(r#"A {{ first: B("{word}", 1), second: C {{ text: "{word}" }}, third: 3 }}"#),
            &format!(
                r#"A {{
    first: B("{word}", 1),
    second: C {{ text: "{word}" }},
    third: 3,
}}
"#
            ),
        );
        assert_prints(
            &format!(r#"A {{ b: B("{word}", "{word}", "{word}") }}"#),
            &format!(
                r#"A {{
    b: B(
        "{word}",
        "{word}",
        "{word}",
    ),
}}
"#
            ),
        );
    }

    #[test]
    fn lines_stay_within_the_width() {
        for length in 80..100 {
            let text = format!(
                "A [B {{ c: D({}) }}]",
                "1".repeat(38) + ", " + &"x".repeat(length - 40)
            );
            let printed = parse(&text).to_text().unwrap();
            assert!(printed.lines().all(|line| line.len() <= 100), "{printed}");
            assert_eq!(parse(&printed), parse(&text));
        }
    }

    #[test]
    fn lists_print_like_unnamed_fields() {
        let word = "a".repeat(60);
        assert_prints(
            &format!(
                r#"A {{ b: [1,[],C(2),], c: ["{word}", "{word}"], d: [1 /* one */, /* no more */], }}"#
            ),
            &format!(
                r#"A {{
    b: [1, [], C(2)],
    c: [
        "{word}",
        "{word}",
    ],
    d: [
        1, /* one */ /* no more */
    ],
}}
"#
            ),
        );
    }

    #[test]
    fn floats_read_back_as_the_same_float() {
        for value in [
            0.0,
            -0.0,
            1.0,
            0.1,
            -2.5,
            1e15,
            1e16,
            1e-5,
            1e-7,
            1.0 / 3.0,
            0.1f32 as f64,
            f64::MAX,
            f64::MIN_POSITIVE,
            5e-324,
        ] {
            let printed = print_value(BsnValue::Float(value)).unwrap();
            let BsnEntry::FromTemplatePatch(BsnType {
                fields: BsnFields::UnnamedFields(values),
                ..
            }) = &parse(&printed).0.entries[0].node
            else {
                panic!("{printed}");
            };
            let BsnValue::Float(parsed) = values[0].node else {
                panic!("{printed}");
            };
            assert_eq!(parsed.to_bits(), value.to_bits(), "{printed}");
        }
    }

    #[test]
    fn strings_are_escaped() {
        assert_prints(
            r#"A("\" \\ \n \r \t \0 \x1b \x41 \q")"#,
            "A(\"\\\" \\\\ \\n \\r \\t \\0 \\x1b A \\\\q\")\n",
        );
    }

    #[test]
    fn variants_print_as_part_of_the_path() {
        let value = BsnType {
            variant: Some("Some".into()),
            ..BsnType::path(["Option"])
        };
        assert_eq!(
            print_entries(vec![BsnEntry::FromTemplatePatch(value)]).unwrap(),
            "Option::Some\n"
        );
    }

    #[test]
    fn scenes_without_a_text_form_are_errors() {
        assert_eq!(
            print_entries(vec![BsnEntry::Name("two words".into())]),
            Err(PrintError::InvalidIdent("two words".to_string()))
        );
        assert_eq!(
            print_entries(vec![BsnEntry::Name("true".into())]),
            Err(PrintError::InvalidIdent("true".to_string()))
        );
        assert_eq!(
            print_entries(vec![BsnEntry::FromTemplatePatch(BsnType::path(Vec::new()))]),
            Err(PrintError::EmptyPath)
        );
        assert_eq!(
            print_value(BsnValue::Float(f64::INFINITY)),
            Err(PrintError::NonFiniteFloat(f64::INFINITY))
        );
    }

    #[test]
    fn a_leading_colon_is_left_out_where_it_cannot_be_read() {
        let global = BsnType::path(Path {
            leading_colon: true,
            ..Path::from(["b", "B"])
        });
        let unit = BsnEntry::FromTemplatePatch(BsnType::path(["A"]));
        let entry = BsnEntry::FromTemplatePatch(global.clone());
        assert_eq!(
            print_value(BsnValue::Type(global.clone())).unwrap(),
            "A(b::B)\n"
        );
        assert_eq!(
            print_entries(vec![unit.clone(), entry.clone()]).unwrap(),
            "A\nb::B\n"
        );
        assert_eq!(
            print_entries(vec![entry, BsnEntry::Name("C".into()), unit]).unwrap(),
            "::b::B\n#C\nA\n"
        );
        assert_prints(
            "A(1) ::b::B [ ::c::C ] ::d::D",
            "A(1)\n::b::B [\n    ::c::C\n]\n::d::D\n",
        );
    }

    #[test]
    fn only_what_can_be_read_again_is_printed() {
        let nested = |levels: usize| {
            let mut entry = BsnEntry::FromTemplatePatch(BsnType::new(
                ["A"],
                BsnFields::UnnamedFields(vec![BsnValue::List(Vec::new()).into()]),
            ));
            for _ in 2..levels {
                let entries = vec![entry.into()];
                entry = BsnEntry::RelatedSceneList {
                    relationship_target_path: ["Children"].into(),
                    scene_list: BsnSceneList(BsnSceneListItems(vec![Bsn { entries }.into()])),
                };
            }
            BsnRoot(
                Bsn {
                    entries: vec![entry.into()],
                }
                .into(),
            )
        };
        let deepest = nested(MAX_NESTING);
        assert_eq!(deepest.0.nesting(), MAX_NESTING);
        assert_eq!(parse(&deepest.to_text().unwrap()), deepest);
        assert_eq!(nested(MAX_NESTING + 1).to_text(), Err(PrintError::TooDeep));
    }

    #[test]
    fn comments_print_where_they_belong() {
        assert_prints(
            r#"// top
            /* sun */ #Sun // name
            Light { // light
                color: Color(1, 2), // warm
                /* two
   lines */ range: 3 /* meters */,
                // more to come
            }
            Children [ // first
                A /* a */ -- // second
                B
                // end of second
                --
                C { /* nothing */ }
                -- // end
            ] // children
            Empty [ // no entities
            ]
            // bottom"#,
            r#"// top
/* sun */
#Sun // name
Light {
    // light
    color: Color(1, 2), // warm
    /* two
   lines */
    range: 3, /* meters */
    // more to come
}
Children [
    // first
    A /* a */
    --
    // second
    B
    // end of second
    --
    C {
        /* nothing */
    }
    // end
] // children
Empty [
    // no entities
]
// bottom
"#,
        );
        assert_prints("// only a comment", "// only a comment\n");
        assert_prints(
            "A(B(1, C(/* x */ 2)))",
            "A(\n    B(\n        1,\n        C(\n            /* x */\n            2,\n        ),\n    ),\n)\n",
        );
    }

    fn print_with_comments(value: BsnType, comments: Comments) -> Result<String, PrintError> {
        let entries = vec![Commented {
            node: BsnEntry::FromTemplatePatch(value),
            comments,
            location: None,
        }];
        BsnRoot(Bsn { entries }.into()).to_text()
    }

    #[test]
    fn inside_comments_of_a_type_without_fields_print_before_it() {
        let comments = Comments {
            inside: vec![Comment::Line(" kept".to_string())],
            ..Default::default()
        };
        assert_eq!(
            print_with_comments(BsnType::path(["A"]), comments).unwrap(),
            "// kept\nA\n"
        );
    }

    #[test]
    fn comments_that_would_not_read_back_are_errors() {
        let line = Comment::Line("a".to_string());
        for comments in [
            vec![Comment::Line("a\nb".to_string())],
            vec![Comment::Block("a */ b".to_string())],
            vec![Comment::Block("a /* b".to_string())],
            vec![line.clone(), line],
        ] {
            let comments = Comments {
                after: comments,
                ..Default::default()
            };
            assert!(matches!(
                print_with_comments(BsnType::path(["A"]), comments),
                Err(PrintError::InvalidComment(_))
            ));
        }
    }
}
