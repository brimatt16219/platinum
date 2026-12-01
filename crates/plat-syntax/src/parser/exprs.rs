//! # Parsing expressions: Pratt parsing
//!
//! ## The problem
//!
//! `a + b * c` must group as `a + (b * c)`. Plain recursive descent handles
//! that with one function per precedence level, each calling the next tighter
//! one. Platinum has ten levels, so reading a single name would go through ten
//! calls.
//!
//! ## The idea
//!
//! A **Pratt parser** replaces those functions with one loop and a table that
//! gives each operator a level, where a higher level binds tighter.
//! `parse_binary(min)` means: *parse an expression, but stop at any operator
//! looser than `min`*.
//!
//! ```text
//! parse_binary(min):
//!     lhs = parse one operand
//!     while the next token is an operator with level >= min:
//!         consume it
//!         rhs = parse_binary(level + 1)        // only tighter operators
//!         lhs = Binary(lhs, op, rhs)
//! ```
//!
//! For `a + b * c`: read `a`, see `+` (7), and call `parse_binary(8)`. That
//! reads `b`, sees `*` (8), which is not looser than 8, and takes `b * c`. For
//! `a * b + c`, the inner call sees `+` (7), which is looser than 9, and stops,
//! so `a * b` is complete first.
//!
//! **Associativity** is one number. Asking for `level + 1` makes the right side
//! stop at the same operator, so the loop picks it up and groups to the left:
//! `(a - b) - c`. Asking for `level` would group to the right.
//!
//! ## Context
//!
//! Two things depend on where an expression is (`Ctx`): what `{` means
//! (DECISIONS D-24), and what `=>` means. Delimiters reset the first,
//! which is why parentheses allow anything inside.
//!
//! ## Depth
//!
//! The loop makes `1 + 1 + ...` without recursion, yet the tree gets one level
//! deeper each time, because the old `lhs` moves down. `deepen` counts that.

use std::rc::Rc;

use plat_diag::{Diagnostic, Span, codes};

use super::{Arrow, Brace, Ctx, PResult, Parser, literals};
use crate::ast::{
    Arg, BinaryOp, BlockArg, Expr, ExprKind, FieldInit, Ident, Lambda, LambdaParam, Literal,
    StrPart, UnaryOp,
};
use crate::token::{Keyword, Quote, TokenKind};

/// How an operator groups with others of the same level.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Assoc {
    Left,
    Right,
    /// Chaining is an error: `a < b < c`.
    None,
}

/// The precedence table in `spec/02-grammar.md`.
fn binary_op(kind: TokenKind) -> Option<(BinaryOp, u8, Assoc)> {
    use TokenKind as T;
    Some(match kind {
        T::FatArrow => (BinaryOp::Implies, 1, Assoc::Right),
        T::OrOr => (BinaryOp::Or, 2, Assoc::Left),
        T::AndAnd => (BinaryOp::And, 3, Assoc::Left),
        T::EqEq => (BinaryOp::Eq, 4, Assoc::None),
        T::BangEq => (BinaryOp::NotEq, 4, Assoc::None),
        T::Lt => (BinaryOp::Lt, 4, Assoc::None),
        T::LtEq => (BinaryOp::LtEq, 4, Assoc::None),
        T::Gt => (BinaryOp::Gt, 4, Assoc::None),
        T::GtEq => (BinaryOp::GtEq, 4, Assoc::None),
        T::DotDot => (BinaryOp::Range, 5, Assoc::None),
        T::DotDotEq => (BinaryOp::RangeInclusive, 5, Assoc::None),
        T::Pipe => (BinaryOp::Pipe, 6, Assoc::Left),
        T::Plus => (BinaryOp::Add, 7, Assoc::Left),
        T::Minus => (BinaryOp::Sub, 7, Assoc::Left),
        T::Star => (BinaryOp::Mul, 8, Assoc::Left),
        T::Slash => (BinaryOp::Div, 8, Assoc::Left),
        T::Percent => (BinaryOp::Rem, 8, Assoc::Left),
        _ => return None,
    })
}

/// Can this token begin an expression? Decides whether `return` has a value.
fn starts_expr(kind: TokenKind) -> bool {
    use Keyword as K;
    use TokenKind as T;
    match kind {
        T::LowerIdent | T::UpperIdent | T::Int { .. } | T::Decimal | T::Float => true,
        T::Str { .. } | T::RawStr | T::StrStart { .. } => true,
        T::Minus | T::Bang | T::Bar | T::OrOr | T::LParen | T::LBracket | T::LBrace => true,
        T::Kw(kw) => matches!(
            kw,
            K::True
                | K::False
                | K::SelfValue
                | K::Result
                | K::If
                | K::Match
                | K::Handle
                | K::Scope
                | K::Spawn
                | K::Fn
                | K::Return
                | K::Break
                | K::Continue
        ),
        _ => false,
    }
}

/// Can a trailing block follow? Only something that can be called, once.
fn takes_block(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Name(_) | ExprKind::Field { .. } => true,
        ExprKind::Call { block, .. } | ExprKind::MethodCall { block, .. } => block.is_none(),
        _ => false,
    }
}

/// `xs.each` with a block is the method call `xs.each() { ... }`.
fn attach_block(expr: Expr, arg: BlockArg) -> ExprKind {
    let block = Some(Rc::new(arg));
    match expr.kind {
        ExprKind::Call { callee, args, .. } => ExprKind::Call {
            callee,
            args,
            block,
        },
        ExprKind::MethodCall {
            receiver,
            name,
            args,
            ..
        } => ExprKind::MethodCall {
            receiver,
            name,
            args,
            block,
        },
        ExprKind::Field { base, name } => ExprKind::MethodCall {
            receiver: base,
            name,
            args: Vec::new(),
            block,
        },
        kind => ExprKind::Call {
            callee: Box::new(Expr::new(kind, expr.span)),
            args: Vec::new(),
            block,
        },
    }
}

fn error_expr(span: Span) -> Expr {
    Expr::new(ExprKind::Error, span)
}

impl Parser<'_> {
    pub(super) fn parse_expr(&mut self) -> PResult<Expr> {
        self.parse_binary(0)
    }

    /// An expression where `=>` is the implication operator.
    pub(super) fn parse_predicate(&mut self) -> PResult<Expr> {
        let arrow = Arrow::Operator;
        self.with_ctx(Ctx { arrow, ..self.ctx }, Self::parse_expr)
    }

    // --- Operators -----------------------------------------------------

    fn parse_binary(&mut self, min: u8) -> PResult<Expr> {
        self.nested(|p| {
            let mut lhs = p.parse_prefix()?;
            let mut previous_level = None;
            while let Some((op, level, assoc)) = binary_op(p.peek_kind()) {
                let arrow_ends = op == BinaryOp::Implies && p.ctx.arrow == Arrow::Ends;
                if level < min || arrow_ends {
                    break;
                }
                if op == BinaryOp::Implies && p.ctx.arrow == Arrow::Misplaced {
                    p.misplaced_implication();
                }
                if assoc == Assoc::None && previous_level == Some(level) {
                    p.chained_operator(op);
                }
                previous_level = Some(level);

                p.bump();
                p.deepen()?;
                let rhs = p.parse_binary(match assoc {
                    Assoc::Right => level,
                    Assoc::Left | Assoc::None => level + 1,
                })?;
                let span = lhs.span.to(rhs.span);
                let (l, r) = (Box::new(lhs), Box::new(rhs));
                lhs = Expr::new(ExprKind::Binary { op, lhs: l, rhs: r }, span);
            }
            Ok(lhs)
        })
    }

    fn misplaced_implication(&mut self) {
        let span = self.peek().span;
        self.report(
            Diagnostic::error(
                codes::IMPLICATION_OUTSIDE_CONTRACT,
                "`=>` is only an operator in contracts",
                span,
            )
            .with_primary_label("not allowed here")
            .with_note("use `!a || b` for \"a implies b\" in ordinary code"),
        );
    }

    fn chained_operator(&mut self, op: BinaryOp) {
        let span = self.peek().span;
        let (what, label, note) = match op {
            BinaryOp::Range | BinaryOp::RangeInclusive => (
                "ranges cannot be chained",
                "a range already ends here",
                "use parentheses to say what is meant",
            ),
            _ => (
                "comparisons cannot be chained",
                "this would compare the result of a comparison",
                "write `a < b && b < c` to compare both",
            ),
        };
        self.report(
            Diagnostic::error(codes::CHAINED_OPERATOR, what, span)
                .with_primary_label(label)
                .with_note(note),
        );
    }

    /// `-x`, `!x`, or an operand with its postfix operators. Prefix operators
    /// bind looser than postfix ones, so `-x.f` is `-(x.f)`.
    fn parse_prefix(&mut self) -> PResult<Expr> {
        let op = match self.peek_kind() {
            TokenKind::Minus => UnaryOp::Neg,
            TokenKind::Bang => UnaryOp::Not,
            _ => return self.parse_postfix(),
        };
        let start = self.bump().span.start;
        let operand = Box::new(self.nested(Self::parse_prefix)?);
        let span = self.span_since(start);
        Ok(Expr::new(ExprKind::Unary { op, operand }, span))
    }

    /// An operand followed by any number of calls, fields, indexes, and `?`.
    fn parse_postfix(&mut self) -> PResult<Expr> {
        let start = self.peek().span.start;
        let mut expr = self.parse_operand()?;
        loop {
            match self.peek_kind() {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::Dot | TokenKind::Question => {}
                TokenKind::LBrace if self.ctx.brace == Brace::Expr && takes_block(&expr) => {}
                _ => return Ok(expr),
            }
            self.deepen()?;
            if self.at(TokenKind::LBrace) {
                let arg = self.parse_block_arg()?;
                expr = Expr::new(attach_block(expr, arg), self.span_since(start));
                continue;
            }
            let base = Box::new(expr);
            let kind = match self.peek_kind() {
                TokenKind::LParen => ExprKind::Call {
                    callee: base,
                    args: self.parse_args()?,
                    block: None,
                },
                TokenKind::LBracket => {
                    let (open, close) = (TokenKind::LBracket, TokenKind::RBracket);
                    let index = Box::new(self.delimited(open, close, Self::parse_expr)?);
                    ExprKind::Index { base, index }
                }
                TokenKind::Dot => {
                    self.bump();
                    self.parse_member(base)?
                }
                _ => {
                    self.bump();
                    ExprKind::Try(base)
                }
            };
            expr = Expr::new(kind, self.span_since(start));
        }
    }

    /// What follows a `.`: a tuple index, a field, or a method call.
    fn parse_member(&mut self, base: Box<Expr>) -> PResult<ExprKind> {
        if let TokenKind::Int { suffix: None } = self.peek_kind() {
            let text = self.text(self.peek().span);
            // Plain digits only: `pair.0x1` and `pair.1_0` are not indexes.
            let digits = text.bytes().all(|b| b.is_ascii_digit());
            let Some(index) = text.parse().ok().filter(|_| digits) else {
                return Err(self.expected("a tuple index such as `0`"));
            };
            self.bump();
            return Ok(ExprKind::TupleField { base, index });
        }
        let name = self.expect_name_after_dot("a field or method name")?;
        if !self.at(TokenKind::LParen) {
            return Ok(ExprKind::Field { base, name });
        }
        Ok(ExprKind::MethodCall {
            receiver: base,
            name,
            args: self.parse_args()?,
            block: None,
        })
    }

    fn parse_args(&mut self) -> PResult<Vec<Arg>> {
        let arg = |p: &mut Self| {
            let named = p.at(TokenKind::LowerIdent) && p.peek_second_kind() == TokenKind::Colon;
            let name = if named {
                let name = p.expect_lower("an argument name")?;
                p.expect(TokenKind::Colon)?;
                Some(name)
            } else {
                None
            };
            let value = p.parse_expr()?;
            Ok(Arg { name, value })
        };
        self.comma_list(TokenKind::LParen, TokenKind::RParen, arg, |span| {
            let value = error_expr(span);
            Some(Arg { name: None, value })
        })
    }

    // --- Operands ------------------------------------------------------

    fn parse_operand(&mut self) -> PResult<Expr> {
        use Keyword as K;
        use TokenKind as T;
        let start = self.peek().span.start;
        let kind = match self.peek_kind() {
            T::Int { .. } | T::Decimal | T::Float | T::Str { .. } | T::RawStr => {
                ExprKind::Literal(self.parse_literal("a literal")?)
            }
            T::Kw(K::True | K::False) => ExprKind::Literal(self.parse_literal("a literal")?),
            T::StrStart { quote } => self.parse_interpolated(quote)?,
            T::LowerIdent => {
                let token = self.bump();
                ExprKind::Name(self.text(token.span).into())
            }
            T::UpperIdent => {
                let name = self.expect_upper("a name")?;
                let record = match self.ctx.brace {
                    Brace::Expr => self.at(T::LBrace),
                    Brace::Body => false,
                    Brace::HandleBody => self.at(T::LBrace) && self.at_record_in_handle(),
                };
                if record {
                    self.parse_record(name)?
                } else {
                    ExprKind::UpperName(name.name)
                }
            }
            T::Kw(K::SelfValue) => {
                self.bump();
                ExprKind::SelfValue
            }
            T::Kw(K::Result) => {
                self.bump();
                ExprKind::ResultValue
            }
            T::LParen => self.parse_parens()?,
            T::LBracket => {
                let items =
                    self.comma_list(T::LBracket, T::RBracket, Self::parse_expr, |span| {
                        Some(error_expr(span))
                    })?;
                ExprKind::List(items)
            }
            T::Bar | T::OrOr => self.parse_lambda()?,
            T::Kw(K::Return) => {
                self.bump();
                let value = if starts_expr(self.peek_kind()) {
                    Some(Box::new(self.parse_expr()?))
                } else {
                    None
                };
                ExprKind::Return(value)
            }
            T::Kw(K::Break) => {
                self.bump();
                ExprKind::Break
            }
            T::Kw(K::Continue) => {
                self.bump();
                ExprKind::Continue
            }
            T::LBrace if self.ctx.brace == Brace::Expr => ExprKind::Block(self.parse_block()?),
            T::Kw(K::If) => self.parse_if()?,
            T::Kw(K::Match) => self.parse_match()?,
            T::Kw(K::Handle) => self.parse_handle()?,
            T::Kw(K::Scope) => {
                self.bump();
                ExprKind::Scope(self.parse_block()?)
            }
            T::Kw(K::Fn) if !self.at_item_in_first_column() => self.parse_fn_lambda()?,
            T::Kw(K::Spawn) => {
                self.bump();
                ExprKind::Spawn(Box::new(self.parse_expr()?))
            }
            _ => return Err(self.expected("an expression")),
        };
        Ok(Expr::new(kind, self.span_since(start)))
    }

    /// `()`, `(a)`, or a tuple.
    fn parse_parens(&mut self) -> PResult<ExprKind> {
        let start = self.peek().span.start;
        let mut items = self.comma_list(
            TokenKind::LParen,
            TokenKind::RParen,
            Self::parse_expr,
            |span| Some(error_expr(span)),
        )?;
        match items.len() {
            0 => Ok(ExprKind::Literal(Literal::Unit)),
            1 => {
                // `(a,)` is a one-element tuple in some languages.
                let before_close = self.pos.checked_sub(2).map(|i| self.tokens[i].kind);
                if before_close == Some(TokenKind::Comma) {
                    let span = self.span_since(start);
                    self.report(
                        Diagnostic::error(
                            codes::UNEXPECTED_TOKEN,
                            "a tuple needs at least two values",
                            span,
                        )
                        .with_primary_label("remove the `,` to group one value"),
                    );
                }
                Ok(ExprKind::Paren(Box::new(items.remove(0))))
            }
            _ => Ok(ExprKind::Tuple(items)),
        }
    }

    /// `{ ..acct, balance: 0 }`, after the type name.
    fn parse_record(&mut self, name: Ident) -> PResult<ExprKind> {
        let mut update = None;
        let mut at_start = true;
        let part = |p: &mut Self| {
            let first = std::mem::take(&mut at_start);
            if p.at(TokenKind::DotDot) {
                if !first {
                    let message = "`..` must come first in a record".to_string();
                    let label = "move this to the beginning";
                    return Err(p.error_here(codes::UNEXPECTED_TOKEN, message, label));
                }
                p.bump();
                update = Some(Box::new(p.parse_expr()?));
                return Ok(None);
            }
            let name = p.expect_lower("a field name")?;
            let value = if p.eat(TokenKind::Colon) {
                Some(p.parse_expr()?)
            } else {
                None
            };
            Ok(Some(FieldInit { name, value }))
        };
        let (open, close) = (TokenKind::LBrace, TokenKind::RBrace);
        let start = self.peek().span.start;
        let errors_before = self.last_error_pos;
        let parts = self.non_empty_list(open, close, "a field", part, |_| None)?;
        let fields: Vec<FieldInit> = parts.into_iter().flatten().collect();
        if fields.is_empty() && self.last_error_pos == errors_before {
            let span = self.span_since(start);
            self.report(
                Diagnostic::error(
                    codes::UNEXPECTED_TOKEN,
                    "a record update needs at least one field to change",
                    span,
                )
                .with_primary_label("this only copies"),
            );
        }
        Ok(ExprKind::Record {
            name,
            update,
            fields,
        })
    }

    /// `|x, y: Int| body`. `||` is an empty parameter list.
    fn parse_lambda(&mut self) -> PResult<ExprKind> {
        let params = self.parse_bar_params()?;
        let body = Box::new(self.parse_expr()?);
        Ok(ExprKind::Lambda(Rc::new(Lambda {
            params,
            ret: None,
            body,
        })))
    }

    /// Parameters between bars. A type here is a single base type: in
    /// `|x: A| b`, the second `|` must end the list, not start a union
    /// (DECISIONS D-31).
    pub(super) fn parse_bar_params(&mut self) -> PResult<Vec<LambdaParam>> {
        if self.eat(TokenKind::OrOr) {
            return Ok(Vec::new());
        }
        self.expect(TokenKind::Bar)?;
        let mut params = Vec::new();
        while !self.eat(TokenKind::Bar) {
            let name = self.expect_lower("a parameter name")?;
            let ty = if self.eat(TokenKind::Colon) {
                let ctx = Ctx {
                    in_bars: true,
                    ..self.ctx
                };
                Some(self.with_ctx(ctx, Self::parse_base_type)?)
            } else {
                None
            };
            params.push(LambdaParam { name, ty });
            if !self.eat(TokenKind::Comma) && !self.at(TokenKind::Bar) {
                return Err(self.expected("`,` or `|`"));
            }
        }
        Ok(params)
    }

    // --- Interpolated strings --------------------------------------------

    /// `"a #{x} b"`. The lexer guarantees that the pieces are balanced, even
    /// after errors, so a bad expression never spoils the rest of the string.
    fn parse_interpolated(&mut self, quote: Quote) -> PResult<ExprKind> {
        let quotes = match quote {
            Quote::Single => "\"",
            Quote::Triple => "\"\"\"",
        };
        let first = self.bump();
        let text = self.text(first.span);
        let mut texts = vec![text.strip_prefix(quotes).unwrap_or(text)];
        let mut exprs = Vec::new();

        while self.at(TokenKind::InterpStart) {
            exprs.push(self.parse_interpolation());
            let piece = self.peek();
            let text = self.text(piece.span);
            match piece.kind {
                TokenKind::StrMiddle { .. } => {
                    self.bump();
                    texts.push(text);
                }
                TokenKind::StrEnd { .. } => {
                    self.bump();
                    texts.push(text.strip_suffix(quotes).unwrap_or(text));
                }
                _ => return Err(self.expected("the rest of the string")),
            }
        }

        let texts: Vec<String> = match quote {
            Quote::Single => texts.into_iter().map(str::to_string).collect(),
            Quote::Triple => literals::strip_indentation(&texts),
        };
        let mut exprs = exprs.into_iter();
        let mut parts = Vec::new();
        for text in texts {
            let text = literals::decode_escapes(&text);
            if !text.is_empty() {
                parts.push(StrPart::Text(text));
            }
            parts.extend(exprs.next().map(StrPart::Expr));
        }
        Ok(ExprKind::Interpolated(parts))
    }

    /// `#{ expr }`. Always consumes through the `}`.
    fn parse_interpolation(&mut self) -> Expr {
        let start = self.peek().span;
        let (open, close) = (TokenKind::InterpStart, TokenKind::InterpEnd);
        self.delimited(open, close, Self::parse_expr)
            .unwrap_or_else(|_| error_expr(start))
    }
}
