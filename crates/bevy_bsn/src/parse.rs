use crate::{
    parse_stream::{Parse, ParseError, ParseStream},
    types::{
        Bool, Colon, Comma, DoubleColon, DoubleMinus, Float, Hash, Ident, Int, LBrace, LBracket,
        LParen, RBrace, RBracket, RParen, StringLit,
    },
    types::{
        Bsn, BsnEntry, BsnFields, BsnNamedField, BsnRoot, BsnScene, BsnSceneList,
        BsnSceneListItems, BsnType, BsnValue, Comment, Commented, Comments, Path, PathSegment,
    },
};

/// Parses an item and the comments that belong to it, up to the end of its line.
fn parse_item<T: Parse>(input: &mut ParseStream) -> Result<Commented<T>, ParseError> {
    let start = input.position();
    let mut before = input.take_comments(start..start + 1);
    let location = input.location();
    let node = input.parse::<T>()?;
    let end = input.position();
    let inside = if input.is_after_closing_delimiter() {
        input.take_comments(end - 1..end)
    } else {
        Vec::new()
    };
    before.extend(input.take_comments(start + 1..end));
    let after = input.take_line_end_comments();
    Ok(Commented {
        node,
        comments: Comments {
            before,
            inside,
            after,
        },
        location,
    })
}

fn parse_comma_separated<T: Parse>(
    input: &mut ParseStream,
) -> Result<Vec<Commented<T>>, ParseError> {
    let mut items = Vec::new();
    while !input.is_empty_or_closing_delimiter() {
        let mut item = parse_item::<T>(input)?;
        if input.is_empty_or_closing_delimiter() {
            items.push(item);
            break;
        }
        let comma = input.position();
        input.parse::<Comma>()?;
        item.comments
            .before
            .extend(input.take_comments(comma..comma + 1));
        if !matches!(item.comments.after.last(), Some(Comment::Line(_))) {
            item.comments.after.extend(input.take_line_end_comments());
        }
        items.push(item);
    }
    Ok(items)
}

fn parse_scene(input: &mut ParseStream) -> Result<Commented<Bsn>, ParseError> {
    let start = input.position();
    let mut before = input.take_comments(start..start + 1);
    let location = input.location();
    let mut node = input.parse::<Bsn>()?;
    if let Some(first) = node.entries.first_mut() {
        before.append(&mut first.comments.before);
    }
    let end = input.position();
    let inside = input.take_comments(end..end + 1);
    Ok(Commented {
        node,
        comments: Comments {
            before,
            inside,
            after: Vec::new(),
        },
        location,
    })
}

impl Parse for BsnRoot {
    fn parse<'a>(input: &mut ParseStream<'a>) -> Result<Self, ParseError> {
        let bsn = parse_scene(input)?;
        match input.next_token()? {
            Some(token) => Err(ParseError::UnexpectedToken(token.into())),
            None => Ok(BsnRoot(bsn)),
        }
    }
}

impl Parse for Bsn {
    fn parse<'a>(input: &mut ParseStream<'a>) -> Result<Self, ParseError> {
        let mut entries = Vec::new();
        while !(input.is_empty_or_closing_delimiter() || input.peek::<DoubleMinus>()) {
            entries.push(parse_item(input)?);
        }
        Ok(Bsn { entries })
    }
}

impl Parse for BsnEntry {
    fn parse<'a>(input: &mut ParseStream<'a>) -> Result<Self, ParseError> {
        Ok(if input.peek::<Hash>() {
            let _ = input.parse::<Hash>()?;
            let ident = input.parse::<Ident>()?;
            BsnEntry::Name(ident)
        } else if input.peek::<Colon>() {
            let _ = input.parse::<Colon>();
            let path = input.parse::<StringLit>()?;
            BsnEntry::CachedScene(BsnScene::Asset(path))
        } else {
            let path = input.parse::<Path>()?;
            if input.peek::<LBracket>() {
                let scene_list = input.parse::<BsnSceneList>()?;
                BsnEntry::RelatedSceneList {
                    relationship_target_path: path,
                    scene_list,
                }
            } else {
                BsnEntry::FromTemplatePatch(BsnType {
                    path,
                    variant: None,
                    fields: input.parse::<BsnFields>()?,
                })
            }
        })
    }
}

impl Parse for BsnType {
    fn parse<'a>(input: &mut ParseStream<'a>) -> Result<Self, ParseError> {
        let path = input.parse::<Path>()?;
        let fields = input.parse::<BsnFields>()?;
        Ok(BsnType {
            path,
            variant: None,
            fields,
        })
    }
}

impl Parse for BsnFields {
    fn parse<'a>(input: &mut ParseStream<'a>) -> Result<Self, ParseError> {
        Ok(if input.peek::<LBrace>() {
            BsnFields::NamedFields(input.delimited::<LBrace, RBrace, _>(parse_comma_separated)?)
        } else if input.peek::<LParen>() {
            BsnFields::UnnamedFields(input.delimited::<LParen, RParen, _>(parse_comma_separated)?)
        } else {
            BsnFields::Unit
        })
    }
}

impl Parse for BsnNamedField {
    fn parse<'a>(input: &mut ParseStream<'a>) -> Result<Self, ParseError> {
        let name = input.parse::<Ident>()?;
        let _ = input.parse::<Colon>()?;
        let value = input.parse::<BsnValue>()?;
        Ok(BsnNamedField {
            name: name.0,
            value,
        })
    }
}

impl Parse for BsnValue {
    fn parse<'a>(input: &mut ParseStream<'a>) -> Result<Self, ParseError> {
        Ok(if input.peek::<Float>() {
            let value = input.parse::<Float>()?;
            BsnValue::Float(value.0)
        } else if input.peek::<Int>() {
            let value = input.parse::<Int>()?;
            BsnValue::Int(value.0)
        } else if input.peek::<StringLit>() {
            let value = input.parse::<StringLit>()?;
            BsnValue::String(value.0)
        } else if input.peek::<Bool>() {
            let value = input.parse::<Bool>()?;
            BsnValue::Bool(value.0)
        } else if input.peek::<Ident>() {
            let value = input.parse::<BsnType>()?;
            BsnValue::Type(value)
        } else if input.peek::<LBracket>() {
            BsnValue::List(input.delimited::<LBracket, RBracket, _>(parse_comma_separated)?)
        } else {
            return Err(input.error("Expected a value type"));
        })
    }
}

impl Parse for BsnSceneList {
    fn parse<'a>(input: &mut ParseStream<'a>) -> Result<Self, ParseError> {
        let items = input.bracketed::<BsnSceneListItems>()?;
        Ok(BsnSceneList(items))
    }
}

impl Parse for BsnSceneListItems {
    fn parse<'a>(input: &mut ParseStream<'a>) -> Result<Self, ParseError> {
        let mut scenes = Vec::<Commented<Bsn>>::new();
        while !input.is_empty_or_closing_delimiter() {
            scenes.push(parse_scene(input)?);
            if input.is_empty_or_closing_delimiter() {
                break;
            }
            input.parse::<DoubleMinus>()?;
        }
        if let Some(last) = scenes.last_mut() {
            let end = input.position();
            let comments = input.take_comments(end..end + 1);
            if last.entries.is_empty() {
                last.comments.before.extend(comments);
            } else {
                last.comments.inside.extend(comments);
            }
        }

        Ok(BsnSceneListItems(scenes))
    }
}

impl Parse for Path {
    fn parse<'a>(input: &mut ParseStream<'a>) -> Result<Self, ParseError> {
        let leading_colon = if input.peek::<DoubleColon>() {
            let _ = input.parse::<DoubleColon>()?;
            true
        } else {
            false
        };
        let mut segments = Vec::new();
        segments.push(input.parse::<PathSegment>()?);
        while input.peek::<DoubleColon>() {
            let _ = input.parse::<DoubleColon>()?;
            segments.push(input.parse::<PathSegment>()?);
        }
        Ok(Path {
            leading_colon,
            segments,
        })
    }
}

impl Parse for PathSegment {
    fn parse<'a>(input: &mut ParseStream<'a>) -> Result<Self, ParseError> {
        let ident = input.parse::<Ident>()?;
        Ok(PathSegment { ident })
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        parse_stream::{ParseStream, MAX_NESTING},
        span::Span,
        types::{
            Bsn, BsnEntry, BsnFields, BsnNamedField, BsnRoot, BsnScene, BsnSceneList,
            BsnSceneListItems, BsnType, BsnValue, Comment, Commented, Comments, Location, Path,
            StringLit,
        },
    };

    fn parse_error(text: &str) -> String {
        ParseStream::from(Span::from(text))
            .parse::<BsnRoot>()
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn errors_name_the_line_and_column() {
        assert_eq!(
            parse_error("A\nB { a: , }"),
            "Expected a value type. Line 2, column 8: ,"
        );
        assert_eq!(
            parse_error("A {\n    b 1\n}"),
            "Unexpected Token Int(1). Line 2, column 7: 1"
        );
        assert_eq!(
            parse_error("A(\"\u{e9}\", $)"),
            "Unexpected character: $. Line 1, column 8"
        );
    }

    #[test]
    fn input_after_the_scene_is_an_error() {
        assert_eq!(
            parse_error("A\n] B"),
            "Unexpected Token RBracket. Line 2, column 1: ]"
        );
        assert_eq!(
            parse_error("A -- B"),
            "Unexpected Token DoubleMinus. Line 1, column 3: --"
        );
        assert_eq!(
            parse_error("A\n$ B"),
            "Unexpected character: $. Line 2, column 1"
        );
    }

    #[test]
    fn deep_input_is_an_error() {
        for (open, close) in [("A [", "]"), ("A { a: ", "}"), ("A(", ")")] {
            let nested = |levels: usize| {
                let inside = if open == "A { a: " { "A" } else { "" };
                format!("{}{inside}{}", open.repeat(levels), close.repeat(levels))
            };
            ParseStream::from(Span::from(nested(MAX_NESTING).as_str()))
                .parse::<BsnRoot>()
                .unwrap();
            let column = open.len() * MAX_NESTING + open.trim_end_matches(" a: ").len();
            for levels in [MAX_NESTING + 1, 100_000] {
                assert_eq!(
                    parse_error(&nested(levels)),
                    format!(
                        "Input is nested more than {MAX_NESTING} levels deep. Line 1, column {column}: {}",
                        &open.trim_start_matches(['A', ' '])[..1]
                    )
                );
            }
        }
    }

    #[test]
    fn byte_order_marks_are_skipped() {
        assert_eq!(parse("\u{feff}A(1)"), parse("A(1)"));
        assert_eq!(
            parse_error("\u{feff}A\n]"),
            "Unexpected Token RBracket. Line 2, column 1: ]"
        );
    }

    #[test]
    fn parse_bsn() {
        let mut input = ParseStream::from(Span::from(
            r#"
#A
:"inherited.bsn"
bevy_transform::Transform { x: 1.0 }
Children [
    bevy_transform::Transform
    Foo { nested: Bar { value: 1 } }
    Marker
    Score(0, 1)
    --
    #B
    Marker
    Children [
        #C
    ]
]
"#,
        ));
        let bsn_root = input.parse::<BsnRoot>().unwrap();
        assert_eq!(
            bsn_root,
            BsnRoot(
                Bsn {
                    entries: vec![
                        BsnEntry::Name("A".into()).into(),
                        BsnEntry::CachedScene(BsnScene::Asset(StringLit("inherited.bsn".into())))
                            .into(),
                        BsnEntry::FromTemplatePatch(BsnType::new(
                            ["bevy_transform", "Transform"],
                            BsnFields::NamedFields(vec![BsnNamedField::new(
                                "x",
                                BsnValue::Float(1.0)
                            )
                            .into()])
                        ))
                        .into(),
                        BsnEntry::RelatedSceneList {
                            relationship_target_path: Path::from(["Children"]),
                            scene_list: BsnSceneList(BsnSceneListItems(vec![
                                Bsn {
                                    entries: vec![
                                        BsnEntry::FromTemplatePatch(BsnType::path([
                                            "bevy_transform",
                                            "Transform"
                                        ]))
                                        .into(),
                                        BsnEntry::FromTemplatePatch(BsnType::new(
                                            ["Foo"],
                                            BsnFields::NamedFields(vec![BsnNamedField::new(
                                                "nested",
                                                BsnValue::Type(BsnType::new(
                                                    ["Bar"],
                                                    BsnFields::NamedFields(vec![
                                                        BsnNamedField::new(
                                                            "value",
                                                            BsnValue::Int(1)
                                                        )
                                                        .into()
                                                    ])
                                                ))
                                            )
                                            .into()])
                                        ))
                                        .into(),
                                        BsnEntry::FromTemplatePatch(BsnType::path(["Marker"]))
                                            .into(),
                                        BsnEntry::FromTemplatePatch(BsnType::new(
                                            ["Score"],
                                            BsnFields::UnnamedFields(vec![
                                                BsnValue::Int(0).into(),
                                                BsnValue::Int(1).into()
                                            ])
                                        ))
                                        .into()
                                    ]
                                }
                                .into(),
                                Bsn {
                                    entries: vec![
                                        BsnEntry::Name("B".into()).into(),
                                        BsnEntry::FromTemplatePatch(BsnType::path(["Marker"]))
                                            .into(),
                                        BsnEntry::RelatedSceneList {
                                            relationship_target_path: Path::from(["Children"]),
                                            scene_list: BsnSceneList(BsnSceneListItems(vec![
                                                Bsn {
                                                    entries: vec![BsnEntry::Name("C".into()).into()]
                                                }
                                                .into()
                                            ]))
                                        }
                                        .into()
                                    ]
                                }
                                .into()
                            ]))
                        }
                        .into()
                    ]
                }
                .into()
            )
        );
    }

    fn parse(text: &str) -> BsnRoot {
        ParseStream::from(Span::from(text))
            .parse::<BsnRoot>()
            .unwrap()
    }

    fn block(text: &str) -> Vec<Comment> {
        text.chars()
            .map(|c| Comment::Block(c.to_string()))
            .collect()
    }

    fn comments(before: &str, inside: &str, after: &str) -> Comments {
        Comments {
            before: block(before),
            inside: block(inside),
            after: block(after),
        }
    }

    fn unnamed_fields(root: &BsnRoot) -> &[Commented<BsnValue>] {
        match &root.0.entries[0].node {
            BsnEntry::FromTemplatePatch(BsnType {
                fields: BsnFields::UnnamedFields(values),
                ..
            }) => values,
            entry => panic!("{entry:?}"),
        }
    }

    #[test]
    fn lists() {
        let root = parse(r#"A([], [1, -2.5,], [["a"], B { c: [true] }, [ /*a*/ ]])"#);
        let values = unnamed_fields(&root);
        assert_eq!(values[0].node, BsnValue::List(Vec::new()));
        assert_eq!(
            values[1].node,
            BsnValue::List(vec![BsnValue::Int(1).into(), BsnValue::Float(-2.5).into()])
        );
        assert_eq!(
            values[2].node,
            BsnValue::List(vec![
                BsnValue::List(vec![BsnValue::String("a".into()).into()]).into(),
                BsnValue::Type(BsnType::new(
                    ["B"],
                    BsnFields::NamedFields(vec![BsnNamedField::new(
                        "c",
                        BsnValue::List(vec![BsnValue::Bool(true).into()])
                    )
                    .into()])
                ))
                .into(),
                Commented {
                    node: BsnValue::List(Vec::new()),
                    comments: comments("", "a", ""),
                    location: None,
                },
            ])
        );
    }

    #[test]
    fn brackets_after_a_path_are_related_entities_only_in_a_scene() {
        let root = parse("Children [ A([B]) ]");
        assert!(matches!(
            root.0.entries[0].node,
            BsnEntry::RelatedSceneList { .. }
        ));
        assert_eq!(
            parse_error("A { b: Children [ C ] }"),
            "Unexpected Token LBracket. Line 1, column 17: ["
        );
        assert_eq!(
            parse_error("A([1 -- 2])"),
            "Unexpected Token DoubleMinus. Line 1, column 6: --"
        );
    }

    #[test]
    fn comments_belong_to_the_entry_they_touch() {
        let root = parse("/*a*/ /*b*/ A /*c*/\n/*d*/ /*e*/\nB /*f*/ C {/*g*/} /*h*/\n\n/*i*/");
        assert_eq!(root.0.comments, comments("ab", "i", ""));
        assert_eq!(root.0.entries[0].comments, comments("", "", "c"));
        assert_eq!(root.0.entries[1].comments, comments("de", "", ""));
        assert_eq!(root.0.entries[2].comments, comments("f", "g", "h"));
    }

    #[test]
    fn comments_belong_to_the_value_they_touch() {
        let root = parse(
            "A(/*a*/ 1 /*b*/, /*c*/ 2, /*d*/ // e\n 3 /*f*/, /*g*/\n /*h*/ B() /*i*/, /*j*/)",
        );
        let values = unnamed_fields(&root);
        assert_eq!(values[0].comments, comments("a", "", "b"));
        assert_eq!(values[1].comments.before, block("c"));
        assert_eq!(
            values[1].comments.after,
            [Comment::Block("d".into()), Comment::Line(" e".into())]
        );
        assert_eq!(values[2].comments, comments("", "", "fg"));
        assert_eq!(values[3].comments, comments("h", "", "ij"));
        assert!(root.0.entries[0].comments.is_empty());
    }

    #[test]
    fn comments_in_the_middle_of_an_item_move_in_front_of_it() {
        let root = parse(
            "#N a /*a*/ :: /*b*/ B /*c*/ { /*d*/ x /*e*/ : /*f*/ C /*g*/ ( /*h*/ ) \n /*i*/ , }",
        );
        assert_eq!(root.0.comments, comments("", "", ""));
        let entry = &root.0.entries[1];
        assert_eq!(entry.comments, comments("abc", "", ""));
        let BsnEntry::FromTemplatePatch(BsnType {
            fields: BsnFields::NamedFields(fields),
            ..
        }) = &entry.node
        else {
            panic!("{entry:?}");
        };
        assert_eq!(fields[0].comments, comments("defgi", "h", ""));
    }

    #[test]
    fn comments_belong_to_the_child_they_touch() {
        let root = parse(
            "A [/*a*/ B /*b*/ -- /*c*/ C\n/*d*/\n--\n/*e*/ D -- /*f*/ ] B [/*g*/] C [ -- /*h*/ ]",
        );
        let scenes = |index: usize| match &root.0.entries[index].node {
            BsnEntry::RelatedSceneList { scene_list, .. } => &scene_list.0 .0,
            entry => panic!("{entry:?}"),
        };
        assert_eq!(scenes(0)[0].comments, comments("a", "", ""));
        assert_eq!(scenes(0)[0].entries[0].comments, comments("", "", "b"));
        assert_eq!(scenes(0)[1].comments, comments("c", "d", ""));
        assert_eq!(scenes(0)[2].comments, comments("e", "f", ""));
        assert!(root.0.entries[0].comments.is_empty());
        assert_eq!(root.0.entries[1].comments, comments("", "g", ""));
        assert_eq!(scenes(2)[0].comments, comments("h", "", ""));
    }

    #[test]
    fn parts_have_locations() {
        let root =
            parse("// a\nA {\n    b: 1, /*c*/ d: [\"\u{e9}\", 2],\n}\nChildren [\n    #E\n]");
        let location = |line, column| Some(Location { line, column });
        assert_eq!(root.0.location, location(2, 1));
        assert_eq!(root.0.entries[0].location, location(2, 1));
        let BsnEntry::FromTemplatePatch(BsnType {
            fields: BsnFields::NamedFields(fields),
            ..
        }) = &root.0.entries[0].node
        else {
            panic!("{root:?}");
        };
        assert_eq!(fields[0].location, location(3, 5));
        assert_eq!(fields[1].location, location(3, 17));
        let BsnValue::List(items) = &fields[1].value else {
            panic!("{fields:?}");
        };
        assert_eq!(items[1].location, location(3, 26));
        let BsnEntry::RelatedSceneList { scene_list, .. } = &root.0.entries[1].node else {
            panic!("{root:?}");
        };
        assert_eq!(scene_list.0 .0[0].location, location(6, 5));
    }
}
