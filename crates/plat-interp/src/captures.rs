//! # What a closure captures
//!
//! A closure keeps the values of the variables it uses, as they are when it is
//! created (`spec/07-memory.md`). Which ones? Every name that appears in its
//! body *might* be one of them. This module collects all those names, including
//! ones that the body itself declares. The interpreter then captures those that
//! exist where the closure is created. Capturing a variable that turns out not
//! to be needed is harmless.
//!
//! Capturing only names that appear, instead of the whole environment, matters:
//! a captured value has one more owner, so changing the variable later would
//! have to copy it (see `value`).

use std::collections::HashSet;

use plat_syntax::ast::{
    Arg, Block, Expr, ExprKind, Lambda, Name, PlaceStep, Stmt, StmtKind, StrPart,
};

/// All names in the body of a lambda.
pub(crate) fn names_in(lambda: &Lambda) -> Vec<Name> {
    let mut names = Names::default();
    names.expr(&lambda.body);
    let mut all: Vec<Name> = names.found.into_iter().collect();
    // The order does not matter, but should be the same every time.
    all.sort();
    all
}

#[derive(Default)]
struct Names {
    found: HashSet<Name>,
}

impl Names {
    fn name(&mut self, name: &Name) {
        // `x?` may mean `(x)?` (DECISIONS D-16).
        if let Some(base) = name.strip_suffix('?') {
            self.found.insert(base.into());
        }
        self.found.insert(name.clone());
    }

    fn all(&mut self, exprs: &[Expr]) {
        for e in exprs {
            self.expr(e);
        }
    }

    fn args(&mut self, args: &[Arg]) {
        for arg in args {
            self.expr(&arg.value);
        }
    }

    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Name(name) => self.name(name),
            ExprKind::SelfValue => {
                self.found.insert("self".into());
            }
            ExprKind::Literal(_)
            | ExprKind::UpperName(_)
            | ExprKind::ResultValue
            | ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Error => {}
            ExprKind::Interpolated(parts) => {
                for part in parts {
                    if let StrPart::Expr(e) = part {
                        self.expr(e);
                    }
                }
            }
            ExprKind::Unary { operand, .. } => self.expr(operand),
            ExprKind::Binary { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            ExprKind::Try(inner) | ExprKind::Paren(inner) | ExprKind::Spawn(inner) => {
                self.expr(inner);
            }
            // `x.f` may call a function `f` (the fourth rule for methods).
            ExprKind::Field { base, name } => {
                self.expr(base);
                self.name(&name.name);
            }
            ExprKind::TupleField { base, .. } => self.expr(base),
            ExprKind::Index { base, index } => {
                self.expr(base);
                self.expr(index);
            }
            ExprKind::Call {
                callee,
                args,
                block,
            } => {
                self.expr(callee);
                self.args(args);
                if let Some(block) = block {
                    self.block(&block.body);
                }
            }
            ExprKind::MethodCall {
                receiver,
                name,
                args,
                block,
            } => {
                self.expr(receiver);
                self.name(&name.name);
                self.args(args);
                if let Some(block) = block {
                    self.block(&block.body);
                }
            }
            ExprKind::List(items) | ExprKind::Tuple(items) => self.all(items),
            ExprKind::Record { update, fields, .. } => {
                if let Some(update) = update {
                    self.expr(update);
                }
                for field in fields {
                    match &field.value {
                        Some(value) => self.expr(value),
                        None => self.name(&field.name.name),
                    }
                }
            }
            ExprKind::Lambda(lambda) => self.expr(&lambda.body),
            ExprKind::Block(block) | ExprKind::Scope(block) => self.block(block),
            ExprKind::If {
                branches,
                otherwise,
            } => {
                for branch in branches {
                    self.expr(&branch.cond);
                    self.block(&branch.body);
                }
                if let Some(block) = otherwise {
                    self.block(block);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.expr(scrutinee);
                for arm in arms {
                    if let Some(guard) = &arm.guard {
                        self.expr(guard);
                    }
                    self.expr(&arm.body);
                }
            }
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    self.expr(value);
                }
            }
            ExprKind::Handle { handler, body, .. } => {
                self.expr(handler);
                self.block(body);
            }
        }
    }

    fn block(&mut self, block: &Block) {
        for stmt in &block.stmts {
            self.stmt(stmt);
        }
        if let Some(tail) = &block.tail {
            self.expr(tail);
        }
    }

    fn stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Let { value, .. } | StmtKind::Var { value, .. } => self.expr(value),
            StmtKind::Assign { place, value, .. } => {
                self.name(&place.root.name);
                for step in &place.path {
                    if let PlaceStep::Index(index) = step {
                        self.expr(index);
                    }
                }
                self.expr(value);
            }
            StmtKind::While {
                cond,
                invariants,
                body,
            } => {
                self.expr(cond);
                self.all(invariants);
                self.block(body);
            }
            StmtKind::For {
                iter,
                invariants,
                body,
                ..
            } => {
                self.expr(iter);
                self.all(invariants);
                self.block(body);
            }
            StmtKind::Assert { cond, .. } => self.expr(cond),
            StmtKind::Expr(e) => self.expr(e),
            StmtKind::Error => {}
        }
    }
}
