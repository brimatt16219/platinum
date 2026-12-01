//! # Parsing declarations
//!
//! One function per declaration form in `spec/02-grammar.md`, "Items".
//!
//! `parse_program` is the top of the recovery hierarchy: whatever goes wrong
//! inside a declaration, parsing starts again at the next one. A broken
//! declaration becomes an `ItemKind::Error` node covering the skipped text.
//!
//! ## Headers and newlines
//!
//! A function header often spans several lines, and the lexer ends a statement
//! at most of those line breaks. A declaration cannot end inside its header, so
//! the parser skips newlines there (DECISIONS D-21):
//!
//! ```text
//! pub fn refund(p: Payment) -> Result[Refund, Closed]   NL
//!   needs Gateway                                       NL
//!   ensures result.ok?                                  NL
//! {
//! ```
//!
//! ## One syntax, two meanings
//!
//! `type A = B` is an alias and `type A = B | C` declares variants, which is
//! known only at the `|`. As with assignments, the parser reads the general
//! form first (a type), and then reinterprets it (DECISIONS D-29).

use std::rc::Rc;

use plat_diag::{Diagnostic, Span, codes};

use super::{Brace, Ctx, PResult, Parser, closes, opens, starts_item};
use crate::ast::{
    AttrArg, Attribute, CapDecl, Clause, ClauseKind, ConstDecl, FnDecl, Generic, ImplDecl, Import,
    Item, ItemKind, Method, Param, Program, TestDecl, TraitDecl, TraitRef, Type, TypeBody,
    TypeDecl, TypeKind, Variant,
};
use crate::token::{Keyword, TokenKind};

/// Does a function need a body? Trait and capability operations may omit it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Body {
    Required,
    Optional,
}

impl Parser<'_> {
    pub(super) fn parse_program(&mut self) -> Program {
        let mut items = Vec::new();
        loop {
            while self.eat(TokenKind::Newline) || self.eat(TokenKind::Semicolon) {}
            if self.at(TokenKind::Eof) {
                break;
            }
            let start = self.peek().span.start;
            let before = self.pos;
            self.reported_too_deep = false;
            match self.parse_item() {
                Ok(Some(item)) => items.push(item),
                // Doc comments at the end of the file belong to nothing.
                Ok(None) => {}
                Err(_) => {
                    // Skip at least one token, so the loop makes progress.
                    if self.pos == before {
                        self.bump();
                    }
                    self.recover_to_item();
                    items.push(Item {
                        docs: Vec::new(),
                        attributes: Vec::new(),
                        is_pub: false,
                        kind: ItemKind::Error,
                        span: self.span_since(start),
                    });
                }
            }
        }
        Program {
            items,
            span: Span::new(self.file, 0, self.src.len() as u32),
        }
    }

    /// Doc comments and attributes, then `pub`, then the declaration itself.
    fn parse_item(&mut self) -> PResult<Option<Item>> {
        let start = self.peek().span.start;
        let (docs, attributes) = self.parse_docs_and_attributes()?;
        if self.at(TokenKind::Eof) && attributes.is_empty() {
            return Ok(None);
        }

        let pub_span = self.peek().span;
        let is_pub = self.eat_keyword(Keyword::Pub);
        if is_pub
            && matches!(
                self.peek_kind(),
                TokenKind::Kw(Keyword::Import | Keyword::Test)
            )
        {
            let what = self.peek_kind().describe();
            let message = format!("`pub` is not allowed on {what}");
            self.report(
                Diagnostic::error(codes::UNEXPECTED_TOKEN, message, pub_span)
                    .with_primary_label("remove this"),
            );
        }
        let kind = self.parse_item_kind()?;
        Ok(Some(Item {
            docs,
            attributes,
            is_pub,
            kind,
            span: self.span_since(start),
        }))
    }

    fn parse_item_kind(&mut self) -> PResult<ItemKind> {
        use Keyword as K;
        use TokenKind::Kw;
        match self.peek_kind() {
            Kw(K::Import) => {
                let import = self.parse_import()?;
                self.expect_item_end()?;
                Ok(ItemKind::Import(import))
            }
            Kw(K::Fn) => Ok(ItemKind::Fn(Rc::new(self.parse_fn(Body::Required)?))),
            Kw(K::Type | K::Opaque) => {
                let decl = self.parse_type_decl()?;
                self.expect_item_end()?;
                Ok(ItemKind::Type(decl))
            }
            Kw(K::Trait) => self.parse_trait().map(ItemKind::Trait),
            Kw(K::Impl) => self.parse_impl().map(ItemKind::Impl),
            Kw(K::Cap) => self.parse_cap().map(ItemKind::Cap),
            Kw(K::Const) => {
                let decl = self.parse_const()?;
                self.expect_item_end()?;
                Ok(ItemKind::Const(decl))
            }
            Kw(K::Test) => self.parse_test().map(ItemKind::Test),
            kind if closes(kind) => {
                let message = format!("unmatched {}", kind.describe());
                let label = "nothing is open here";
                Err(self.error_here(codes::UNMATCHED_DELIMITER, message, label))
            }
            // After `pub` or an attribute, the missing part is the declaration.
            kind if self.at_gap() && !starts_item(kind) => Err(self.expected("a declaration")),
            kind => {
                let message = format!("expected a declaration, found {}", kind.describe());
                let label = "only declarations may appear at the top level";
                Err(self.error_here(codes::EXPECTED_ITEM, message, label))
            }
        }
    }

    /// A declaration without a body ends at a newline, `;`, the end of the
    /// file, or the next declaration. The last matters after an unclosed `(`
    /// on an earlier line, which hides every newline that follows.
    ///
    /// The terminator is left for `parse_program` to skip.
    fn expect_item_end(&mut self) -> PResult<()> {
        self.skip_trailing_docs();
        if self.at_gap() || self.at(TokenKind::Semicolon) {
            Ok(())
        } else {
            Err(self.expected("the end of the line"))
        }
    }

    // --- Docs and attributes ---------------------------------------------

    /// Doc comments and attributes in any order, and the newlines after them.
    fn parse_docs_and_attributes(&mut self) -> PResult<(Vec<Span>, Vec<Attribute>)> {
        let mut docs = Vec::new();
        let mut attributes = Vec::new();
        loop {
            match self.peek_kind() {
                TokenKind::DocComment => docs.push(self.bump().span),
                TokenKind::HashBracket => attributes.push(self.parse_attribute()?),
                TokenKind::Newline if !(docs.is_empty() && attributes.is_empty()) => {
                    self.bump();
                }
                _ => return Ok((docs, attributes)),
            }
        }
    }

    /// `#[derive(Eq, Show)]`
    fn parse_attribute(&mut self) -> PResult<Attribute> {
        let start = self.peek().span.start;
        let (open, close) = (TokenKind::HashBracket, TokenKind::RBracket);
        let (name, args) = self.delimited(open, close, |p| {
            let name = p.expect_lower("an attribute name")?;
            let args = if p.at(TokenKind::LParen) {
                let (open, close) = (TokenKind::LParen, TokenKind::RParen);
                let arg = Self::parse_attr_arg;
                p.non_empty_list(open, close, "an argument", arg, |_| None)?
            } else {
                Vec::new()
            };
            Ok((name, args))
        })?;
        Ok(Attribute {
            name,
            args,
            span: self.span_since(start),
        })
    }

    fn parse_attr_arg(&mut self) -> PResult<AttrArg> {
        match self.peek_kind() {
            TokenKind::LowerIdent | TokenKind::UpperIdent => {
                let token = self.bump();
                Ok(AttrArg::Name(self.ident(token)))
            }
            _ => {
                let span = self.peek().span;
                let literal = self.parse_literal("a name or a literal")?;
                Ok(AttrArg::Literal(literal, span))
            }
        }
    }

    // --- Imports -------------------------------------------------------

    /// `import std.list as l { map, filter }`
    fn parse_import(&mut self) -> PResult<Import> {
        self.expect(TokenKind::Kw(Keyword::Import))?;

        let mut path = vec![self.expect_lower("a module name")?];
        while self.eat(TokenKind::Dot) {
            path.push(self.expect_name_after_dot("a module name")?);
        }

        let alias = if self.eat_keyword(Keyword::As) {
            Some(self.expect_lower("a name for the module")?)
        } else {
            None
        };

        let names = if self.at(TokenKind::LBrace) {
            let name = |p: &mut Self| match p.peek_kind() {
                TokenKind::LowerIdent | TokenKind::UpperIdent => {
                    let token = p.bump();
                    Ok(p.ident(token))
                }
                _ => Err(p.expected("a name to import")),
            };
            self.comma_list(TokenKind::LBrace, TokenKind::RBrace, name, |_| None)?
        } else {
            Vec::new()
        };

        Ok(Import { path, alias, names })
    }

    // --- Functions -----------------------------------------------------

    /// `fn name[T](params) -> Type clauses { body }`
    fn parse_fn(&mut self, body: Body) -> PResult<FnDecl> {
        let start = self.peek().span.start;
        self.expect(TokenKind::Kw(Keyword::Fn))?;
        let name = self.expect_lower("a function name")?;
        let generics = self.parse_generics()?;
        let (open, close) = (TokenKind::LParen, TokenKind::RParen);
        let params = self.comma_list(open, close, Self::parse_param, |_| None)?;
        let ret = if self.eat(TokenKind::Arrow) {
            Some(self.parse_head_type()?)
        } else {
            None
        };
        let clauses = self.parse_clauses()?;

        // `parse_clauses` stopped at the body, if there is one.
        let body = if body == Body::Required || self.at(TokenKind::LBrace) {
            Some(self.parse_block()?)
        } else {
            None
        };
        Ok(FnDecl {
            name,
            generics,
            params,
            ret,
            clauses,
            body,
            span: self.span_since(start),
        })
    }

    /// A type in a header, where `{` starts the body.
    fn parse_head_type(&mut self) -> PResult<Type> {
        let ctx = Ctx {
            brace: Brace::Body,
            ..Ctx::NORMAL
        };
        self.with_ctx(ctx, Self::parse_type)
    }

    /// `[T, U: Ord + Show]`
    fn parse_generics(&mut self) -> PResult<Vec<Generic>> {
        if !self.at(TokenKind::LBracket) {
            return Ok(Vec::new());
        }
        let generic = |p: &mut Self| {
            let name = p.expect_upper("a type parameter")?;
            let mut bounds = Vec::new();
            if p.eat(TokenKind::Colon) {
                bounds.push(p.expect_upper("a trait")?);
                while p.eat(TokenKind::Plus) {
                    bounds.push(p.expect_upper("a trait")?);
                }
            }
            Ok(Generic { name, bounds })
        };
        let (open, close) = (TokenKind::LBracket, TokenKind::RBracket);
        self.non_empty_list(open, close, "a type parameter", generic, |_| None)
    }

    /// `self` or `name: Type`
    fn parse_param(&mut self) -> PResult<Param> {
        if self.at(TokenKind::Kw(Keyword::SelfValue)) {
            return Ok(Param::SelfParam(self.bump().span));
        }
        let name = self.expect_lower("a parameter name")?;
        self.expect(TokenKind::Colon)?;
        let ty = self.parse_type()?;
        Ok(Param::Named { name, ty })
    }

    /// Any number of `needs`, `requires`, and `ensures`, usually one per line.
    fn parse_clauses(&mut self) -> PResult<Vec<Clause>> {
        let mut clauses = Vec::new();
        loop {
            // Only if the header continues. An operation without a body ends
            // here, and the next line may hold the docs of the next one.
            if self.header_continues() {
                self.skip_newlines();
            }
            let start = self.peek().span.start;
            let kind = match self.peek_kind() {
                TokenKind::Kw(Keyword::Needs) => {
                    self.bump();
                    ClauseKind::Needs(self.parse_cap_list()?)
                }
                TokenKind::Kw(Keyword::Requires) => {
                    self.bump();
                    ClauseKind::Requires(self.parse_clause_predicate()?)
                }
                TokenKind::Kw(Keyword::Ensures) => {
                    self.bump();
                    ClauseKind::Ensures(self.parse_clause_predicate()?)
                }
                _ => return Ok(clauses),
            };
            let span = self.span_since(start);
            clauses.push(Clause { kind, span });
        }
    }

    /// After any newlines and comments, is there another clause or a body?
    fn header_continues(&self) -> bool {
        use Keyword as K;
        let mut rest = self.tokens[self.pos..].iter().map(|t| t.kind);
        let next = rest.find(|k| !matches!(k, TokenKind::Newline | TokenKind::DocComment));
        matches!(
            next,
            Some(TokenKind::LBrace | TokenKind::Kw(K::Needs | K::Requires | K::Ensures))
        )
    }

    // --- Types ---------------------------------------------------------

    /// `opaque type Name[T] = body`
    fn parse_type_decl(&mut self) -> PResult<TypeDecl> {
        let is_opaque = self.eat_keyword(Keyword::Opaque);
        self.expect(TokenKind::Kw(Keyword::Type))?;
        let name = self.expect_upper("a type name")?;
        let generics = self.parse_generics()?;
        self.skip_newlines();
        self.expect(TokenKind::Eq)?;
        let body = self.parse_type_body()?;
        Ok(TypeDecl {
            is_opaque,
            name,
            generics,
            body,
        })
    }

    /// A record, variants, or an alias. See the module docs.
    fn parse_type_body(&mut self) -> PResult<TypeBody> {
        if self.at(TokenKind::LBrace) {
            return Ok(TypeBody::Record(self.parse_record_body()?));
        }
        let leading_bar = self.eat(TokenKind::Bar);
        let ty = self.parse_type()?;
        let members = match ty.kind {
            TypeKind::Union(members) => members,
            TypeKind::Tag { .. } => vec![ty],
            _ if leading_bar => vec![ty],
            _ => return Ok(TypeBody::Alias(ty)),
        };
        let mut variants = Vec::new();
        for member in members {
            variants.extend(self.variant_from(member));
        }
        Ok(TypeBody::Variants(variants))
    }

    /// Reads a type as a variant: `USD`, or `Circle(radius: Float)`.
    fn variant_from(&mut self, ty: Type) -> Option<Variant> {
        let span = ty.span;
        let (name, fields) = match ty.kind {
            TypeKind::Named { name, args } if args.is_empty() => (name, Vec::new()),
            TypeKind::Tag { name, fields } => (name, fields),
            TypeKind::Error => return None,
            _ => {
                // Pushed directly: several members may be wrong, and the parser
                // is already past all of them, so `report` would keep only one.
                self.diagnostics.push(
                    Diagnostic::error(
                        codes::UNEXPECTED_TOKEN,
                        "expected a variant, found a type",
                        span,
                    )
                    .with_primary_label("not a variant")
                    .with_note("a variant is a name with optional fields: `Some(T)`"),
                );
                return None;
            }
        };
        Some(Variant { name, fields, span })
    }

    // --- Traits, impls, and capabilities ---------------------------------

    fn parse_trait(&mut self) -> PResult<TraitDecl> {
        self.expect(TokenKind::Kw(Keyword::Trait))?;
        let name = self.expect_upper("a trait name")?;
        let generics = self.parse_generics()?;
        let methods = self.parse_members(Body::Optional)?;
        Ok(TraitDecl {
            name,
            generics,
            methods,
        })
    }

    fn parse_cap(&mut self) -> PResult<CapDecl> {
        self.expect(TokenKind::Kw(Keyword::Cap))?;
        let name = self.expect_upper("a capability name")?;
        let operations = self.parse_members(Body::Optional)?;
        Ok(CapDecl { name, operations })
    }

    /// `impl[T] Trait[T] for Type { ... }` or `impl Type { ... }`
    fn parse_impl(&mut self) -> PResult<ImplDecl> {
        self.expect(TokenKind::Kw(Keyword::Impl))?;
        let generics = self.parse_generics()?;
        let first = self.parse_head_type()?;
        let (target, for_type) = if self.eat_keyword(Keyword::For) {
            let span = first.span;
            let TypeKind::Named { name, args } = first.kind else {
                return Err(self.report(
                    Diagnostic::error(codes::UNEXPECTED_TOKEN, "expected a trait name", span)
                        .with_primary_label("not a trait"),
                ));
            };
            (Some(TraitRef { name, args }), self.parse_head_type()?)
        } else {
            (None, first)
        };
        let methods = self.parse_members(Body::Required)?;
        Ok(ImplDecl {
            generics,
            target,
            for_type,
            methods,
        })
    }

    /// `{ member member ... }`, one per line. A bad member is left out.
    /// Members that need a body are those of an `impl`, which may be `pub`.
    fn parse_members(&mut self, body: Body) -> PResult<Vec<Method>> {
        self.skip_newlines();
        let opener = self.expect(TokenKind::LBrace)?;
        self.inside(TokenKind::RBrace, |p| {
            let mut members = Vec::new();
            loop {
                while p.eat(TokenKind::Newline) || p.eat(TokenKind::Semicolon) {}
                if p.eat(TokenKind::RBrace) {
                    break;
                }
                if p.at_block_end() {
                    p.unclosed(opener);
                    break;
                }
                let before = p.pos;
                if p.skip_stray_closer(TokenKind::RBrace) {
                    continue;
                }
                match p.parse_member_fn(body) {
                    // Docs before the closing brace belong to nothing.
                    Ok(None) => {}
                    Ok(Some(method)) => {
                        members.push(method);
                        p.skip_trailing_docs();
                        // Nothing is needed after a body, since `}` is clear.
                        let closed = p.previous().map(|t| t.kind) == Some(TokenKind::RBrace);
                        if !closed && !p.at_stmt_end() {
                            p.expected("a new line");
                        }
                    }
                    Err(_) => {
                        p.recover_to_member();
                        if p.pos == before {
                            p.bump();
                        }
                    }
                }
            }
            Ok(members)
        })
    }

    fn parse_member_fn(&mut self, body: Body) -> PResult<Option<Method>> {
        let (docs, attributes) = self.parse_docs_and_attributes()?;
        let at_end = self.at(TokenKind::RBrace) || self.at_block_end();
        if at_end && attributes.is_empty() {
            return Ok(None);
        }
        let is_pub = body == Body::Required && self.eat_keyword(Keyword::Pub);
        let decl = Rc::new(self.parse_fn(body)?);
        Ok(Some(Method {
            docs,
            attributes,
            is_pub,
            decl,
        }))
    }

    /// Skips to the next member in the same braces, or their end.
    fn recover_to_member(&mut self) {
        let mut open = 0usize;
        while !self.at(TokenKind::Eof) && !self.at_item_in_first_column() {
            let kind = self.peek_kind();
            if open == 0 {
                let starts = matches!(
                    kind,
                    TokenKind::DocComment
                        | TokenKind::HashBracket
                        | TokenKind::Kw(Keyword::Fn | Keyword::Pub)
                );
                if closes(kind) || (starts && (self.after_break() || self.on_new_line())) {
                    return;
                }
            }
            if opens(kind) {
                open += 1;
            } else if closes(kind) {
                open = open.saturating_sub(1);
            }
            self.bump();
        }
    }

    // --- Constants and tests ---------------------------------------------

    /// `const FEE: Int = 1`
    fn parse_const(&mut self) -> PResult<ConstDecl> {
        self.expect(TokenKind::Kw(Keyword::Const))?;
        let name = self.expect_upper("a constant name")?;
        self.expect(TokenKind::Colon)?;
        let ty = self.parse_type()?;
        self.expect(TokenKind::Eq)?;
        let value = self.parse_expr()?;
        Ok(ConstDecl { name, ty, value })
    }

    /// `test "name" { ... }`
    fn parse_test(&mut self) -> PResult<TestDecl> {
        self.expect(TokenKind::Kw(Keyword::Test))?;
        let name = self.parse_plain_string("a test name in quotes")?;
        self.skip_newlines();
        let body = self.parse_block()?;
        Ok(TestDecl { name, body })
    }
}
