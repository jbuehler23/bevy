use crate::types::{
    Bsn, BsnEntry, BsnFields, BsnNamedField, BsnRoot, BsnScene, BsnSceneList, BsnType, BsnValue,
    Path,
};
use core::fmt::Write;
use thiserror::Error;

const MAX_WIDTH: usize = 100;

/// An error that occurs when printing something that BSN text cannot express.
#[derive(Error, Debug, Clone, PartialEq)]
pub enum PrintError {
    /// A name, field name or path segment is not an identifier.
    #[error("`{0}` is not a valid BSN identifier")]
    InvalidIdent(String),
    /// A path has no segments.
    #[error("A path must have at least one segment")]
    EmptyPath,
    /// A path starts with `::` in a value, or right after a type without fields.
    #[error("The path `::{0}` cannot start with `::` at its position")]
    LeadingColon(String),
    /// A float is infinite or not a number.
    #[error("{0} is not a finite number")]
    NonFiniteFloat(f64),
}

impl BsnRoot {
    /// Prints the scene as BSN text. A parsed scene prints as text that parses to an equal scene.
    ///
    /// A [`BsnType::variant`] is printed as the last segment of the type's path.
    pub fn to_text(&self) -> Result<String, PrintError> {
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
    /// Keeps everything on the current line. Items past [`MAX_WIDTH`] may be left out.
    single_line: bool,
}

impl Printer {
    fn bsn(&mut self, bsn: &Bsn) -> Result<(), PrintError> {
        let mut after_unit_type = false;
        for entry in &bsn.entries {
            self.new_line();
            if after_unit_type
                && let BsnEntry::FromTemplatePatch(BsnType { path, .. })
                | BsnEntry::RelatedSceneList {
                    relationship_target_path: path,
                    ..
                } = entry
            {
                reject_leading_colon(path)?;
            }
            self.entry(entry)?;
            after_unit_type = matches!(
                entry,
                BsnEntry::FromTemplatePatch(BsnType {
                    fields: BsnFields::Unit,
                    ..
                })
            );
        }
        Ok(())
    }

    fn entry(&mut self, entry: &BsnEntry) -> Result<(), PrintError> {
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
            BsnEntry::FromTemplatePatch(value) => self.bsn_type(value),
            BsnEntry::RelatedSceneList {
                relationship_target_path,
                scene_list,
            } => {
                self.path(relationship_target_path)?;
                self.text.push(' ');
                self.scene_list(scene_list)
            }
        }
    }

    fn scene_list(&mut self, scene_list: &BsnSceneList) -> Result<(), PrintError> {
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
        self.depth -= 1;
        if !scenes.is_empty() {
            self.new_line();
        }
        self.text.push(']');
        Ok(())
    }

    fn bsn_type(&mut self, value: &BsnType) -> Result<(), PrintError> {
        self.path(&value.path)?;
        if let Some(variant) = &value.variant {
            self.text.push_str("::");
            self.ident(&variant.0)?;
        }
        match &value.fields {
            BsnFields::NamedFields(fields) => {
                self.text.push(' ');
                self.items(['{', '}'], " ", fields, Self::named_field)
            }
            BsnFields::UnnamedFields(values) => self.items(['(', ')'], "", values, Self::value),
            BsnFields::Unit => Ok(()),
        }
    }

    fn named_field(&mut self, field: &BsnNamedField) -> Result<(), PrintError> {
        self.ident(&field.name)?;
        self.text.push_str(": ");
        self.value(&field.value)
    }

    fn value(&mut self, value: &BsnValue) -> Result<(), PrintError> {
        match value {
            BsnValue::Float(value) if !value.is_finite() => {
                return Err(PrintError::NonFiniteFloat(*value));
            }
            BsnValue::Float(value) => self.display(format_args!("{value:?}")),
            BsnValue::Int(value) => self.display(format_args!("{value}")),
            BsnValue::Bool(value) => self.display(format_args!("{value}")),
            BsnValue::String(value) => self.string(value),
            BsnValue::Type(value) => {
                reject_leading_colon(&value.path)?;
                self.bsn_type(value)?;
            }
        }
        Ok(())
    }

    /// Prints comma-separated items on the current line if they fit, otherwise each on its own line.
    fn items<T>(
        &mut self,
        [open, close]: [char; 2],
        padding: &str,
        items: &[T],
        print: fn(&mut Self, &T) -> Result<(), PrintError>,
    ) -> Result<(), PrintError> {
        self.text.push(open);
        if !items.is_empty() {
            let start = self.text.len();
            let was_single_line = core::mem::replace(&mut self.single_line, true);
            self.text.push_str(padding);
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    self.text.push_str(", ");
                }
                print(self, item)?;
                if self.column() > MAX_WIDTH {
                    break;
                }
            }
            self.text.push_str(padding);
            self.single_line = was_single_line;

            // Leaves room for the closing delimiter and a comma.
            if !self.single_line && self.column() + 2 > MAX_WIDTH {
                self.text.truncate(start);
                self.depth += 1;
                for item in items {
                    self.new_line();
                    print(self, item)?;
                    self.text.push(',');
                }
                self.depth -= 1;
                self.new_line();
            }
        }
        self.text.push(close);
        Ok(())
    }

    fn path(&mut self, path: &Path) -> Result<(), PrintError> {
        if path.segments.is_empty() {
            return Err(PrintError::EmptyPath);
        }
        for (index, segment) in path.segments.iter().enumerate() {
            if index > 0 || path.leading_colon {
                self.text.push_str("::");
            }
            self.ident(&segment.ident.0)?;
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

fn reject_leading_colon(path: &Path) -> Result<(), PrintError> {
    if path.leading_colon {
        return Err(PrintError::LeadingColon(path.to_type_path()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{
        parse_stream::ParseStream,
        print::PrintError,
        span::Span,
        types::{Bsn, BsnEntry, BsnFields, BsnRoot, BsnType, BsnValue, Path},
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
        BsnRoot(Bsn { entries }).to_text()
    }

    fn print_value(value: BsnValue) -> Result<String, PrintError> {
        print_entries(vec![BsnEntry::FromTemplatePatch(BsnType::new(
            ["A"],
            BsnFields::UnnamedFields(vec![value]),
        ))])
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
            }) = &parse(&printed).0.entries[0]
            else {
                panic!("{printed}");
            };
            let [BsnValue::Float(parsed)] = values[..] else {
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
        let global = BsnType::path(Path {
            leading_colon: true,
            ..Path::from(["b", "B"])
        });
        assert_eq!(
            print_value(BsnValue::Type(global.clone())),
            Err(PrintError::LeadingColon("b::B".to_string()))
        );
        assert_eq!(
            print_entries(vec![
                BsnEntry::FromTemplatePatch(BsnType::path(["A"])),
                BsnEntry::FromTemplatePatch(global),
            ]),
            Err(PrintError::LeadingColon("b::B".to_string()))
        );
    }
}
