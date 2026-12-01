//! # Parsing blocks, statements, and control flow
//!
//! ## Expressions all the way down
//!
//! `if`, `match`, and blocks are expressions: they have values. A block's value
//! is its last expression, so a block is *statements, then maybe a tail*:
//!
//! ```text
//! { let y = f(x)      stmt
//!   log(y)            stmt (an expression whose value is ignored)
//!   y + 1 }           tail: the value of the block
//! ```
//!
//! The parser cannot know that an expression is the tail until it sees the `}`.
//! So it parses everything as statements, and at the end turns a final
//! expression statement into the tail.
//!
//! Newlines and `;` separate statements. They do not end them the way `;` does
//! in Rust: `{ x; }` has the value `x`, exactly like `{ x }` (DECISIONS D-32).
//!
//! ## What does `{` mean?
//!
//! After an expression it can start a trailing block (`xs.each { ... }`), a
//! record (`Money { ... }`), or the body of an enclosing `if`. The context
//! decides (`Brace`, DECISIONS D-24). A trailing block also needs something that
//! can be called in front of it, so `5 { }` is an error.
//!
//! ## Recovery
//!
//! A bad statement becomes an `Error` node, and parsing resumes at the next
//! statement. A keyword that can only start a statement, such as `let`, also
//! ends any list that is still open: in
//!
//! ```text
//! f(1, 2
//! let y = 3
//! ```
//!
//! the `(` hides the newline, but a list element cannot start with `let`.

use std::rc::Rc;

use plat_diag::{Diagnostic, Span, codes};

use super::{Arrow, Brace, Ctx, PResult, Parser, closes, opens};
use crate::ast::{
    Arm, AssignOp, Block, BlockArg, Expr, ExprKind, IfBranch, Lambda, LambdaParam, Pattern,
    PatternKind, Place, PlaceStep, Stmt, StmtKind,
};
use crate::token::{Keyword, Token, TokenKind};

/// Keywords that start a statement and can never start an expression.
pub(super) fn starts_only_stmt(kind: TokenKind) -> bool {
    use Keyword as K;
    matches!(
        kind,
        TokenKind::Kw(K::Let | K::Var | K::While | K::For | K::Assert)
    )
}

fn assign_op(kind: TokenKind) -> Option<AssignOp> {
    Some(match kind {
        TokenKind::Eq => AssignOp::Set,
        TokenKind::PlusEq => AssignOp::Add,
        TokenKind::MinusEq => AssignOp::Sub,
        TokenKind::StarEq => AssignOp::Mul,
        TokenKind::SlashEq => AssignOp::Div,
        _ => return None,
    })
}

impl Parser<'_> {
    // --- Blocks --------------------------------------------------------

    pub(super) fn parse_block(&mut self) -> PResult<Block> {
        self.nested(|p| {
            let opener = p.expect(TokenKind::LBrace)?;
            Ok(p.block_contents(opener, |_| Ok(()))?.1)
        })
    }

    /// `{ |x| ... }` or `{ ... }` after a call.
    pub(super) fn parse_block_arg(&mut self) -> PResult<BlockArg> {
        self.nested(|p| {
            let opener = p.expect(TokenKind::LBrace)?;
            let (params, body) = p.block_contents(opener, |p| match p.peek_kind() {
                TokenKind::Bar | TokenKind::OrOr => p.parse_bar_params(),
                _ => Ok(Vec::new()),
            })?;
            let span = body.span;
            Ok(BlockArg { params, body, span })
        })
    }

    /// Everything after a block's `{`. `start` parses what may come first, such
    /// as parameters. A missing `}` is reported, but the statements are kept.
    fn block_contents<T>(
        &mut self,
        opener: Token,
        start: impl FnOnce(&mut Self) -> PResult<T>,
    ) -> PResult<(T, Block)> {
        self.inside(TokenKind::RBrace, |p| {
            // Nothing about the position of the block applies inside it.
            p.with_ctx(Ctx::NORMAL, |p| {
                let first = match start(p) {
                    Ok(first) => first,
                    Err(reported) => {
                        p.skip_to_block_end();
                        return Err(reported);
                    }
                };
                let block = p.parse_stmts(opener);
                Ok((first, block))
            })
        })
    }

    fn parse_stmts(&mut self, opener: Token) -> Block {
        let mut stmts: Vec<Stmt> = Vec::new();
        loop {
            self.skip_separators();
            if self.eat(TokenKind::RBrace) {
                break;
            }
            if self.at_block_end() {
                self.unclosed(opener);
                break;
            }

            let start = self.peek().span;
            let before = self.pos;
            let stmt = if self.skip_stray_closer(TokenKind::RBrace) {
                None
            } else {
                self.parse_stmt().ok()
            };
            match stmt {
                Some(stmt) => {
                    stmts.push(stmt);
                    self.skip_trailing_docs();
                    // The next statement may well be fine, so carry on here.
                    if !self.at_stmt_end() {
                        self.expected("a new line or `;`");
                    }
                }
                None => {
                    self.recover_to_stmt(false);
                    if self.pos == before {
                        self.bump();
                    }
                    let span = start.to(self.span_since(start.start));
                    let kind = StmtKind::Error;
                    stmts.push(Stmt { kind, span });
                }
            }
        }

        let tail = match stmts.pop() {
            Some(Stmt {
                kind: StmtKind::Expr(expr),
                ..
            }) => Some(Box::new(expr)),
            Some(other) => {
                stmts.push(other);
                None
            }
            None => None,
        };
        Block {
            stmts,
            tail,
            span: self.span_since(opener.span.start),
        }
    }

    pub(super) fn skip_separators(&mut self) {
        loop {
            self.skip_newlines();
            if !self.eat(TokenKind::Semicolon) {
                return;
            }
        }
    }

    /// Has the code around a block ended, although its `}` was not found?
    pub(super) fn at_block_end(&self) -> bool {
        self.at(TokenKind::Eof) || self.at_item_in_first_column() || self.at_outer_closer()
    }

    pub(super) fn at_stmt_end(&self) -> bool {
        use TokenKind::*;
        matches!(self.peek_kind(), Newline | Semicolon | RBrace)
            || self.at_block_end()
            || self.on_new_line()
    }

    /// Is the next token on a later line than the previous one? Normally a
    /// `Newline` token says so, but an unclosed `(` hides those.
    pub(super) fn on_new_line(&self) -> bool {
        let between = self.prev_end() as usize..self.peek().span.start as usize;
        self.src.get(between).is_some_and(|s| s.contains('\n'))
    }

    /// Skips `/// ...` at the end of a line. One on a later line may document
    /// what follows it.
    pub(super) fn skip_trailing_docs(&mut self) {
        while self.at(TokenKind::DocComment) && !self.on_new_line() {
            self.bump();
        }
    }

    /// Skips to the end of the statement. With `at_comma`, also stops at a
    /// comma, which is where a match arm ends.
    fn recover_to_stmt(&mut self, at_comma: bool) {
        let (mut open, mut braces) = (0usize, 0usize);
        while !self.at(TokenKind::Eof) && !self.at_item_in_first_column() {
            let kind = self.peek_kind();
            // An unclosed `(` must not hide the next statement, but a `let`
            // inside skipped braces belongs to them.
            if braces == 0 && starts_only_stmt(kind) {
                return;
            }
            if open == 0 {
                let separator = matches!(kind, TokenKind::Newline | TokenKind::Semicolon);
                if separator || closes(kind) || (at_comma && kind == TokenKind::Comma) {
                    return;
                }
            }
            if opens(kind) {
                open += 1;
                braces += usize::from(kind == TokenKind::LBrace);
            } else if closes(kind) {
                open = open.saturating_sub(1);
                braces -= usize::from(kind == TokenKind::RBrace && braces > 0);
            }
            self.bump();
        }
    }

    fn skip_to_block_end(&mut self) {
        while !self.at_block_end() && !self.eat(TokenKind::RBrace) {
            self.recover_to_stmt(false);
            if !self.at_block_end() && !self.at(TokenKind::RBrace) {
                self.bump();
            }
        }
    }

    // --- Statements ----------------------------------------------------

    fn parse_stmt(&mut self) -> PResult<Stmt> {
        use Keyword as K;
        let start = self.peek().span.start;
        let kind = match self.peek_kind() {
            TokenKind::Kw(K::Let) => self.parse_let()?,
            TokenKind::Kw(K::Var) => self.parse_var()?,
            TokenKind::Kw(K::While) => self.parse_while()?,
            TokenKind::Kw(K::For) => self.parse_for()?,
            TokenKind::Kw(K::Assert) => self.parse_assert()?,
            _ => self.parse_expr_or_assign()?,
        };
        Ok(Stmt {
            kind,
            span: self.span_since(start),
        })
    }

    /// `let pattern: Type = value`
    fn parse_let(&mut self) -> PResult<StmtKind> {
        self.expect(TokenKind::Kw(Keyword::Let))?;
        let pattern = self.parse_pattern()?;
        let ty = if self.eat(TokenKind::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(TokenKind::Eq)?;
        let value = self.parse_expr()?;
        Ok(StmtKind::Let { pattern, ty, value })
    }

    /// `var name: Type = value`
    fn parse_var(&mut self) -> PResult<StmtKind> {
        self.expect(TokenKind::Kw(Keyword::Var))?;
        let name = self.expect_lower("a variable name")?;
        let ty = if self.eat(TokenKind::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(TokenKind::Eq)?;
        let value = self.parse_expr()?;
        Ok(StmtKind::Var { name, ty, value })
    }

    fn parse_while(&mut self) -> PResult<StmtKind> {
        self.expect(TokenKind::Kw(Keyword::While))?;
        let cond = self.parse_head(Brace::Body)?;
        let invariants = self.parse_invariants()?;
        let body = self.parse_block()?;
        Ok(StmtKind::While {
            cond,
            invariants,
            body,
        })
    }

    fn parse_for(&mut self) -> PResult<StmtKind> {
        self.expect(TokenKind::Kw(Keyword::For))?;
        let pattern = self.parse_pattern()?;
        self.expect(TokenKind::Kw(Keyword::In))?;
        let iter = self.parse_head(Brace::Body)?;
        let invariants = self.parse_invariants()?;
        let body = self.parse_block()?;
        Ok(StmtKind::For {
            pattern,
            iter,
            invariants,
            body,
        })
    }

    /// Any number of `invariant` clauses, each usually on its own line. Leaves
    /// the parser at the body's `{`.
    fn parse_invariants(&mut self) -> PResult<Vec<Expr>> {
        let mut invariants = Vec::new();
        loop {
            self.skip_newlines();
            if !self.eat_keyword(Keyword::Invariant) {
                return Ok(invariants);
            }
            invariants.push(self.parse_clause_predicate()?);
        }
    }

    /// `assert cond` or `assert cond, "message"`
    fn parse_assert(&mut self) -> PResult<StmtKind> {
        self.expect(TokenKind::Kw(Keyword::Assert))?;
        let cond = self.parse_predicate()?;
        let message = if self.eat(TokenKind::Comma) {
            Some(self.parse_plain_string("a message string")?)
        } else {
            None
        };
        Ok(StmtKind::Assert { cond, message })
    }

    /// An expression, or an assignment. Which one is known only at the `=`, so
    /// parse an expression first and then check that it names a place.
    fn parse_expr_or_assign(&mut self) -> PResult<StmtKind> {
        let target = self.parse_expr()?;
        let Some(op) = assign_op(self.peek_kind()) else {
            return Ok(StmtKind::Expr(target));
        };
        let span = target.span;
        let place = into_place(target);
        if place.is_none() {
            self.report(
                Diagnostic::error(
                    codes::INVALID_ASSIGNMENT_TARGET,
                    "cannot assign to this expression",
                    span,
                )
                .with_primary_label("not a variable, field, or element")
                .with_note("use `==` to compare, or `let` to name a value"),
            );
        }
        self.bump();
        let value = self.parse_expr()?;
        Ok(match place {
            Some(place) => StmtKind::Assign { place, op, value },
            None => StmtKind::Error,
        })
    }

    // --- Control flow --------------------------------------------------

    /// An expression in a head, where `{` starts the body.
    fn parse_head(&mut self, brace: Brace) -> PResult<Expr> {
        let ctx = Ctx {
            brace,
            ..Ctx::NORMAL
        };
        self.with_ctx(ctx, Self::parse_expr)
    }

    /// A predicate in a clause that a body follows.
    pub(super) fn parse_clause_predicate(&mut self) -> PResult<Expr> {
        let ctx = Ctx {
            brace: Brace::Body,
            arrow: Arrow::Operator,
            ..Ctx::NORMAL
        };
        self.with_ctx(ctx, Self::parse_expr)
    }

    /// `if a { } else if b { } else { }`, as one flat list of branches. Nesting
    /// each `else if` in the previous one would make a long chain a deep tree.
    pub(super) fn parse_if(&mut self) -> PResult<ExprKind> {
        let mut branches = Vec::new();
        self.expect(TokenKind::Kw(Keyword::If))?;
        loop {
            let cond = self.parse_head(Brace::Body)?;
            self.skip_newlines();
            let body = self.parse_block()?;
            branches.push(IfBranch { cond, body });

            if !self.at_else() {
                let otherwise = None;
                return Ok(ExprKind::If {
                    branches,
                    otherwise,
                });
            }
            self.skip_newlines();
            self.expect(TokenKind::Kw(Keyword::Else))?;
            if !self.eat_keyword(Keyword::If) {
                let otherwise = Some(self.parse_block()?);
                return Ok(ExprKind::If {
                    branches,
                    otherwise,
                });
            }
        }
    }

    /// Is `else` next, possibly on a later line (DECISIONS D-28)?
    fn at_else(&self) -> bool {
        let mut rest = self.tokens[self.pos..].iter();
        let next = rest.find(|t| t.kind != TokenKind::Newline);
        next.is_some_and(|t| t.kind == TokenKind::Kw(Keyword::Else))
    }

    pub(super) fn parse_match(&mut self) -> PResult<ExprKind> {
        self.expect(TokenKind::Kw(Keyword::Match))?;
        let scrutinee = Box::new(self.parse_head(Brace::Body)?);
        self.skip_newlines();
        let opener = self.expect(TokenKind::LBrace)?;
        let arms = self.inside(TokenKind::RBrace, |p| p.parse_arms(opener));
        Ok(ExprKind::Match { scrutinee, arms })
    }

    fn parse_arms(&mut self, opener: Token) -> Vec<Arm> {
        let mut arms = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat(TokenKind::RBrace) {
                return arms;
            }
            if self.at_list_end() {
                self.unclosed(opener);
                return arms;
            }

            let start = self.peek().span;
            let before = self.pos;
            let arm = if self.skip_stray_closer(TokenKind::RBrace) {
                None
            } else {
                self.parse_arm().ok()
            };
            match arm {
                Some(arm) => {
                    // `,` or a new line ends an arm. After a block neither is
                    // needed, because its `}` is a clear end.
                    let block_body = matches!(arm.body.kind, ExprKind::Block(_));
                    arms.push(arm);
                    self.skip_trailing_docs();
                    if self.eat(TokenKind::Comma) || self.at_stmt_end() || block_body {
                        continue;
                    }
                    self.expected("`,` or a new line");
                    continue;
                }
                None => {
                    let error = Expr::new(ExprKind::Error, start);
                    arms.push(Arm {
                        pattern: Pattern {
                            kind: PatternKind::Error,
                            span: start,
                        },
                        guard: None,
                        body: error,
                        span: start,
                    });
                }
            }
            self.recover_to_stmt(true);
            self.eat(TokenKind::Comma);
            if self.pos == before && !self.at(TokenKind::RBrace) && !self.at_list_end() {
                self.bump();
            }
        }
    }

    /// `pattern if guard => body`
    fn parse_arm(&mut self) -> PResult<Arm> {
        let start = self.peek().span.start;
        let pattern = self.parse_pattern()?;
        let guard = if self.eat_keyword(Keyword::If) {
            let ctx = Ctx {
                arrow: Arrow::Ends,
                ..Ctx::NORMAL
            };
            Some(self.with_ctx(ctx, Self::parse_expr)?)
        } else {
            None
        };
        self.expect(TokenKind::FatArrow)?;
        // A block body is complete at its `}`. Otherwise a following arm such
        // as `-1 => ...` would be read as a subtraction from it.
        let body = if self.at(TokenKind::LBrace) {
            let block = self.parse_block()?;
            let span = block.span;
            Expr::new(ExprKind::Block(block), span)
        } else {
            self.with_ctx(Ctx::NORMAL, Self::parse_expr)?
        };
        Ok(Arm {
            pattern,
            guard,
            body,
            span: self.span_since(start),
        })
    }

    /// `handle Gateway with handler { body }`
    pub(super) fn parse_handle(&mut self) -> PResult<ExprKind> {
        self.expect(TokenKind::Kw(Keyword::Handle))?;
        let cap = self.expect_upper("a capability")?;
        self.expect(TokenKind::Kw(Keyword::With))?;
        let handler = Box::new(self.parse_head(Brace::HandleBody)?);
        self.skip_newlines();
        let body = self.parse_block()?;
        Ok(ExprKind::Handle { cap, handler, body })
    }

    /// Does the `{` here start a record in a `handle` head (DECISIONS D-24)?
    /// It does when followed by `..`, `name:`, or `name,`.
    pub(super) fn at_record_in_handle(&self) -> bool {
        let kind_at = |n: usize| self.tokens.get(self.pos + n).map(|t| t.kind);
        match kind_at(1) {
            Some(TokenKind::DotDot) => true,
            Some(TokenKind::LowerIdent) => {
                matches!(kind_at(2), Some(TokenKind::Colon | TokenKind::Comma))
            }
            _ => false,
        }
    }

    /// `fn(x: Int) -> Int { ... }`
    pub(super) fn parse_fn_lambda(&mut self) -> PResult<ExprKind> {
        self.expect(TokenKind::Kw(Keyword::Fn))?;
        let param = |p: &mut Self| {
            let name = p.expect_lower("a parameter name")?;
            p.expect(TokenKind::Colon)?;
            let ty = Some(p.parse_type()?);
            Ok(LambdaParam { name, ty })
        };
        let (open, close) = (TokenKind::LParen, TokenKind::RParen);
        let params = self.comma_list(open, close, param, |_| None)?;
        let ret = if self.eat(TokenKind::Arrow) {
            let ctx = Ctx {
                brace: Brace::Body,
                ..Ctx::NORMAL
            };
            Some(self.with_ctx(ctx, Self::parse_type)?)
        } else {
            None
        };
        let block = self.parse_block()?;
        let span = block.span;
        let body = Box::new(Expr::new(ExprKind::Block(block), span));
        Ok(ExprKind::Lambda(Rc::new(Lambda { params, ret, body })))
    }
}

/// Reads an already parsed expression as something assignable: a name followed
/// by fields and indexes.
fn into_place(mut expr: Expr) -> Option<Place> {
    let span: Span = expr.span;
    let mut path = Vec::new();
    loop {
        let expr_span = expr.span;
        expr = match expr.kind {
            ExprKind::Name(name) => {
                path.reverse();
                let root = crate::ast::Ident::new(name, expr_span);
                return Some(Place { root, path, span });
            }
            ExprKind::Field { base, name } => {
                path.push(PlaceStep::Field(name));
                *base
            }
            ExprKind::Index { base, index } => {
                path.push(PlaceStep::Index(*index));
                *base
            }
            _ => return None,
        };
    }
}
