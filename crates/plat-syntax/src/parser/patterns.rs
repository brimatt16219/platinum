//! # Parsing patterns
//!
//! A pattern is the mirror image of an expression: `Circle(r)` as an
//! expression *builds* a value from `r`, and as a pattern *takes one apart* and
//! names the piece. They look alike but mean different things, so patterns have
//! their own grammar and their own AST type.
//!
//! An uppercase name is always a constructor, and a lowercase name always binds
//! a new variable. Because the case of the first letter decides, the parser
//! never needs to know which names exist. (Languages without that rule have to
//! look names up to tell `None` from a variable called `none`.)

use plat_diag::{Diagnostic, Span, codes};

use super::{PResult, Parser, literals};
use crate::ast::{FieldPattern, Ident, Literal, Pattern, PatternKind};
use crate::token::{Keyword, Quote, TokenKind};

fn error_pattern(span: Span) -> Option<Pattern> {
    Some(Pattern {
        kind: PatternKind::Error,
        span,
    })
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by statements, from step 5")
)]
impl Parser<'_> {
    /// `pattern { "|" pattern }`
    pub(super) fn parse_pattern(&mut self) -> PResult<Pattern> {
        self.nested(|p| {
            let start = p.peek().span.start;
            let first = p.parse_simple_pattern()?;
            if !p.at(TokenKind::Bar) {
                return Ok(first);
            }
            let mut options = vec![first];
            while p.eat(TokenKind::Bar) {
                options.push(p.parse_simple_pattern()?);
            }
            Ok(Pattern {
                kind: PatternKind::Or(options),
                span: p.span_since(start),
            })
        })
    }

    fn parse_simple_pattern(&mut self) -> PResult<Pattern> {
        use TokenKind::*;
        let start = self.peek().span.start;
        let kind = match self.peek_kind() {
            LowerIdent => {
                let token = self.bump();
                match self.ident(token) {
                    name if name.name == "_" => PatternKind::Wildcard,
                    name => PatternKind::Binding(name),
                }
            }
            UpperIdent => self.parse_constructor_pattern()?,
            LParen => self.parse_paren_pattern()?,
            LBracket => self.parse_list_pattern()?,
            Minus | Int { .. } | Decimal | Float | Str { .. } | RawStr | StrStart { .. } => {
                self.parse_literal_pattern()?
            }
            Kw(Keyword::True | Keyword::False) => self.parse_literal_pattern()?,
            _ => return Err(self.expected("a pattern")),
        };
        Ok(Pattern {
            kind,
            span: self.span_since(start),
        })
    }

    /// `None`, `Circle(r)`, or `Money { cents, .. }`
    fn parse_constructor_pattern(&mut self) -> PResult<PatternKind> {
        let name = self.expect_upper("a constructor")?;
        match self.peek_kind() {
            TokenKind::LParen => {
                let (open, close) = (TokenKind::LParen, TokenKind::RParen);
                let args = self.non_empty_list(
                    open,
                    close,
                    "a pattern",
                    Self::parse_pattern,
                    error_pattern,
                )?;
                Ok(PatternKind::Constructor { name, args })
            }
            TokenKind::LBrace => self.parse_record_pattern(name),
            _ => Ok(PatternKind::Constructor {
                name,
                args: Vec::new(),
            }),
        }
    }

    fn parse_record_pattern(&mut self, name: Ident) -> PResult<PatternKind> {
        let mut ignore_rest = false;
        let (open, close) = (TokenKind::LBrace, TokenKind::RBrace);
        let fields = {
            let field = |p: &mut Self| {
                p.expect_nothing_after_rest(ignore_rest)?;
                if p.eat(TokenKind::DotDot) {
                    ignore_rest = true;
                    return Ok(None);
                }
                let name = p.expect_lower("a field name")?;
                let pattern = if p.eat(TokenKind::Colon) {
                    Some(p.parse_pattern()?)
                } else {
                    None
                };
                Ok(Some(FieldPattern { name, pattern }))
            };
            self.non_empty_list(open, close, "a field", field, |_| None)?
        };
        Ok(PatternKind::Record {
            name,
            fields: fields.into_iter().flatten().collect(),
            ignore_rest,
        })
    }

    /// `()` or a tuple.
    fn parse_paren_pattern(&mut self) -> PResult<PatternKind> {
        let start = self.peek().span.start;
        let mut items = self.comma_list(
            TokenKind::LParen,
            TokenKind::RParen,
            Self::parse_pattern,
            error_pattern,
        )?;
        match items.len() {
            0 => Ok(PatternKind::Literal(Literal::Unit)),
            1 => {
                let span = self.span_since(start);
                self.report(
                    Diagnostic::error(
                        codes::UNEXPECTED_TOKEN,
                        "a tuple pattern needs at least two patterns",
                        span,
                    )
                    .with_primary_label("one pattern in parentheses"),
                );
                Ok(items.remove(0).kind)
            }
            _ => Ok(PatternKind::Tuple(items)),
        }
    }

    /// `[]`, `[a, b]`, or `[first, ..rest]`
    fn parse_list_pattern(&mut self) -> PResult<PatternKind> {
        let mut rest: Option<Ident> = None;
        let (open, close) = (TokenKind::LBracket, TokenKind::RBracket);
        let item = |p: &mut Self| {
            p.expect_nothing_after_rest(rest.is_some())?;
            if p.eat(TokenKind::DotDot) {
                rest = Some(p.expect_lower("a name for the remaining elements")?);
                return Ok(None);
            }
            p.parse_pattern().map(Some)
        };
        let items = self.comma_list(open, close, item, |span| Some(error_pattern(span)))?;
        Ok(PatternKind::List {
            items: items.into_iter().flatten().collect(),
            rest,
        })
    }

    /// `..` must come last, since it stands for everything that is left.
    fn expect_nothing_after_rest(&mut self, seen_rest: bool) -> PResult<()> {
        if !seen_rest {
            return Ok(());
        }
        let message = "nothing may follow `..` in a pattern".to_string();
        Err(self.error_here(
            codes::UNEXPECTED_TOKEN,
            message,
            "move this before the `..`",
        ))
    }

    /// A literal, or a range between two.
    fn parse_literal_pattern(&mut self) -> PResult<PatternKind> {
        let low = self.parse_pattern_literal()?;
        let inclusive = match self.peek_kind() {
            TokenKind::DotDot => false,
            TokenKind::DotDotEq => true,
            _ => return Ok(PatternKind::Literal(low)),
        };
        self.bump();
        let high = self.parse_pattern_literal()?;
        Ok(PatternKind::Range {
            low,
            high,
            inclusive,
        })
    }

    /// A literal with an optional `-` before a number (DECISIONS D-29).
    fn parse_pattern_literal(&mut self) -> PResult<Literal> {
        if !self.eat(TokenKind::Minus) {
            return self.parse_literal("a literal");
        }
        match self.peek_kind() {
            TokenKind::Int { .. } | TokenKind::Decimal | TokenKind::Float => {}
            _ => return Err(self.expected("a number")),
        }
        Ok(match self.parse_literal("a number")? {
            Literal::Int { value, suffix } => Literal::Int {
                value: -value,
                suffix,
            },
            Literal::Decimal(d) => Literal::Decimal(-d),
            Literal::Float(f) => Literal::Float(-f),
            other => other,
        })
    }

    /// Any literal that is a single token. Strings with interpolations are
    /// expressions, not literals, and are reported here.
    pub(super) fn parse_literal(&mut self, what: &str) -> PResult<Literal> {
        let token = self.peek();
        let text = self.text(token.span);
        let literal = match token.kind {
            TokenKind::Int { suffix } => Literal::Int {
                value: literals::int_value(text, suffix),
                suffix,
            },
            TokenKind::Decimal => match literals::decimal_value(text) {
                Some(value) => Literal::Decimal(value),
                None => {
                    self.number_out_of_range("a Decimal holds about 28 digits, exactly");
                    Literal::Decimal(rust_decimal::Decimal::ZERO)
                }
            },
            TokenKind::Float => match literals::float_value(text) {
                Some(value) => Literal::Float(value),
                None => {
                    self.number_out_of_range("a Float ranges from about 5e-324 to 1.8e308");
                    Literal::Float(0.0)
                }
            },
            TokenKind::Str { quote } => {
                let body = self.string_body(text, quote);
                Literal::Str(body)
            }
            TokenKind::RawStr => Literal::Str(literals::raw_string_value(text)),
            TokenKind::Kw(Keyword::True) => Literal::Bool(true),
            TokenKind::Kw(Keyword::False) => Literal::Bool(false),
            TokenKind::StrStart { .. } => {
                let message = "interpolation is not allowed here".to_string();
                let label = "this must be a plain string";
                let error = self.error_here(codes::INTERPOLATION_NOT_ALLOWED, message, label);
                self.skip_interpolated_string();
                return Err(error);
            }
            _ => return Err(self.expected(what)),
        };
        self.bump();
        Ok(literal)
    }

    /// A string whose value is known at compile time.
    pub(super) fn parse_plain_string(&mut self, what: &str) -> PResult<String> {
        use TokenKind::*;
        match self.peek_kind() {
            Str { .. } | RawStr | StrStart { .. } => {}
            _ => return Err(self.expected(what)),
        }
        match self.parse_literal(what)? {
            Literal::Str(text) => Ok(text),
            _ => Err(self.expected(what)),
        }
    }

    /// The value of a string token without interpolations.
    fn string_body(&self, text: &str, quote: Quote) -> String {
        match quote {
            Quote::Single => {
                let body = text.strip_prefix('"').unwrap_or(text);
                literals::decode_escapes(body.strip_suffix('"').unwrap_or(body))
            }
            Quote::Triple => {
                let body = text.strip_prefix("\"\"\"").unwrap_or(text);
                let body = body.strip_suffix("\"\"\"").unwrap_or(body);
                literals::decode_escapes(&literals::strip_indentation(&[body]).concat())
            }
        }
    }

    fn number_out_of_range(&mut self, limit: &str) {
        let span = self.peek().span;
        self.report(
            Diagnostic::error(
                codes::NUMBER_OUT_OF_RANGE,
                "number literal cannot be represented",
                span,
            )
            .with_primary_label("this value does not fit its type")
            .with_note(limit),
        );
    }

    /// Skips from `StrStart` past the matching `StrEnd`. Strings inside the
    /// interpolations have their own pairs, so count them.
    fn skip_interpolated_string(&mut self) {
        let mut open = 0usize;
        loop {
            match self.bump().kind {
                TokenKind::StrStart { .. } => open += 1,
                TokenKind::StrEnd { .. } => open = open.saturating_sub(1),
                TokenKind::Eof => return,
                _ => {}
            }
            if open == 0 {
                return;
            }
        }
    }
}
