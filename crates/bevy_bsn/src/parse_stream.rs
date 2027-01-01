use crate::{
    lex::{LexError, SpannedToken, Token},
    span::{OwnedSpan, Span},
    types::{Comment, LBrace, LBracket, LParen, Location, RBrace, RBracket, RParen},
};
use alloc::collections::VecDeque;
use core::{fmt::Display, ops::Range};
use thiserror::Error;

/// An error that occurs while parsing BSN.
#[derive(Error)]
pub enum ParseError {
    /// A lex error.
    #[error(transparent)]
    LexError(LexError),
    /// Occurs when an unexpected token is encountered.
    #[error("{}", .0.span.as_span().message(&format!("Unexpected Token {:?}", .0.token)))]
    UnexpectedToken(OwnedSpannedToken),
    /// Occurs when the end of input was reached unexpectedly
    #[error("Unexpected end of input.")]
    EndOfInput,
    /// An error that occurred for a given spanned token.
    #[error("{}", .token.span.as_span().message(.message))]
    SpannedMessage {
        /// The message. This should provide helpful user-facing context for the error.
        message: String,
        /// The spanned token that produced the error.
        token: OwnedSpannedToken,
    },
    /// A span-less error occurred. Prefer [`ParseError::SpannedMessage`] when possible.
    #[error("{0}")]
    Message(String),
}

/// A [`Token`] coupled with the [`Span`] that produced it.
#[derive(Debug, Clone)]
pub struct OwnedSpannedToken {
    /// A [`Token`].
    pub token: Token,
    /// The [`Span`] that produced the [`Token`].
    pub span: OwnedSpan,
}

impl<'a> From<SpannedToken<'a>> for OwnedSpannedToken {
    fn from(value: SpannedToken<'a>) -> Self {
        Self {
            token: value.token,
            span: value.span.into(),
        }
    }
}

impl std::fmt::Debug for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Display::fmt(self, f)
    }
}
impl From<LexError> for ParseError {
    fn from(value: LexError) -> Self {
        Self::LexError(value)
    }
}

/// The number of brackets, braces, parentheses and angle brackets that can be open at once. Deeper input is an error, as the code that
/// handles scenes is recursive.
pub const MAX_NESTING: usize = 48;

/// A peek-able stream of tokens to be parsed. Comments are collected on the side.
pub struct ParseStream<'a> {
    span: Span<'a>,
    peek_buffer: VecDeque<Result<SpannedToken<'a>, LexError>>,
    comments: Vec<StreamComment>,
    /// The number of tokens taken from the stream.
    position: usize,
    /// The line on which the last token taken from the stream ends.
    line: u32,
    /// Whether the last token taken from the stream is a closing delimiter.
    after_closing_delimiter: bool,
    /// The number of delimiters that are open.
    nesting: usize,
}

/// A comment that has not been given to a part of the scene yet.
struct StreamComment {
    comment: Comment,
    /// The position of the token that follows the comment.
    position: usize,
    first_line: u32,
    last_line: u32,
}

impl<'a> From<Span<'a>> for ParseStream<'a> {
    fn from(mut value: Span<'a>) -> Self {
        if let Some(rest) = value.fragment.strip_prefix('\u{feff}') {
            value.offset += value.fragment.len() - rest.len();
            value.fragment = rest;
        }
        Self {
            peek_buffer: VecDeque::new(),
            comments: Vec::new(),
            position: 0,
            line: value.line,
            after_closing_delimiter: false,
            nesting: 0,
            span: value,
        }
    }
}

impl<'a> ParseStream<'a> {
    /// Try to parse the given type `P`.
    pub fn parse<P: Parse>(&mut self) -> Result<P, ParseError> {
        P::parse(self)
    }

    /// Keeps the given type `P`. Returns true if it is present. Otherwise returns false.
    pub fn peek<P: Peek>(&mut self) -> bool {
        P::peek(self)
    }

    /// Returns true if the parse stream is empty (no more tokens). Input that cannot be lexed is not empty.
    pub fn is_empty(&mut self) -> bool {
        self.peek_token();
        self.peek_buffer.is_empty()
    }

    /// Returns true if the parse stream is empty or [`Token::RBracket`], [`Token::RParen`], or [`Token::RBrace`]
    /// are present.
    pub fn is_empty_or_closing_delimiter(&mut self) -> bool {
        if let Some(token) = self.peek_token() {
            is_closing_delimiter(token)
        } else {
            self.peek_buffer.is_empty()
        }
    }

    /// Peeks the next token. Returns [`Some`] if the token is present. Otherwise returns [`None`].
    pub fn peek_token(&mut self) -> Option<&SpannedToken<'a>> {
        while self.peek_buffer.is_empty() {
            let result = self.span.next()?;
            if let Ok(SpannedToken { token, span }) = &result
                && let Some(comment) = match token {
                    Token::LineComment(text) => Some(Comment::Line(text.clone())),
                    Token::BlockComment(text) => Some(Comment::Block(text.clone())),
                    _ => None,
                }
            {
                self.comments.push(StreamComment {
                    comment,
                    position: self.position,
                    first_line: span.line,
                    last_line: span.last_line(),
                });
            } else {
                self.peek_buffer.push_back(result);
            }
        }
        self.peek_buffer.front()?.as_ref().ok()
    }

    /// Retrieves the next [`SpannedToken`] in the parse stream, advancing the position in the stream forward.
    pub fn next_token(&mut self) -> Result<Option<SpannedToken<'a>>, LexError> {
        self.peek_token();
        let token = self.peek_buffer.pop_front().transpose()?;
        if let Some(token) = &token {
            self.position += 1;
            self.line = token.span.last_line();
            self.after_closing_delimiter = is_closing_delimiter(token);
        }
        Ok(token)
    }

    /// The number of tokens taken from the stream so far.
    pub(crate) fn position(&self) -> usize {
        self.position
    }

    /// The location of the next token.
    pub(crate) fn location(&mut self) -> Option<Location> {
        self.peek_token().map(|token| Location {
            line: token.span.line,
            column: token.span.column,
        })
    }

    pub(crate) fn is_after_closing_delimiter(&self) -> bool {
        self.after_closing_delimiter
    }

    /// Takes the comments that come directly before the tokens at the given positions.
    pub(crate) fn take_comments(&mut self, positions: Range<usize>) -> Vec<Comment> {
        self.peek_token();
        self.comments
            .extract_if(.., |comment| positions.contains(&comment.position))
            .map(|comment| comment.comment)
            .collect()
    }

    /// Takes the comments between the last token and the end of its line. If another item starts on that
    /// line, block comments in front of it are left for the item.
    pub(crate) fn take_line_end_comments(&mut self) -> Vec<Comment> {
        let next_item_line = self
            .peek_token()
            .filter(|next| {
                !matches!(next.token, Token::Comma | Token::DoubleMinus)
                    && !is_closing_delimiter(next)
            })
            .map(|next| next.span.line);
        let start = self
            .comments
            .partition_point(|comment| comment.position < self.position);
        let mut line = self.line;
        let count = self.comments[start..]
            .iter()
            .take_while(|comment| {
                let is_on_line = comment.first_line == line;
                if is_on_line {
                    line = comment.last_line;
                }
                is_on_line
            })
            .count();
        if next_item_line == Some(line) {
            return Vec::new();
        }
        self.comments
            .drain(start..start + count)
            .map(|comment| comment.comment)
            .collect()
    }

    /// Returns a [`ParseError`] with the given `message`. If there is a next token in the stream,
    /// its [`Span`] will be used. If the rest of the stream cannot be lexed, returns the lex error instead.
    pub fn error(&mut self, message: impl Into<String>) -> ParseError {
        self.peek_token();
        if let Some(error) = self.peek_buffer.pop_front_if(|next| next.is_err()) {
            return error.unwrap_err().into();
        }
        match self.peek_token() {
            Some(token) => ParseError::SpannedMessage {
                message: message.into(),
                token: token.clone().into(),
            },
            None => ParseError::Message(message.into()),
        }
    }

    /// Parses something between the delimiters `Open` and `Close`.
    pub(crate) fn delimited<Open: Parse, Close: Parse, T>(
        &mut self,
        parse: impl FnOnce(&mut Self) -> Result<T, ParseError>,
    ) -> Result<T, ParseError> {
        if self.nesting == MAX_NESTING {
            return Err(self.error(format!(
                "Input is nested more than {MAX_NESTING} levels deep"
            )));
        }
        self.parse::<Open>()?;
        self.nesting += 1;
        let result = parse(self);
        self.nesting -= 1;
        let result = result?;
        self.parse::<Close>()?;
        Ok(result)
    }

    /// Parses a type `P` contained within brackets.
    pub fn bracketed<P: Parse>(&mut self) -> Result<P, ParseError> {
        self.delimited::<LBracket, RBracket, _>(P::parse)
    }

    /// Parses a type `P` contained within parentheses.
    pub fn parenthesized<P: Parse>(&mut self) -> Result<P, ParseError> {
        self.delimited::<LParen, RParen, _>(P::parse)
    }

    /// Parses a type `P` contained within braces.
    pub fn braced<P: Parse>(&mut self) -> Result<P, ParseError> {
        self.delimited::<LBrace, RBrace, _>(P::parse)
    }
}

fn is_closing_delimiter(token: &Token) -> bool {
    matches!(token, Token::RBracket | Token::RParen | Token::RBrace)
}

/// A parse-able type.
pub trait Parse: Sized {
    /// Parses the given type using the next tokens in the `input` [`ParseStream`].
    fn parse<'a>(input: &mut ParseStream<'a>) -> Result<Self, ParseError>;
}

/// A peek-able type.
pub trait Peek {
    /// Peeks the given type using the next tokens in the `input` [`ParseStream`].
    fn peek(input: &mut ParseStream) -> bool;
}

#[cfg(test)]
mod tests {
    use crate::{
        parse_stream::{ParseError, ParseStream},
        span::Span,
        types::At,
    };

    #[test]
    fn parse_basics() {
        let mut input = ParseStream::from(Span::from("@"));
        assert!(input.peek::<At>());
        assert!(!input.is_empty());
        assert!(input.peek::<At>());
        let _ = input.parse::<At>().unwrap();
        assert!(matches!(input.parse::<At>(), Err(ParseError::EndOfInput)));
        assert!(input.is_empty());
    }
}
