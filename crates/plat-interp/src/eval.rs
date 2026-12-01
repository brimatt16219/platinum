//! # Evaluating expressions and statements
//!
//! One method per kind of node, each following the same pattern: evaluate the
//! parts from left to right, then combine the results. The order is part of the
//! language, since parts can have effects.
//!
//! This is the **reference semantics** of Platinum: what this code does is what
//! a program means, and the VM and the native backend must agree.
//!
//! Every nested expression is a few nested Rust calls, so the size of their
//! stack frames limits how deeply a program can recurse. Rust gives a function
//! room for the variables of all its branches at once, so `eval_now` hands large
//! branches to functions of their own.

use std::rc::Rc;

use num_bigint::BigInt;
use plat_diag::{Span, codes};
use plat_syntax::IntSuffix;
use plat_syntax::ast::{
    Arg, AssignOp, BinaryOp, Block, BlockArg, Expr, ExprKind, FnDecl, Ident, IfBranch, Literal,
    Pattern, Place, PlaceStep, Stmt, StmtKind, StrPart, UnaryOp,
};

use crate::env::AssignError;
use crate::interp::{Argument, Eval, Flow, Interp};
use crate::ops::{self, Fault};
use crate::value::{Value, debug, show};

/// A step from a variable to a part of it, with the index already evaluated.
pub(crate) enum Step {
    Field(Ident),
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
            ExprKind::UpperName(name) => self.upper_name(name, e.span),
            ExprKind::Paren(inner) => self.eval(inner),
            ExprKind::Unary { op, operand } => self.unary(*op, operand, e.span),
            ExprKind::Binary { op, lhs, rhs } => self.binary(*op, lhs, rhs, e.span),
            ExprKind::TupleField { base, index } => self.tuple_field(base, *index, e.span),
            ExprKind::Index { base, index } => self.index(base, index, e.span),
            ExprKind::Call {
                callee,
                args,
                block,
            } => {
                let function = self.callee(callee)?;
                let args = self.arguments(args)?;
                let block = self.block_value(block.as_ref());
                self.call_value(function, args, block, callee.span, e.span)
            }
            ExprKind::MethodCall {
                receiver,
                name,
                args,
                block,
            } => {
                let evaluate = |i: &mut Self| {
                    let args = i.arguments(args)?;
                    Ok((Some(args), i.block_value(block.as_ref())))
                };
                self.eval_member(receiver, name, evaluate, e.span)
            }
            ExprKind::Field { base, name } => {
                self.eval_member(base, name, |_| Ok((None, None)), e.span)
            }
            ExprKind::Try(inner) => {
                let value = self.eval(inner)?;
                self.propagate(value, e.span)
            }
            ExprKind::Lambda(lambda) => Ok(self.closure(lambda)),
            ExprKind::Record {
                name,
                update,
                fields,
            } => self.eval_record(name, update.as_deref(), fields, e.span),
            ExprKind::Match { scrutinee, arms } => self.eval_match(scrutinee, arms, e),
            ExprKind::List(items) => Ok(Value::list(self.eval_all(items)?)),
            ExprKind::Tuple(items) => Ok(Value::tuple(self.eval_all(items)?)),
            ExprKind::Block(block) => self.eval_block(block),
            ExprKind::If {
                branches,
                otherwise,
            } => self.eval_if(branches, otherwise.as_ref()),
            ExprKind::Return(value) => {
                let value = match value {
                    Some(value) => self.eval(value)?,
                    None => Value::Unit,
                };
                Err(self.returning(value))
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

    #[inline(never)]
    fn eval_if(&mut self, branches: &[IfBranch], otherwise: Option<&Block>) -> Eval {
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

    #[inline(never)]
    fn tuple_field(&mut self, base: &Expr, index: u32, span: Span) -> Eval {
        let value = self.eval(base)?;
        let Value::Tuple(items) = &value else {
            return self.at(base.span, Err(Fault::expected("a tuple", &value)));
        };
        match items.get(index as usize) {
            Some(item) => Ok(item.clone()),
            None => {
                let message = format!("this tuple has only {} values", items.len());
                self.fail(codes::TYPE_MISMATCH, message, span)
            }
        }
    }

    #[inline(never)]
    fn index(&mut self, base: &Expr, index: &Expr, span: Span) -> Eval {
        let list = self.eval(base)?;
        let at = self.eval(index)?;
        if let Some(method) = self.operator_method("Index", "index", &list) {
            let args = vec![argument(list, base.span), argument(at, index.span)];
            return self.call_function(&method, args, None, span);
        }
        let Value::List(items) = &list else {
            return self.at(base.span, Err(Fault::expected("a List", &list)));
        };
        let position = self.position(&at, items.len(), index.span)?;
        Ok(items[position].clone())
    }

    /// Leaves the function that the running code belongs to.
    fn returning(&self, value: Value) -> Flow {
        let frame = self.current;
        Flow::Return { frame, value }
    }

    /// `value?`
    pub(crate) fn propagate(&self, value: Value, span: Span) -> Eval {
        if let Value::Variant(v) = &value {
            match (v.type_name.as_deref(), v.name.as_str()) {
                (Some("Result"), "Ok") | (Some("Option"), "Some") => {
                    return Ok(v.fields[0].clone());
                }
                (Some("Result"), "Err") | (Some("Option"), "None") => {
                    return Err(self.returning(value));
                }
                _ => {}
            }
        }
        let fault = Fault::expected("a Result or an Option", &value);
        self.at(span, Err(fault))
    }

    fn eval_all(&mut self, items: &[Expr]) -> Eval<Vec<Value>> {
        items.iter().map(|e| self.eval(e)).collect()
    }

    #[inline(never)]
    fn interpolate(&mut self, parts: &[StrPart]) -> Eval {
        let mut text = String::new();
        for part in parts {
            match part {
                StrPart::Text(t) => text.push_str(t),
                StrPart::Expr(e) => {
                    let value = self.eval(e)?;
                    text.push_str(&self.shown(value, e.span)?);
                }
            }
        }
        Ok(Value::str(&text))
    }

    /// The text of a value: what its type's `impl Show` says, if it has one.
    pub(crate) fn shown(&mut self, value: Value, span: Span) -> Eval<String> {
        let Some(method) = self.operator_method("Show", "show", &value) else {
            return Ok(show(&value));
        };
        let args = vec![argument(value, span)];
        match self.call_function(&method, args, None, span)? {
            Value::Str(text) => Ok(text.to_string()),
            other => self.at(span, Err(Fault::expected("String from `show`", &other))),
        }
    }

    // --- Operators -------------------------------------------------------

    #[inline(never)]
    fn unary(&mut self, op: UnaryOp, operand: &Expr, span: Span) -> Eval {
        // The smallest sized integers are written with a `-`, and do not fit
        // without it: `-128i8`.
        if let (
            UnaryOp::Neg,
            ExprKind::Literal(Literal::Int {
                value,
                suffix: Some(size),
            }),
        ) = (op, &operand.kind)
        {
            return self.at(span, sized_literal(&-value, *size));
        }
        let value = self.eval(operand)?;
        if op == UnaryOp::Neg
            && let Some(method) = self.operator_method("Neg", "neg", &value)
        {
            let args = vec![argument(value, operand.span)];
            return self.call_function(&method, args, None, span);
        }
        self.at(span, ops::unary(op, &value))
    }

    /// The method behind an operator. Only a program's own types have one: those
    /// of numbers are built in.
    fn operator_method(&self, name: &str, method: &str, value: &Value) -> Option<Rc<FnDecl>> {
        if !matches!(value, Value::Record(_) | Value::Variant(_)) {
            return None;
        }
        self.decls
            .trait_method(value.declared_type()?, name, method)
    }

    /// An operator whose two sides have been evaluated.
    fn apply(&mut self, op: BinaryOp, a: Value, b: Value, span: Span) -> Eval {
        let method = match op {
            BinaryOp::Add => self.operator_method("Add", "add", &a),
            BinaryOp::Sub => self.operator_method("Sub", "sub", &a),
            BinaryOp::Mul => self.operator_method("Mul", "mul", &a),
            BinaryOp::Div => self.operator_method("Div", "div", &a),
            _ => None,
        };
        match method {
            Some(method) => {
                let args = vec![argument(a, span), argument(b, span)];
                self.call_function(&method, args, None, span)
            }
            None => self.at(span, ops::binary(op, &a, &b)),
        }
    }

    #[inline(never)]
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
                self.apply(op, a, b, span)
            }
        }
    }

    /// `x |> f(a)` means `f(x, a)`, and `x |> f` means `f(x)`.
    #[inline(never)]
    fn pipe(&mut self, lhs: &Expr, rhs: &Expr, span: Span) -> Eval {
        let first = argument(self.eval(lhs)?, lhs.span);
        let (callee, rest, block) = match &rhs.kind {
            ExprKind::Call {
                callee,
                args,
                block,
            } => (&**callee, args.as_slice(), block.as_ref()),
            ExprKind::MethodCall {
                receiver,
                name,
                args,
                block,
            } => return self.pipe_member(first, receiver, name, args, block.as_ref(), span),
            ExprKind::Field { base, name } => {
                return self.pipe_member(first, base, name, &[], None, span);
            }
            _ => (rhs, &[][..], None),
        };
        let function = self.callee(callee)?;
        let mut args = vec![first];
        args.extend(self.arguments(rest)?);
        let block = self.block_value(block);
        self.call_value(function, args, block, callee.span, span)
    }

    /// `x |> base.f(a)` means `base.f(x, a)`.
    fn pipe_member(
        &mut self,
        first: Argument,
        base: &Expr,
        name: &Ident,
        rest: &[Arg],
        block: Option<&Rc<BlockArg>>,
        span: Span,
    ) -> Eval {
        let evaluate = |i: &mut Self| {
            let mut args = vec![first];
            args.extend(i.arguments(rest)?);
            Ok((Some(args), i.block_value(block)))
        };
        self.eval_member(base, name, evaluate, span)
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

    #[inline(never)]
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

    #[inline(never)]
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

    /// A comparison that fails shows both sides.
    #[inline(never)]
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
    #[inline(never)]
    fn assign(&mut self, place: &Place, op: AssignOp, value: &Expr, span: Span) -> Eval<()> {
        let mut steps = Vec::new();
        for step in &place.path {
            steps.push(match step {
                PlaceStep::Index(index) => Step::Index(self.eval(index)?, index.span),
                PlaceStep::Field(name) => Step::Field(name.clone()),
            });
        }
        let value = self.eval(value)?;

        let name = &place.root.name;
        let mut root = match self.env().take(name) {
            Ok(root) => root,
            Err(error) => return self.cannot_assign(error, name, place.root.span),
        };
        let op = match op {
            AssignOp::Set => None,
            AssignOp::Add => Some(BinaryOp::Add),
            AssignOp::Sub => Some(BinaryOp::Sub),
            AssignOp::Mul => Some(BinaryOp::Mul),
            AssignOp::Div => Some(BinaryOp::Div),
        };
        let result = match (op, self.part(&mut root, &steps)) {
            (_, Err(flow)) => Err(flow),
            (None, Ok(target)) => {
                *target = value;
                Ok(())
            }
            (Some(op), Ok(target)) => {
                let old = target.clone();
                self.apply(op, old, value, span).map(|new| *target = new)
            }
        };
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

    /// The part of `target` that `steps` lead to, ready to be changed. Copies
    /// what something else owns too.
    fn part<'v>(&self, target: &'v mut Value, steps: &[Step]) -> Eval<&'v mut Value> {
        let mut target = target;
        for step in steps {
            target = match (step, target) {
                (Step::Index(index, at), Value::List(items)) => {
                    let position = self.position(index, items.len(), *at)?;
                    &mut Rc::make_mut(items)[position]
                }
                (Step::Field(name), Value::Record(record)) => {
                    let Some(position) = record.index_of(&name.name) else {
                        return self.no_field(&record.type_name, name);
                    };
                    &mut Rc::make_mut(record).fields[position]
                }
                (Step::Index(_, at), other) => {
                    return self.at(*at, Err(Fault::expected("a List", other)));
                }
                (Step::Field(name), other) => return self.no_field(other.type_name(), name),
            };
        }
        Ok(target)
    }

    fn no_field<T>(&self, type_name: &str, field: &Ident) -> Eval<T> {
        let message = format!("{type_name} has no field `{}`", field.name);
        self.fail(codes::UNKNOWN_MEMBER, message, field.span)
    }

    /// The part of `value` that `steps` lead to, only to look at. Never copies
    /// a container.
    pub(crate) fn read(&self, value: &Value, steps: &[Step]) -> Eval {
        let mut value = value;
        for step in steps {
            value = match (step, value) {
                (Step::Index(index, at), Value::List(items)) => {
                    &items[self.position(index, items.len(), *at)?]
                }
                (Step::Field(name), Value::Record(record)) => match record.get(&name.name) {
                    Some(field) => field,
                    None => return self.no_field(&record.type_name, name),
                },
                (Step::Index(_, at), other) => {
                    return self.at(*at, Err(Fault::expected("a List", other)));
                }
                (Step::Field(name), other) => return self.no_field(other.type_name(), name),
            };
        }
        Ok(value.clone())
    }

    /// Replaces a part of `variable` by what `f` makes of it. While `f` runs, it
    /// is the only owner, so it can change the value in place. If `f` fails, the
    /// part is `()` afterwards.
    pub(crate) fn change(
        &mut self,
        variable: &mut Value,
        steps: &[Step],
        f: impl FnOnce(&mut Self, Value) -> Eval,
    ) -> Eval<()> {
        let part = self.part(variable, steps)?;
        let old = std::mem::replace(part, Value::Unit);
        *part = f(self, old)?;
        Ok(())
    }

    /// A variable and the steps to a part of it, if that is what `e` is.
    pub(crate) fn place_of(&mut self, e: &Expr) -> Eval<Option<(Ident, Vec<Step>)>> {
        let (base, step) = match &e.kind {
            ExprKind::Name(name) => return Ok(Some((Ident::new(name.clone(), e.span), vec![]))),
            ExprKind::SelfValue => return Ok(Some((Ident::new("self", e.span), vec![]))),
            ExprKind::Paren(inner) => return self.place_of(inner),
            ExprKind::Field { base, name } => {
                let Some((root, mut steps)) = self.place_of(base)? else {
                    return Ok(None);
                };
                steps.push(Step::Field(name.clone()));
                return Ok(Some((root, steps)));
            }
            ExprKind::Index { base, index } => (base, index),
            _ => return Ok(None),
        };
        let Some((root, mut steps)) = self.place_of(base)? else {
            return Ok(None);
        };
        steps.push(Step::Index(self.eval(step)?, step.span));
        Ok(Some((root, steps)))
    }
}

fn argument(value: Value, span: Span) -> Argument {
    Argument {
        name: None,
        value,
        span,
    }
}

fn is_comparison(op: BinaryOp) -> bool {
    use BinaryOp::*;
    matches!(op, Eq | NotEq | Lt | LtEq | Gt | GtEq)
}

pub(crate) fn literal_value(literal: &Literal) -> Result<Value, Fault> {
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
