//! # Calls
//!
//! Four things can be called. They differ in the variables their code sees, and
//! in what `return` leaves:
//!
//! ```text
//!                  sees                                return leaves
//! function         its parameters                      the function
//! closure          copies, made when it was created    the closure
//! constructor      (no code)
//! trailing block   the caller's variables themselves   the caller
//! ```
//!
//! ## Trailing blocks
//!
//! Suppose `main` calls `each` with a block, and `each` calls the block. The
//! block is part of `main`, so it runs in the **frame** of `main`, even though
//! the frame of `each` is on top:
//!
//! ```text
//! frames:    main | each            `each` runs:       current = each
//!            main | each            the block runs:    current = main
//!            main | each | puts     `puts` runs:       current = puts
//! ```
//!
//! That is why the interpreter remembers which frame is *current*, instead of
//! using the last one. A block cannot outlive the call it was written in,
//! because it is not a value that could be stored, so its frame always exists.
//!
//! `return` inside the block leaves `main`, and with it `each`. So
//! `Flow::Return` says which frame it leaves, and calls in between pass it on.

use std::rc::Rc;

use plat_diag::{Span, codes};
use plat_syntax::ast::{BlockArg, Expr, ExprKind, FnDecl, Lambda, Name, Param, TypeKind};

use crate::captures::names_in;
use crate::env::Env;
use crate::interp::{Argument, BlockRef, Eval, Flow, Interp};
use crate::ops::Fault;
use crate::value::{BlockValue, Closure, Constructor, Items, Value, Variant};

impl Interp {
    // --- Making values that can be called -------------------------------------

    /// Evaluates what is being called.
    pub(crate) fn callee(&mut self, e: &Expr) -> Eval {
        match &e.kind {
            // Not a value, but it can be called.
            ExprKind::Name(name) => match self.env_ref().get(name) {
                Some(Value::Block(block)) => Ok(Value::Block(block.clone())),
                _ => self.eval(e),
            },
            ExprKind::UpperName(name) => {
                if let Some(constant) = self.constant(name, e.span)? {
                    return Ok(constant);
                }
                if let Some(constructor) = self.decls.constructor(name) {
                    return Ok(Value::Constructor(constructor));
                }
                self.not_a_tag(name, e.span)?;
                Ok(Value::Constructor(Rc::new(Constructor {
                    type_name: None,
                    name: name.clone(),
                    fields: Vec::new(),
                })))
            }
            _ => self.eval(e),
        }
    }

    /// An uppercase name that is not called.
    #[inline(never)]
    pub(crate) fn upper_name(&mut self, name: &Name, span: Span) -> Eval {
        if let Some(constant) = self.constant(name, span)? {
            return Ok(constant);
        }
        match self.decls.constructor(name) {
            Some(c) if !c.fields.is_empty() => Ok(Value::Constructor(c)),
            Some(c) => Ok(variant(&c, Vec::new())),
            None => {
                self.not_a_tag(name, span)?;
                Ok(Value::variant(None, name, Vec::new()))
            }
        }
    }

    fn not_a_tag(&self, name: &Name, span: Span) -> Eval<()> {
        if self.decls.is_type(name) || self.decls.is_capability(name) {
            let message = format!("`{name}` is a type, not a value");
            return self.fail(codes::TYPE_MISMATCH, message, span);
        }
        Ok(())
    }

    #[inline(never)]
    pub(crate) fn closure(&mut self, lambda: &Rc<Lambda>) -> Value {
        // The names are the same every time, so find them once. Keeping the
        // lambda alive keeps its address unique.
        let cached = self.names.entry(Rc::as_ptr(lambda));
        let (_, names) =
            cached.or_insert_with(|| (lambda.clone(), names_in(lambda).into_boxed_slice().into()));
        let names = names.clone();
        let mut kept = Vec::new();
        let mut captured = Vec::new();
        for name in names.iter() {
            let value = match self.env_ref().get(name) {
                None => continue,
                // It must not run later. Using it is an error (see `lookup`).
                Some(Value::Block(block)) => Value::Block(Rc::new(BlockValue {
                    arg: block.arg.clone(),
                    home: None,
                })),
                Some(value) => value.clone(),
            };
            kept.push(name.clone());
            captured.push(value);
        }
        Value::Closure(Rc::new(Closure {
            lambda: lambda.clone(),
            names: kept,
            captured: Items(captured),
        }))
    }

    /// A block that is about to be passed to a call.
    pub(crate) fn block_value(&mut self, arg: Option<&Rc<BlockArg>>) -> Option<BlockRef> {
        let home = Some((self.current, self.env().enter()));
        arg.map(|arg| {
            Rc::new(BlockValue {
                arg: arg.clone(),
                home,
            })
        })
    }

    // --- Calling ---------------------------------------------------------------

    pub(crate) fn call_value(
        &mut self,
        callee: Value,
        args: Vec<Argument>,
        block: Option<BlockRef>,
        callee_span: Span,
        span: Span,
    ) -> Eval {
        match callee {
            Value::Function(decl) => self.call_function(&decl, args, block, span),
            Value::Closure(closure) => {
                self.no_block("a closure", block)?;
                self.call_closure(&closure, args, span)
            }
            Value::Constructor(c) => {
                self.no_block(&format!("`{}`", c.name), block)?;
                self.construct(&c, args, span)
            }
            Value::Block(called) => {
                self.no_block("a block", block)?;
                self.call_block(&called, args, callee_span, span)
            }
            other => self.at(callee_span, Err(Fault::expected("a function", &other))),
        }
    }

    fn no_block(&self, what: &str, block: Option<BlockRef>) -> Eval<()> {
        match block {
            None => Ok(()),
            Some(block) => {
                let message = format!("{what} does not take a block");
                self.fail(codes::WRONG_ARGUMENTS, message, block.arg.span)
            }
        }
    }

    #[inline(never)]
    pub(crate) fn call_function(
        &mut self,
        decl: &Rc<FnDecl>,
        args: Vec<Argument>,
        block: Option<BlockRef>,
        span: Span,
    ) -> Eval {
        let Some(body) = &decl.body else {
            let message = format!("`{}` has no body", decl.name.name);
            return self.fail(codes::UNKNOWN_NAME, message, span);
        };
        let mut env = Env::new();
        for (name, value) in self.match_arguments(decl, args, block, span)? {
            env.declare(name, value, false);
        }
        self.in_frame(env, &decl.name.name, span, |i| i.eval_block(body))
    }

    #[inline(never)]
    fn call_closure(&mut self, closure: &Closure, args: Vec<Argument>, span: Span) -> Eval {
        let lambda = &closure.lambda;
        let params = lambda.params.iter().map(|p| p.name.name.clone()).collect();
        let params = self.match_simply("this closure", params, args, span)?;
        let mut env = Env::new();
        let captured = closure.names.iter().zip(closure.captured.iter());
        for (name, value) in captured {
            env.declare(name.clone(), value.clone(), false);
        }
        for (name, value) in params {
            env.declare(name, value, false);
        }
        self.in_frame(env, &"closure".into(), span, |i| i.eval(&lambda.body))
    }

    /// Runs code as a call of its own.
    fn in_frame(
        &mut self,
        env: Env,
        name: &Name,
        span: Span,
        run: impl FnOnce(&mut Self) -> Eval,
    ) -> Eval {
        let caller = self.enter_frame(env, name.clone(), span);
        let frame = self.current;
        let result = match run(self) {
            Err(Flow::Return { frame: to, value }) if to == frame => Ok(value),
            Err(Flow::Break(at) | Flow::Continue(at)) => self.no_loop(at),
            other => other,
        };
        self.leave_frame(caller);
        result
    }

    fn no_loop<T>(&self, at: Span) -> Eval<T> {
        self.fail(codes::JUMP_OUTSIDE_LOOP, "there is no loop here", at)
    }

    /// Runs a block in the frame it was written in. See the module docs.
    #[inline(never)]
    fn call_block(
        &mut self,
        block: &BlockValue,
        args: Vec<Argument>,
        callee_span: Span,
        span: Span,
    ) -> Eval {
        let Some((frame, scope)) = block.home else {
            return self.block_escapes(callee_span);
        };
        let params = block.arg.params.iter().map(|p| p.name.name.clone());
        let params = self.match_simply("this block", params.collect(), args, span)?;

        let caller = std::mem::replace(&mut self.current, frame);
        // Whatever was declared since the block was written is not its concern.
        let hidden = self.env().hide_since(scope);
        let result = self.scoped(|i| {
            for (name, value) in params {
                i.env().declare(name, value, false);
            }
            i.eval_block(&block.arg.body)
        });
        self.env().unhide(hidden);
        self.current = caller;
        match result {
            // It must not end a loop of the function that calls the block.
            Err(Flow::Break(at) | Flow::Continue(at)) => self.no_loop(at),
            other => other,
        }
    }

    pub(crate) fn block_escapes<T>(&self, span: Span) -> Eval<T> {
        let message = "a block can only be called, by the function it is passed to";
        self.fail(codes::BLOCK_ESCAPES, message, span)
    }

    #[inline(never)]
    fn construct(&mut self, c: &Constructor, args: Vec<Argument>, span: Span) -> Eval {
        // A tag is not declared, so it takes whatever it gets.
        if c.type_name.is_none() {
            return Ok(variant(c, args.into_iter().map(|a| a.value).collect()));
        }
        // A field without a name can only be given by position. No argument has
        // an empty name.
        let fields = c.fields.iter();
        let fields: Vec<Name> = fields
            .map(|f| f.clone().unwrap_or_else(|| "".into()))
            .collect();
        let values = self.pair(&format!("`{}`", c.name), &fields, args)?;
        let given = values.iter().flatten().count();
        if given < fields.len() {
            let message = format!("`{}` needs {} values, not {given}", c.name, fields.len());
            return self.fail(codes::WRONG_ARGUMENTS, message, span);
        }
        Ok(variant(c, values.into_iter().flatten().collect()))
    }

    // --- Arguments ---------------------------------------------------------------

    /// Pairs arguments with the names they are for: first by position, then by
    /// name.
    fn pair(&self, callee: &str, names: &[Name], args: Vec<Argument>) -> Eval<Vec<Option<Value>>> {
        let mut values: Vec<Option<Value>> = vec![None; names.len()];
        for (position, arg) in args.into_iter().enumerate() {
            let index = match &arg.name {
                None => Some(position).filter(|p| *p < names.len()),
                Some(name) => names.iter().position(|p| p == name),
            };
            let Some(index) = index else {
                let message = match &arg.name {
                    Some(name) => format!("{callee} has no parameter `{name}`"),
                    None => format!("too many arguments for {callee}"),
                };
                return self.fail(codes::WRONG_ARGUMENTS, message, arg.span);
            };
            if values[index].replace(arg.value).is_some() {
                let message = format!("parameter `{}` is given twice", names[index]);
                return self.fail(codes::WRONG_ARGUMENTS, message, arg.span);
            }
        }
        Ok(values)
    }

    /// Arguments of a closure or a block, which have no names.
    fn match_simply(
        &self,
        callee: &str,
        params: Vec<Name>,
        args: Vec<Argument>,
        span: Span,
    ) -> Eval<Vec<(Name, Value)>> {
        if let Some(arg) = args.iter().find(|a| a.name.is_some()) {
            let message = format!("{callee} takes arguments by position only");
            return self.fail(codes::WRONG_ARGUMENTS, message, arg.span);
        }
        if params.len() != args.len() {
            let (takes, given) = (params.len(), args.len());
            let message = format!("{callee} takes {takes} arguments, not {given}");
            return self.fail(codes::WRONG_ARGUMENTS, message, span);
        }
        let values = args.into_iter().map(|a| a.value);
        Ok(params.into_iter().zip(values).collect())
    }

    /// Arguments of a function. The block goes to the first `block(...)`
    /// parameter that has no argument.
    fn match_arguments(
        &self,
        decl: &FnDecl,
        args: Vec<Argument>,
        block: Option<BlockRef>,
        span: Span,
    ) -> Eval<Vec<(Name, Value)>> {
        let function = format!("`{}`", decl.name.name);
        let params: Vec<Name> = decl.params.iter().map(param_name).collect();
        let mut values = self.pair(&function, &params, args)?;
        if let Some(block) = block {
            let free = decl.params.iter().zip(&mut values);
            let slot = free
                .filter(|(p, value)| takes_block(p) && value.is_none())
                .map(|(_, value)| value)
                .next();
            match slot {
                Some(slot) => *slot = Some(Value::Block(block)),
                None => self.no_block(&function, Some(block))?,
            }
        }
        let mut bound = Vec::new();
        for (name, value) in params.into_iter().zip(values) {
            match value {
                Some(value) => bound.push((name, value)),
                None => {
                    let message = format!("{function} needs an argument for `{name}`");
                    return self.fail(codes::WRONG_ARGUMENTS, message, span);
                }
            }
        }
        Ok(bound)
    }
}

fn variant(c: &Constructor, fields: Vec<Value>) -> Value {
    Value::Variant(Rc::new(Variant {
        type_name: c.type_name.clone(),
        name: c.name.clone(),
        fields: Items(fields),
    }))
}

fn param_name(param: &Param) -> Name {
    match param {
        Param::SelfParam(_) => "self".into(),
        Param::Named { name, .. } => name.name.clone(),
    }
}

fn takes_block(param: &Param) -> bool {
    matches!(param, Param::Named { ty, .. } if matches!(ty.kind, TypeKind::Block { .. }))
}
