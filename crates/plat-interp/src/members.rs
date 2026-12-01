//! # Records, fields, and methods
//!
//! What `x.f` means is decided in the order of `spec/02-grammar.md`:
//!
//! 1. a field `f` of `x`,
//! 2. a method `f` from `impl Type`,
//! 3. a method `f` from `impl Trait for Type`,
//! 4. a function `f` in scope, called with `x` as its first argument.
//!
//! The decision depends on the value, which is why M1 makes it while running
//! (DECISIONS D-27). M2 will know the type and decide in advance.
//!
//! Two kinds of names get a second chance if nothing is found:
//!
//! - `x.f?` means `(x.f)?` if `f` gives a `Result` or an `Option` (D-16).
//! - `x.f!()` means `x = x.f()` (`spec/07-memory.md`).

use std::rc::Rc;

use plat_diag::{Span, codes};
use plat_syntax::ast::{Expr, ExprKind, FieldInit, FnDecl, Ident, Name};

use crate::env::AssignError;
use crate::interp::{Argument, BlockRef, Eval, Interp};
use crate::ops::Fault;
use crate::value::{Items, Record, Value};

/// What `x.f` turned out to be.
enum Member {
    Field(Value),
    Method(Rc<FnDecl>),
    /// A function that takes `x` as its first argument.
    Function(Value),
}

/// `x.f(args) { block }`. `args` is `None` in `x.f`, which has no parentheses.
pub(crate) struct Call<'a> {
    pub name: &'a Ident,
    pub args: Option<Vec<Argument>>,
    pub block: Option<BlockRef>,
    pub span: Span,
}

impl Interp {
    // --- Records -----------------------------------------------------------

    #[inline(never)]
    pub(crate) fn eval_record(
        &mut self,
        name: &Ident,
        update: Option<&Expr>,
        fields: &[FieldInit],
        span: Span,
    ) -> Eval {
        let Some((type_name, field_names)) = self.decls.record(&name.name) else {
            let message = format!("unknown record type `{}`", name.name);
            return self.fail(codes::UNKNOWN_NAME, message, name.span);
        };
        let mut values: Vec<Option<Value>> = vec![None; field_names.len()];
        if let Some(update) = update {
            match self.eval(update)? {
                Value::Record(r) if r.type_name == type_name => {
                    values = r.fields.iter().cloned().map(Some).collect();
                }
                other => {
                    let fault = Fault::expected(&type_name, &other);
                    return self.at(update.span, Err(fault));
                }
            }
        }
        let mut given: Vec<&Name> = Vec::new();
        for field in fields {
            let field_name = &field.name.name;
            let value = match &field.value {
                Some(value) => self.eval(value)?,
                None => self.lookup(field_name, field.name.span)?,
            };
            let problem = match field_names.iter().position(|n| n == field_name) {
                None => format!("{type_name} has no field `{field_name}`"),
                Some(_) if given.contains(&field_name) => {
                    format!("field `{field_name}` is given twice")
                }
                Some(index) => {
                    values[index] = Some(value);
                    given.push(field_name);
                    continue;
                }
            };
            return self.fail(codes::WRONG_FIELDS, problem, field.name.span);
        }
        let mut complete = Vec::new();
        for (value, field_name) in values.into_iter().zip(field_names.iter()) {
            match value {
                Some(value) => complete.push(value),
                None => {
                    let message = format!("field `{field_name}` of {type_name} is missing");
                    return self.fail(codes::WRONG_FIELDS, message, span);
                }
            }
        }
        Ok(Value::Record(Rc::new(Record {
            type_name,
            field_names,
            fields: Items(complete),
        })))
    }

    // --- Members -------------------------------------------------------------

    /// Evaluates `base.name`, `base.name(args)`, or `base.name { ... }`.
    #[inline(never)]
    pub(crate) fn eval_member(
        &mut self,
        base: &Expr,
        name: &Ident,
        evaluate_args: impl FnOnce(&mut Self) -> Eval<(Option<Vec<Argument>>, Option<BlockRef>)>,
        span: Span,
    ) -> Eval {
        // `Money.zero()`: the base is a type, not a value.
        if let ExprKind::UpperName(ty) = &base.kind {
            if let Some(decl) = self.decls.associated(ty, &name.name)
                && !self.has_constant(ty)
            {
                let (args, block) = evaluate_args(self)?;
                return self.call_function(&decl, args.unwrap_or_default(), block, span);
            }
            if self.decls.is_capability(ty) {
                let message = format!("the interpreter cannot use the capability `{ty}` yet");
                return self.fail(codes::NOT_SUPPORTED_YET, message, base.span);
            }
        }

        if name.name.ends_with('!') {
            return self.eval_bang(base, name, evaluate_args, span);
        }
        let receiver = self.eval(base)?;
        let (args, block) = evaluate_args(self)?;
        let call = Call {
            name,
            args,
            block,
            span,
        };
        self.call_member(receiver, call)
    }

    pub(crate) fn call_member(&mut self, receiver: Value, call: Call<'_>) -> Eval {
        let name = &call.name.name;
        if let Some(member) = self.find_member(&receiver, name) {
            return self.use_member(member, receiver, call);
        }
        // `x.f?` as `(x.f)?`.
        if let Some(plain) = name.strip_suffix('?')
            && let Some(member) = self.find_member(&receiver, plain)
        {
            let span = call.span;
            let value = self.use_member(member, receiver, call)?;
            return self.propagate(value, span);
        }
        let message = format!("{} has no field or method `{name}`", receiver.type_name());
        self.fail(codes::UNKNOWN_MEMBER, message, call.name.span)
    }

    fn use_member(&mut self, member: Member, receiver: Value, call: Call<'_>) -> Eval {
        let Call {
            name, args, block, ..
        } = call;
        let (callee, with_receiver) = match member {
            Member::Field(value) if args.is_none() && block.is_none() => return Ok(value),
            Member::Field(value) => (value, false),
            Member::Method(decl) => (Value::Function(decl), true),
            Member::Function(function) => (function, true),
        };
        let mut all = Vec::new();
        if with_receiver {
            all.push(Argument {
                name: None,
                value: receiver,
                span: name.span,
            });
        }
        all.extend(args.unwrap_or_default());
        self.call_value(callee, all, block, name.span, call.span)
    }

    fn find_member(&self, receiver: &Value, name: &str) -> Option<Member> {
        if let Value::Record(r) = receiver
            && let Some(value) = r.get(name)
        {
            return Some(Member::Field(value.clone()));
        }
        // The value inside an opaque type.
        if let Value::Variant(v) = receiver
            && name == "raw"
            && v.type_name.as_ref() == Some(&v.name)
            && v.fields.len() == 1
        {
            return Some(Member::Field(v.fields[0].clone()));
        }
        if let Some(ty) = receiver.declared_type()
            && let Some(decl) = self.decls.method(ty, name)
        {
            return Some(Member::Method(decl));
        }
        // A local function value, or a declared function.
        // Any other variable does not hide a function that can be called.
        if let Some(
            value @ (Value::Closure(_)
            | Value::Function(_)
            | Value::Constructor(_)
            | Value::Block(_)),
        ) = self.env_ref().get(name)
        {
            return Some(Member::Function(value.clone()));
        }
        let decl = self.decls.functions.get(name)?;
        Some(Member::Function(Value::Function(decl.clone())))
    }

    // --- Bang methods ----------------------------------------------------------

    /// `place.f!(args)` means `place = place.f(args)`, unless there really is a
    /// function `f!`.
    fn eval_bang(
        &mut self,
        base: &Expr,
        name: &Ident,
        evaluate_args: impl FnOnce(&mut Self) -> Eval<(Option<Vec<Argument>>, Option<BlockRef>)>,
        span: Span,
    ) -> Eval {
        // The place first, so that its indexes are evaluated once.
        let place = self.place_of(base)?;
        let receiver = match &place {
            Some((root, steps)) => {
                let value = self.lookup(&root.name, root.span)?;
                self.read(&value, steps)?
            }
            None => self.eval(base)?,
        };
        let plain = name.name.trim_end_matches('!');
        let exists = self.find_member(&receiver, &name.name).is_some();
        let place = place.filter(|_| !exists);
        let Some((root, steps)) = place else {
            if !exists {
                let message = format!("`{plain}!` needs a variable to change");
                return self.fail(codes::BANG_NEEDS_VAR, message, base.span);
            }
            let (args, block) = evaluate_args(self)?;
            let call = Call {
                name,
                args,
                block,
                span,
            };
            return self.call_member(receiver, call);
        };
        // Give up this owner, so that the variable is the only one.
        drop(receiver);
        let (args, block) = evaluate_args(self)?;
        let has_block = block.is_some();
        let plain = Ident::new(plain, name.span);
        let call = Call {
            name: &plain,
            args,
            block,
            span,
        };

        let mut variable = match self.env().take(&root.name) {
            Ok(value) => value,
            Err(AssignError::NotFound) => {
                let message = format!("`{}` is not a variable", root.name);
                return self.fail(codes::BANG_NEEDS_VAR, message, root.span);
            }
            Err(AssignError::Immutable) => {
                let message = format!("cannot change `{}`", root.name);
                let note = format!("declare it with `var {}` to allow that", root.name);
                return self.fail_with(codes::BANG_NEEDS_VAR, message, root.span, vec![note]);
            }
        };
        if has_block {
            // The block can see the variable, so it must still be there. This
            // costs a copy, since the method is not the only owner.
            let _ = self.env().set(&root.name, variable.clone());
        }
        let change = |i: &mut Self, old| i.call_member(old, call);
        let result = self.change(&mut variable, &steps, change);
        if result.is_ok() || !has_block {
            // `take` has succeeded, so this does too.
            let _ = self.env().set(&root.name, variable);
        }
        result.map(|()| Value::Unit)
    }
}
