use crate::span::Span;
use nom::{
    branch::alt,
    bytes::complete::{tag, tag_no_case, take_while, take_while1},
    character::complete::{alpha1, alphanumeric1, char, digit1, multispace0, one_of},
    combinator::{opt, recognize},
    multi::many0_count,
    sequence::{delimited, pair},
    IResult, Input, Parser,
};
use std::ops::Deref;
use thiserror::Error;

/// A BSN token.
#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    /// Boolean value: true, false.
    Bool(bool),
    /// Identifier: `Foo`, `bar`, `Baz12`, `FooBar`
    Ident(String),
    /// String literal: "hello world"
    StringLit(String),
    /// Integer: 1, 10, -10
    // TODO: distinguish UInt IInt, optional explicit size
    Int(i128),
    /// Floating point: 0.1, .1, 10.1
    Float(f64),
    /// Left bracket: [
    LBracket,
    /// Right bracket: ]
    RBracket,
    /// Left Paren: (
    LParen,
    /// Right Paren: )
    RParen,
    /// Left Brace: {
    LBrace,
    /// Right Brace: }
    RBrace,
    /// Left angle bracket: <
    LAngle,
    /// Right angle bracket: >
    RAngle,
    /// Comma: ,
    Comma,
    /// Double Colon: ::
    DoubleColon,
    /// Colon: :
    Colon,
    /// Double Minus: --
    DoubleMinus,
    /// Minus: -
    Minus,
    /// Hash: #
    Hash,
    /// At: @
    At,
    /// Line comment, without the slashes: // hello
    LineComment(String),
    /// Block comment, without the delimiters: /* hello */
    BlockComment(String),
}

impl Token {
    fn spanned<'a>(self, span: Span<'a>) -> SpannedToken<'a> {
        SpannedToken { span, token: self }
    }
}

/// A [`Token`] coupled with the [`Span`] that produced it.
#[derive(Debug, Clone)]
pub struct SpannedToken<'a> {
    /// A [`Token`].
    pub token: Token,
    /// The [`Span`] that produced the [`Token`].
    pub span: Span<'a>,
}

impl<'a> Deref for SpannedToken<'a> {
    type Target = Token;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.token
    }
}

fn lex_token(input: Span) -> IResult<Span, SpannedToken> {
    alt((
        lex_ident_or_bool,
        lex_string,
        lex_l_brace,
        lex_r_brace,
        lex_l_paren,
        lex_r_paren,
        lex_l_bracket,
        lex_r_bracket,
        lex_l_angle,
        lex_r_angle,
        lex_comma,
        lex_double_colon,
        lex_colon,
        lex_float,
        lex_int,
        lex_double_minus,
        lex_minus,
        lex_hash,
        lex_at,
        lex_line_comment,
        lex_block_comment,
    ))
    .parse(input)
}

fn lex_ident_or_bool(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, value) = recognize(pair(
        alt((alpha1, tag("_"))),
        many0_count(alt((alphanumeric1, tag("_")))),
    ))
    .parse(input)?;
    let token = match value.fragment {
        "true" => Token::Bool(true),
        "false" => Token::Bool(false),
        ident => Token::Ident(ident.to_owned()),
    };
    Ok((rest, token.spanned(value)))
}

fn lex_l_bracket(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, value) = tag("[")(input)?;
    Ok((rest, Token::LBracket.spanned(value)))
}

fn lex_r_bracket(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, value) = tag("]")(input)?;
    Ok((rest, Token::RBracket.spanned(value)))
}

fn lex_l_paren(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, value) = tag("(")(input)?;
    Ok((rest, Token::LParen.spanned(value)))
}

fn lex_r_paren(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, value) = tag(")")(input)?;
    Ok((rest, Token::RParen.spanned(value)))
}

fn lex_l_brace(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, value) = tag("{")(input)?;
    Ok((rest, Token::LBrace.spanned(value)))
}

fn lex_r_brace(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, value) = tag("}")(input)?;
    Ok((rest, Token::RBrace.spanned(value)))
}

fn lex_l_angle(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, value) = tag("<")(input)?;
    Ok((rest, Token::LAngle.spanned(value)))
}

fn lex_r_angle(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, value) = tag(">")(input)?;
    Ok((rest, Token::RAngle.spanned(value)))
}

fn lex_comma(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, value) = tag(",")(input)?;
    Ok((rest, Token::Comma.spanned(value)))
}

fn lex_colon(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, value) = tag(":")(input)?;
    Ok((rest, Token::Colon.spanned(value)))
}

fn lex_double_colon(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, value) = tag("::")(input)?;
    Ok((rest, Token::DoubleColon.spanned(value)))
}

fn lex_minus(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, value) = tag("-")(input)?;
    Ok((rest, Token::Minus.spanned(value)))
}

fn lex_double_minus(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, value) = tag("--")(input)?;
    Ok((rest, Token::DoubleMinus.spanned(value)))
}

fn lex_hash(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, value) = tag("#")(input)?;
    Ok((rest, Token::Hash.spanned(value)))
}

fn lex_at(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, value) = tag("@")(input)?;
    Ok((rest, Token::At.spanned(value)))
}

fn lex_line_comment(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, value) = recognize(pair(tag("//"), take_while(|c| c != '\n'))).parse(input)?;
    let text = value.fragment[2..].trim_end().to_owned();
    Ok((rest, Token::LineComment(text).spanned(value)))
}

fn lex_block_comment(input: Span) -> IResult<Span, SpannedToken> {
    let (mut rest, _) = tag("/*")(input.clone())?;
    let mut depth = 1;
    while depth > 0 {
        let (after_text, _) = take_while(|c| c != '*' && c != '/')(rest)?;
        let (after_delimiter, delimiter) =
            alt((tag("*/"), tag("/*"), tag("*"), tag("/"))).parse(after_text)?;
        match delimiter.fragment {
            "*/" => depth -= 1,
            "/*" => depth += 1,
            _ => {}
        }
        rest = after_delimiter;
    }
    let value = Input::take(&input, rest.offset - input.offset);
    let text = value.fragment[2..value.len() - 2].to_owned();
    Ok((rest, Token::BlockComment(text).spanned(value)))
}

fn lex_int(input: Span) -> IResult<Span, SpannedToken> {
    let start = input.clone();
    let (rest, (sign, radix_prefix, digits)) = (
        opt(alt((tag("+"), tag("-")))),
        opt(tag_no_case("0x")),
        alt((
            take_while1(|c: char| c.is_ascii_hexdigit()),
            take_while1(|c: char| c.is_ascii_digit()),
        )),
    )
        .parse(input.clone())?;

    let is_hex = radix_prefix.is_some();
    let is_negative = sign.map(|s| s.fragment) == Some("-");
    let radix = if is_hex { 16 } else { 10 };

    // Make sure decimal numbers have no hex digits.
    if !is_hex
        && digits
            .fragment
            .chars()
            .any(|c| c.is_ascii_hexdigit() && !c.is_ascii_digit())
    {
        return Err(nom::Err::Error(nom::error::Error::new(
            input,
            nom::error::ErrorKind::Digit,
        )));
    }

    let int_span = Input::take(&start, (digits.offset - start.offset) + digits.len());
    let integer = if is_negative {
        i128::from_str_radix(&format!("-{}", digits.fragment), radix)
    } else {
        i128::from_str_radix(digits.fragment, radix)
    };
    match integer {
        Ok(integer) => Ok((rest, Token::Int(integer).spanned(int_span))),
        Err(_) => Err(nom::Err::Error(nom::error::Error::new(
            input,
            nom::error::ErrorKind::Digit,
        ))),
    }
}

/// Whether a digit in front of the exponent of a number is not zero.
fn has_nonzero_digit(number: &str) -> bool {
    number
        .split(['e', 'E'])
        .next()
        .is_some_and(|digits| digits.contains(|digit| matches!(digit, '1'..='9')))
}

fn lex_float(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, raw) = recognize((
        opt(one_of("+-")),
        alt((
            recognize((opt(digit1), char('.'), opt(digit1), opt(lex_exponent))),
            recognize((digit1, lex_exponent)),
        )),
    ))
    .parse(input.clone())?;

    // `.` isn't a valid number.
    if raw.fragment == "." {
        return Err(nom::Err::Error(nom::error::Error::new(
            input,
            nom::error::ErrorKind::Float,
        )));
    }

    match raw.fragment.parse::<f64>() {
        Ok(value) if value.is_finite() && (value != 0.0 || !has_nonzero_digit(raw.fragment)) => {
            Ok((rest, Token::Float(value).spanned(raw)))
        }
        Ok(_) => Err(nom::Err::Failure(nom::error::Error::new(
            input,
            nom::error::ErrorKind::Float,
        ))),
        Err(_) => Err(nom::Err::Error(nom::error::Error::new(
            input,
            nom::error::ErrorKind::Float,
        ))),
    }
}

fn lex_exponent(input: Span) -> IResult<Span, Span> {
    recognize((one_of("eE"), opt(one_of("+-")), digit1)).parse(input)
}

fn lex_whitespace(input: Span) -> IResult<Span, ()> {
    let (rest, _) = multispace0(input)?;
    Ok((rest, ()))
}

fn lex_string(input: Span) -> IResult<Span, SpannedToken> {
    let (rest, value) = delimited(char('"'), string_body, char('"')).parse(input.clone())?;
    let span = Input::take(&input, rest.offset - input.offset);
    return Ok((rest, Token::StringLit(value).spanned(span)));

    fn string_body(mut input: Span) -> IResult<Span, String> {
        let mut out = String::new();
        loop {
            let (rest, chunk) = take_while(|c: char| c != '\\' && c != '"')(input)?;
            out.push_str(chunk.fragment);
            input = rest;

            if input.starts_with('"') || input.is_empty() {
                break;
            }

            let (rest, _) = char('\\')(input)?;
            if rest.is_empty() {
                out.push('\\');
                input = rest;
                break;
            }
            let esc_char = rest.chars().next().unwrap();
            let rest = rest.take_from(esc_char.len_utf8());
            match esc_char {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '0' => out.push('\0'),
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                'x' => {
                    if let Some(hex) = rest.get(..2)
                        && let Ok(byte) = u8::from_str_radix(hex, 16)
                    {
                        out.push(byte as char);
                        input = rest.take_from(2);
                        continue;
                    }
                    out.push('\\');
                    out.push('x');
                    input = rest;
                    continue;
                }
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
            input = rest;
        }

        Ok((input, out))
    }
}

/// An error that occurs when lexing BSN.
#[derive(Error, Debug)]
pub enum LexError {
    /// Occurs when an unexpected character is encountered during lexing.
    #[error("Unexpected character: {character}. Line {line}, column {column}")]
    UnexpectedChar {
        /// The unexpected character.
        character: char,
        /// The line of the character. Starts at 1.
        line: u32,
        /// The column of the character. Starts at 1.
        column: u32,
    },
}

impl<'a> Iterator for Span<'a> {
    type Item = Result<SpannedToken<'a>, LexError>;

    fn next(&mut self) -> Option<Self::Item> {
        let (rest, _) = lex_whitespace(self.clone()).unwrap();
        *self = rest;
        if self.fragment.is_empty() {
            return None;
        }

        let start = self.clone();
        match lex_token(start.clone()) {
            Ok((rest, token)) => {
                *self = rest;
                Some(Ok(token))
            }
            Err(_) => Some(Err(LexError::UnexpectedChar {
                character: start.fragment.chars().next().unwrap(),
                line: start.line,
                column: start.column,
            })),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::lex::{Span, Token};

    #[test]
    fn lex() {
        let results = Span::from(
            r#"true false Foo foo_bar1 Foo2Bar { }
            ( ) [ ] :: : , # @ 1 10 0.1 1.0 10.1
            "hello" "a \" \t"
            - --
            "#,
        )
        .lex_all()
        .unwrap();
        assert_eq!(
            results,
            vec![
                Token::Bool(true),
                Token::Bool(false),
                Token::Ident("Foo".to_string()),
                Token::Ident("foo_bar1".to_string()),
                Token::Ident("Foo2Bar".to_string()),
                Token::LBrace,
                Token::RBrace,
                Token::LParen,
                Token::RParen,
                Token::LBracket,
                Token::RBracket,
                Token::DoubleColon,
                Token::Colon,
                Token::Comma,
                Token::Hash,
                Token::At,
                Token::Int(1),
                Token::Int(10),
                Token::Float(0.1),
                Token::Float(1.0),
                Token::Float(10.1),
                Token::StringLit("hello".to_string()),
                Token::StringLit("a \" \t".to_string()),
                Token::Minus,
                Token::DoubleMinus,
            ]
        );
    }

    #[test]
    fn comments() {
        assert_eq!(
            Span::from("a//b /* c \r\n/* d // */ e /**/ /*/* f */ * / */ \"//g\" //")
                .lex_all()
                .unwrap(),
            vec![
                Token::Ident("a".to_string()),
                Token::LineComment("b /* c".to_string()),
                Token::BlockComment(" d // ".to_string()),
                Token::Ident("e".to_string()),
                Token::BlockComment(String::new()),
                Token::BlockComment("/* f */ * / ".to_string()),
                Token::StringLit("//g".to_string()),
                Token::LineComment(String::new()),
            ]
        );
    }

    #[test]
    fn unfinished_comments_are_rejected() {
        for text in ["/", "/*", "/*/", "/* /* */"] {
            assert!(Span::from(text).lex_all().is_err());
        }
    }

    #[test]
    fn incomplete_hex_escape_before_a_wide_character() {
        assert_eq!(
            Span::from("\"\\xa\u{e9}\"").lex_all().unwrap(),
            vec![Token::StringLit("\\xa\u{e9}".to_string())]
        );
    }

    #[test]
    fn negative_numbers() {
        assert_eq!(
            Span::from("-10 -0.5 -.5 -0x10 -- -1 --1 - 1 0")
                .lex_all()
                .unwrap(),
            vec![
                Token::Int(-10),
                Token::Float(-0.5),
                Token::Float(-0.5),
                Token::Int(-16),
                Token::DoubleMinus,
                Token::Int(-1),
                Token::DoubleMinus,
                Token::Int(1),
                Token::Minus,
                Token::Int(1),
                Token::Int(0),
            ]
        );
    }

    #[test]
    fn smallest_integer() {
        assert_eq!(
            Span::from(i128::MIN.to_string().as_str())
                .lex_all()
                .unwrap(),
            vec![Token::Int(i128::MIN)]
        );
    }

    #[test]
    fn numbers_and_signs_at_the_end_of_input() {
        assert_eq!(Span::from("-").lex_all().unwrap(), vec![Token::Minus]);
        assert_eq!(Span::from("0").lex_all().unwrap(), vec![Token::Int(0)]);
        assert_eq!(Span::from("-0").lex_all().unwrap(), vec![Token::Int(0)]);
    }

    #[test]
    fn exponents() {
        assert_eq!(
            Span::from("1e5 2E-3 1.5e+2 -1e5 0x1e5").lex_all().unwrap(),
            vec![
                Token::Float(1e5),
                Token::Float(2e-3),
                Token::Float(1.5e2),
                Token::Float(-1e5),
                Token::Int(0x1e5),
            ]
        );
    }

    #[test]
    fn floats_out_of_range_are_rejected() {
        assert!(Span::from("1e999").lex_all().is_err());
        assert!(Span::from("1.0e999").lex_all().is_err());
        assert!(Span::from("1.0e-999").lex_all().is_err());
        assert_eq!(
            Span::from("0.0e-999 -0.0").lex_all().unwrap(),
            vec![Token::Float(0.0), Token::Float(-0.0)]
        );
    }

    #[test]
    fn identifiers_that_start_with_a_bool() {
        assert_eq!(
            Span::from("true trueish falsey::Foo false")
                .lex_all()
                .unwrap(),
            vec![
                Token::Bool(true),
                Token::Ident("trueish".to_string()),
                Token::Ident("falsey".to_string()),
                Token::DoubleColon,
                Token::Ident("Foo".to_string()),
                Token::Bool(false),
            ]
        );
    }
}
