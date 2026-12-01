//! # Parsing types
//!
//! Follows "Types" in `spec/02-grammar.md`.
//!
//! A type can contain types, so this is the first rule that calls itself.
//! Every such cycle passes through `parse_type`, which is why that is the one
//! place that counts nesting depth.
//!
//! Which types are *allowed* where (for example, a union only as an error type)
//! is not decided here. The parser accepts anything that has the shape of a
//! type, and the type checker (M2) can explain the rule far better than a
//! syntax error would.

use plat_diag::{Diagnostic, Span, codes};

use super::{PResult, Parser};
use crate::ast::{FieldDecl, Ident, Type, TypeKind, VariantField};
use crate::token::{Keyword, TokenKind};

fn error_type(span: Span) -> Option<Type> {
    Some(Type {
        kind: TypeKind::Error,
        span,
    })
}

impl Parser<'_> {
    /// `type = union_type [ "where" expr ]`, or only a base type between bars.
    pub(super) fn parse_type(&mut self) -> PResult<Type> {
        self.nested(|p| {
            if p.ctx.in_bars {
                return p.parse_base_type();
            }
            let start = p.peek().span.start;
            let base = p.parse_union_type()?;
            if !p.eat_keyword(Keyword::Where) {
                return Ok(base);
            }
            let predicate = Box::new(p.parse_predicate()?);
            let base = Box::new(base);
            Ok(Type {
                kind: TypeKind::Refined { base, predicate },
                span: p.span_since(start),
            })
        })
    }

    /// `union_type = base_type { "|" base_type }`
    fn parse_union_type(&mut self) -> PResult<Type> {
        let start = self.peek().span.start;
        let first = self.parse_base_type()?;
        if !self.at(TokenKind::Bar) {
            return Ok(first);
        }
        let mut members = vec![first];
        while self.eat(TokenKind::Bar) {
            members.push(self.parse_base_type()?);
        }
        Ok(Type {
            kind: TypeKind::Union(members),
            span: self.span_since(start),
        })
    }

    pub(super) fn parse_base_type(&mut self) -> PResult<Type> {
        let start = self.peek().span.start;
        let kind = match self.peek_kind() {
            TokenKind::UpperIdent => self.parse_named_type()?,
            TokenKind::LParen => self.parse_paren_type()?,
            TokenKind::LBrace => TypeKind::Record(self.parse_record_body()?),
            // In the first column it starts the next declaration.
            TokenKind::Kw(Keyword::Fn) if !self.at_item_in_first_column() => {
                self.bump();
                let (params, ret) = self.parse_fn_type_rest()?;
                let needs = if self.eat_keyword(Keyword::Needs) {
                    self.parse_cap_list()?
                } else {
                    Vec::new()
                };
                TypeKind::Fn { params, ret, needs }
            }
            TokenKind::Kw(Keyword::Block) => {
                self.bump();
                let (params, ret) = self.parse_fn_type_rest()?;
                TypeKind::Block { params, ret }
            }
            _ => return Err(self.expected("a type")),
        };
        Ok(Type {
            kind,
            span: self.span_since(start),
        })
    }

    /// `Int`, `List[T]`, or a tag with a payload, `Timeout(after: Int)`.
    fn parse_named_type(&mut self) -> PResult<TypeKind> {
        let token = self.expect(TokenKind::UpperIdent)?;
        let name = self.ident(token);
        match self.peek_kind() {
            TokenKind::LBracket => {
                let args = self.parse_type_args()?;
                Ok(TypeKind::Named { name, args })
            }
            TokenKind::LParen => {
                let fields = self.parse_variant_fields()?;
                Ok(TypeKind::Tag { name, fields })
            }
            _ => Ok(TypeKind::Named {
                name,
                args: Vec::new(),
            }),
        }
    }

    pub(super) fn parse_type_args(&mut self) -> PResult<Vec<Type>> {
        let (open, close) = (TokenKind::LBracket, TokenKind::RBracket);
        self.non_empty_list(open, close, "a type", Self::parse_type, error_type)
    }

    /// `(radius: Float)` or `(Float, Float)`
    pub(super) fn parse_variant_fields(&mut self) -> PResult<Vec<VariantField>> {
        let (open, close) = (TokenKind::LParen, TokenKind::RParen);
        let field = |p: &mut Self| {
            let name = if p.at(TokenKind::LowerIdent) {
                let name = p.expect_lower("a field name")?;
                p.expect(TokenKind::Colon)?;
                Some(name)
            } else {
                None
            };
            let ty = p.parse_type()?;
            Ok(VariantField { name, ty })
        };
        self.non_empty_list(open, close, "a field", field, |span| {
            let ty = error_type(span)?;
            Some(VariantField { name: None, ty })
        })
    }

    /// `{ cents: Int, ccy: Currency }`
    pub(super) fn parse_record_body(&mut self) -> PResult<Vec<FieldDecl>> {
        let (open, close) = (TokenKind::LBrace, TokenKind::RBrace);
        let field = |p: &mut Self| {
            let name = p.expect_lower("a field name")?;
            p.expect(TokenKind::Colon)?;
            let ty = p.parse_type()?;
            Ok(FieldDecl { name, ty })
        };
        self.non_empty_list(open, close, "a field", field, |_| None)
    }

    /// `()` or a tuple. One type in parentheses is neither (the grammar has no
    /// grouping for types), so it gets its own message.
    fn parse_paren_type(&mut self) -> PResult<TypeKind> {
        let start = self.peek().span.start;
        let mut types = self.comma_list(
            TokenKind::LParen,
            TokenKind::RParen,
            Self::parse_type,
            error_type,
        )?;
        match types.len() {
            0 => Ok(TypeKind::Unit),
            1 => {
                let span = self.span_since(start);
                self.report(
                    Diagnostic::error(
                        codes::UNEXPECTED_TOKEN,
                        "a tuple type needs at least two types",
                        span,
                    )
                    .with_primary_label("one type in parentheses"),
                );
                Ok(types.remove(0).kind)
            }
            _ => Ok(TypeKind::Tuple(types)),
        }
    }

    /// `(A, B) -> C`, after `fn` or `block`.
    fn parse_fn_type_rest(&mut self) -> PResult<(Vec<Type>, Box<Type>)> {
        let params = self.comma_list(
            TokenKind::LParen,
            TokenKind::RParen,
            Self::parse_type,
            error_type,
        )?;
        self.expect(TokenKind::Arrow)?;
        let ret = Box::new(self.parse_type()?);
        Ok((params, ret))
    }

    /// `Net, Clock`. After a comma that is not followed by an uppercase name,
    /// the list has ended and the comma belongs to whatever encloses it, as in
    /// `f: fn() -> Int needs Net, b: Int`.
    pub(super) fn parse_cap_list(&mut self) -> PResult<Vec<Ident>> {
        let mut caps = vec![self.expect_upper("a capability")?];
        while self.at(TokenKind::Comma) && self.peek_second_kind() == TokenKind::UpperIdent {
            self.bump();
            caps.push(self.expect_upper("a capability")?);
        }
        Ok(caps)
    }
}
