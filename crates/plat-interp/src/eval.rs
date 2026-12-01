//! # Evaluating expressions and statements
//!
//! One method per kind of node, each following the same pattern: evaluate the
//! parts from left to right, then combine the results. The order is part of the
//! language, since parts can have effects.
//!
//! This is the **reference semantics** of Platinum: what this code does is what
//! a program means, and the VM and the native backend must agree.
//!
//! M1 step 10 covers everything except closures, trailing blocks, records,
//! variants, `match`, methods, and `?`, which are step 11.

use num_bigint::BigInt;
use plat_diag::{Span, codes};
use plat_syntax::IntSuffix;
use plat_syntax::ast::{
    Arg, AssignOp, BinaryOp, Block, Expr, ExprKind, Literal, Pattern, PatternKind, Place,
    PlaceStep, Stmt, StmtKind, StrPart, UnaryOp,
};

use crate::env::AssignError;
use crate::interp::{Argument, Eval, Flow, Interp};
use crate::ops::{self, Fault};
use crate::value::{Value, debug, show};

/// A step of an assignment's place, with the index already evaluated.
enum Step {
    Index(Value, Span),
}

impl Interp {
    pub(crate) fn eval(&mut self, e: &Expr) -> Eval {
        self.deeper(e.span, |i| i.eval_now(e))
    }

    fn eval_now(&mut self, e: &Expr) -> Eval {
        match &e.kind {
            ExprKind::Literal(literal) => self.at(e.span, literal_value(literal)),
            ExprKind::Interpolated(parts) => self.interpolate(parts),
            ExprKind::Name(name) => self.lookup(name, e.span),
            ExprKind::SelfValue => self.lookup(&"self".into(), e.span),
            ExprKind::UpperName(name) => match self.constant(name, e.span)? {
                Some(value) => Ok(value),
                None => self.fail(
                    codes::UNKNOWN_NAME,
                    format!("unknown name `{name}`"),
                    e.span,
                ),
            },
            ExprKind::Paren(inner) => self.eval(inner),
            ExprKind::Unary { op, operand } => {
                // The smallest sized integers are written with a `-`, and do
                // not fit without it: `-128i8`.
                if let (
                    UnaryOp::Neg,
                    ExprKind::Literal(Literal::Int {
                        value,
                        suffix: Some(size),
                    }),
                ) = (op, &operand.kind)
                {
                    return self.at(e.span, sized_literal(&-value, *size));
                }
                let value = self.eval(operand)?;
                self.at(e.span, ops::unary(*op, &value))
            }
            ExprKind::Binary { op, lhs, rhs } => self.binary(*op, lhs, rhs, e.span),
            ExprKind::TupleField { base, index } => {
                let value = self.eval(base)?;
                let Value::Tuple(items) = &value else {
                    return self.at(base.span, Err(Fault::expected("a tuple", &value)));
                };
                match items.get(*index as usize) {
                    Some(item) => Ok(item.clone()),
                    None => {
                        let message = format!("this tuple has only {} values", items.len());
                        self.fail(codes::TYPE_MISMATCH, message, e.span)
                    }
                }
            }
            ExprKind::Index { base, index } => {
                let list = self.eval(base)?;
                let at = self.eval(index)?;
                let Value::List(items) = &list else {
                    return self.at(base.span, Err(Fault::expected("a List", &list)));
                };
                let position = self.position(&at, items.len(), index.span)?;
                Ok(items[position].clone())
            }
            ExprKind::Call {
                callee,
                args,
                block,
            } if block.is_none() => {
                let function = self.eval(callee)?;
                let args = self.arguments(args)?;
                self.call_value(function, args, callee.span, e.span)
            }
            ExprKind::List(items) => Ok(Value::list(self.eval_all(items)?)),
            ExprKind::Tuple(items) => Ok(Value::tuple(self.eval_all(items)?)),
            ExprKind::Block(block) => self.eval_block(block),
            ExprKind::If {
                branches,
                otherwise,
            } => {
                for branch in branches {
                    if self.condition(&branch.cond)? {
                        let value = self.eval_block(&branch.body)?;
                        // Without an `else` there is not always a value.
                        return Ok(if otherwise.is_some() {
                            value
                        } else {
                            Value::Unit
                        });
                    }
                }
                match otherwise {
                    Some(block) => self.eval_block(block),
                    None => Ok(Value::Unit),
                }
            }
            ExprKind::Return(value) => {
                let value = match value {
                    Some(value) => self.eval(value)?,
                    None => Value::Unit,
                };
                Err(Flow::Return(value))
            }
            ExprKind::Break => Err(Flow::Break(e.span)),
            ExprKind::Continue => Err(Flow::Continue(e.span)),
            ExprKind::ResultValue => {
                // Contracts are not evaluated until M4.
                self.fail(
                    codes::UNKNOWN_NAME,
                    "`result` only exists in `ensures`",
                    e.span,
                )
            }
            _ => self.fail(
                codes::NOT_SUPPORTED_YET,
                "the interpreter cannot run this yet",
                e.span,
            ),
        }
    }

    fn eval_all(&mut self, items: &[Expr]) -> Eval<Vec<Value>> {
        items.iter().map(|e| self.eval(e)).collect()
    }

    fn interpolate(&mut self, parts: &[StrPart]) -> Eval {
        let mut text = String::new();
        for part in parts {
            match part {
                StrPart::Text(t) => text.push_str(t),
                StrPart::Expr(e) => text.push_str(&show(&self.eval(e)?)),
            }
        }
        Ok(Value::str(&text))
    }

    // --- Operators -------------------------------------------------------

    fn binary(&mut self, op: BinaryOp, lhs: &Expr, rhs: &Expr, span: Span) -> Eval {
        match op {
            // These look at the right side only if they need it.
            BinaryOp::And => Ok(Value::Bool(self.condition(lhs)? && self.condition(rhs)?)),
            BinaryOp::Or => Ok(Value::Bool(self.condition(lhs)? || self.condition(rhs)?)),
            BinaryOp::Implies => Ok(Value::Bool(!self.condition(lhs)? || self.condition(rhs)?)),
            BinaryOp::Pipe => self.pipe(lhs, rhs, span),
            _ => {
                let a = self.eval(lhs)?;
                let b = self.eval(rhs)?;
                self.at(span, ops::binary(op, &a, &b))
            }
        }
    }

    /// `x |> f(a)` means `f(x, a)`, and `x |> f` means `f(x)`.
    fn pipe(&mut self, lhs: &Expr, rhs: &Expr, span: Span) -> Eval {
        let first = Argument {
            name: None,
            value: self.eval(lhs)?,
            span: lhs.span,
        };
        let (callee, rest) = match &rhs.kind {
            ExprKind::Call {
                callee,
                args,
                block,
            } if block.is_none() => (&**callee, args.as_slice()),
            _ => (rhs, &[][..]),
        };
        let function = self.eval(callee)?;
        let mut args = vec![first];
        args.extend(self.arguments(rest)?);
        self.call_value(function, args, callee.span, span)
    }

    /// Evaluates something that must be a `Bool`.
    pub(crate) fn condition(&mut self, e: &Expr) -> Eval<bool> {
        match self.eval(e)? {
            Value::Bool(b) => Ok(b),
            other => self.at(e.span, Err(Fault::expected("Bool", &other))),
        }
    }

    /// A list position from an index.
    fn position(&self, index: &Value, length: usize, span: Span) -> Eval<usize> {
        let Value::Int(n) = index else {
            return self.at(span, Err(Fault::expected("Int", index)));
        };
        match usize::try_from(n).ok().filter(|i| *i < length) {
            Some(i) => Ok(i),
            None => {
                let elements = if length == 1 { "element" } else { "elements" };
                let message =
                    format!("index {n} is out of bounds: the list has {length} {elements}");
                self.fail(codes::INDEX_OUT_OF_BOUNDS, message, span)
            }
        }
    }

    // --- Calls -----------------------------------------------------------

    fn arguments(&mut self, args: &[Arg]) -> Eval<Vec<Argument>> {
        let mut values = Vec::new();
        for arg in args {
            values.push(Argument {
                name: arg.name.as_ref().map(|n| n.name.clone()),
                value: self.eval(&arg.value)?,
                span: arg.value.span,
            });
        }
        Ok(values)
    }

    fn call_value(
        &mut self,
        function: Value,
        args: Vec<Argument>,
        callee: Span,
        span: Span,
    ) -> Eval {
        match function {
            Value::Function(decl) => self.call_function(&decl, args, span),
            other => self.at(callee, Err(Fault::expected("a function", &other))),
        }
    }

    // --- Statements ------------------------------------------------------

    pub(crate) fn eval_block(&mut self, block: &Block) -> Eval {
        self.deeper(block.span, |i| {
            i.scoped(|i| {
                for stmt in &block.stmts {
                    i.stmt(stmt)?;
                }
                match &block.tail {
                    Some(tail) => i.eval(tail),
                    None => Ok(Value::Unit),
                }
            })
        })
    }

    fn stmt(&mut self, stmt: &Stmt) -> Eval<()> {
        match &stmt.kind {
            StmtKind::Let { pattern, value, .. } => {
                let value = self.eval(value)?;
                self.bind(pattern, value)
            }
            StmtKind::Var { name, value, .. } => {
                let value = self.eval(value)?;
                self.env().declare(name.name.clone(), value, true);
                Ok(())
            }
            StmtKind::Assign { place, op, value } => self.assign(place, *op, value, stmt.span),
            StmtKind::While { cond, body, .. } => {
                while self.condition(cond)? {
                    if self.iteration(|i| i.eval_block(body))? {
                        break;
                    }
                }
                Ok(())
            }
            StmtKind::For {
                pattern,
                iter,
                body,
                ..
            } => self.for_loop(pattern, iter, body),
            StmtKind::Assert { cond, message } => self.assert(cond, message.as_deref()),
            StmtKind::Expr(e) => self.eval(e).map(|_| ()),
            // Programs with syntax errors are not run.
            StmtKind::Error => Ok(()),
        }
    }

    /// Runs a loop body. Says whether the loop ends.
    fn iteration(&mut self, body: impl FnOnce(&mut Self) -> Eval) -> Eval<bool> {
        match body(self) {
            Ok(_) | Err(Flow::Continue(_)) => Ok(false),
            Err(Flow::Break(_)) => Ok(true),
            Err(other) => Err(other),
        }
    }

    fn for_loop(&mut self, pattern: &Pattern, iter: &Expr, body: &Block) -> Eval<()> {
        let each = |i: &mut Self, value: Value| {
            i.iteration(|i| {
                i.scoped(|i| {
                    i.bind(pattern, value)?;
                    i.eval_block(body)
                })
            })
        };
        match self.eval(iter)? {
            Value::List(items) => {
                // The loop owns the list too, so changing the variable it came
                // from does not change what the loop visits.
                for item in items.iter() {
                    if each(self, item.clone())? {
                        break;
                    }
                }
            }
            Value::Range(range) => {
                let mut n = range.low.clone();
                while n < range.high || (range.inclusive && n == range.high) {
                    if each(self, Value::Int(n.clone()))? {
                        break;
                    }
                    n += 1;
                }
            }
            other => {
                let fault = Fault::expected("a List or a range", &other);
                return self.at(iter.span, Err(fault));
            }
        }
        Ok(())
    }

    /// Declares the names of a pattern. Other patterns arrive in step 11.
    fn bind(&mut self, pattern: &Pattern, value: Value) -> Eval<()> {
        match &pattern.kind {
            PatternKind::Wildcard => Ok(()),
            PatternKind::Binding(name) => {
                self.env().declare(name.name.clone(), value, false);
                Ok(())
            }
            PatternKind::Tuple(patterns) => match &value {
                Value::Tuple(items) if items.len() == patterns.len() => {
                    for (pattern, item) in patterns.iter().zip(items.iter()) {
                        self.bind(pattern, item.clone())?;
                    }
                    Ok(())
                }
                _ => {
                    let what = format!("a tuple of {}", patterns.len());
                    self.at(pattern.span, Err(Fault::expected(&what, &value)))
                }
            },
            _ => self.fail(
                codes::NOT_SUPPORTED_YET,
                "the interpreter cannot match this pattern yet",
                pattern.span,
            ),
        }
    }

    /// A comparison that fails shows both sides.
    fn assert(&mut self, cond: &Expr, message: Option<&str>) -> Eval<()> {
        let mut notes = Vec::new();
        let holds = match &cond.kind {
            ExprKind::Binary { op, lhs, rhs } if is_comparison(*op) => {
                let a = self.eval(lhs)?;
                let b = self.eval(rhs)?;
                let result = self.at(cond.span, ops::binary(*op, &a, &b))?;
                notes.push(format!("left:  {}", debug(&a)));
                notes.push(format!("right: {}", debug(&b)));
                matches!(result, Value::Bool(true))
            }
            _ => self.condition(cond)?,
        };
        if holds {
            return Ok(());
        }
        let text = match message {
            Some(message) => format!("assertion failed: {message}"),
            None => "assertion failed".to_string(),
        };
        self.fail_with(codes::ASSERTION_FAILED, text, cond.span, notes)
    }

    // --- Assignment --------------------------------------------------------

    /// `place = value`, or `place += value` and the like. The order: indexes
    /// in the place, then the value, and only then the variable is read and
    /// changed. So the value may use the variable.
    fn assign(&mut self, place: &Place, op: AssignOp, value: &Expr, span: Span) -> Eval<()> {
        let mut steps = Vec::new();
        for step in &place.path {
            match step {
                PlaceStep::Index(index) => {
                    let at = self.eval(index)?;
                    steps.push(Step::Index(at, index.span));
                }
                PlaceStep::Field(name) => {
                    return self.fail(
                        codes::NOT_SUPPORTED_YET,
                        "the interpreter cannot assign fields yet",
                        name.span,
                    );
                }
            }
        }
        let value = self.eval(value)?;

        let name = &place.root.name;
        let mut root = match self.env().take(name) {
            Ok(root) => root,
            Err(error) => return self.cannot_assign(error, name, place.root.span),
        };
        let result = self.update(&mut root, &steps, op, value, span);
        // Put the variable back even after a failure: in the REPL, the program
        // goes on. `take` has just succeeded, so this does too.
        let _ = self.env().set(name, root);
        result
    }

    fn cannot_assign(&mut self, error: AssignError, name: &str, span: Span) -> Eval<()> {
        match error {
            AssignError::NotFound => {
                self.fail(codes::UNKNOWN_NAME, format!("unknown name `{name}`"), span)
            }
            AssignError::Immutable => {
                let message = format!("cannot assign to `{name}`");
                let note = format!("declare it with `var {name}` to allow that");
                self.fail_with(codes::ASSIGN_TO_LET, message, span, vec![note])
            }
        }
    }

    /// Changes the part of `target` that `steps` lead to.
    fn update(
        &mut self,
        target: &mut Value,
        steps: &[Step],
        op: AssignOp,
        value: Value,
        span: Span,
    ) -> Eval<()> {
        let Some((step, rest)) = steps.split_first() else {
            let op = match op {
                AssignOp::Set => {
                    *target = value;
                    return Ok(());
                }
                AssignOp::Add => BinaryOp::Add,
                AssignOp::Sub => BinaryOp::Sub,
                AssignOp::Mul => BinaryOp::Mul,
                AssignOp::Div => BinaryOp::Div,
            };
            *target = self.at(span, ops::binary(op, target, &value))?;
            return Ok(());
        };
        match step {
            Step::Index(index, at) => {
                let Value::List(items) = target else {
                    return self.at(*at, Err(Fault::expected("a List", target)));
                };
                let position = self.position(index, items.len(), *at)?;
                // Copies the list only if something else owns it too.
                let items = std::rc::Rc::make_mut(items);
                self.update(&mut items[position], rest, op, value, span)
            }
        }
    }
}

fn is_comparison(op: BinaryOp) -> bool {
    use BinaryOp::*;
    matches!(op, Eq | NotEq | Lt | LtEq | Gt | GtEq)
}

fn literal_value(literal: &Literal) -> Result<Value, Fault> {
    Ok(match literal {
        Literal::Int {
            value,
            suffix: None,
        } => Value::Int(value.clone()),
        Literal::Int {
            value,
            suffix: Some(size),
        } => sized_literal(value, *size)?,
        Literal::Decimal(d) => Value::Decimal(*d),
        Literal::Float(f) => Value::Float(*f),
        Literal::Str(s) => Value::str(s),
        Literal::Bool(b) => Value::Bool(*b),
        Literal::Unit => Value::Unit,
    })
}

fn sized_literal(value: &BigInt, size: IntSuffix) -> Result<Value, Fault> {
    match i128::try_from(value) {
        Ok(n) => ops::sized(n, size),
        Err(_) => Err(Fault::new(
            codes::NUMBER_OVERFLOW,
            format!("{value} does not fit in {}", size.type_name()),
        )),
    }
}
