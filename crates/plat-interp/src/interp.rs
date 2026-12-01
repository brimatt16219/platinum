//! # The interpreter: state, calls, and errors
//!
//! `Interp` holds everything a running program needs: its functions and
//! constants, and a stack of **frames**, one for each call in progress. Each
//! frame has its own environment, so a function sees its own variables and
//! never its caller's.
//!
//! ## Control flow
//!
//! `return` can appear deep inside an expression, and must then leave several
//! blocks and loops at once. The evaluator is a set of Rust functions calling
//! each other, so it needs a way to leave many of them together. It uses the
//! same mechanism as for errors: evaluating gives a `Result<Value, Flow>`, where
//! `Flow` says why the normal order was left. `?` carries it outward until
//! something handles it:
//!
//! ```text
//! Flow::Break, Flow::Continue     the innermost loop
//! Flow::Return                    the call
//! Flow::Panic                     nobody: the program ends
//! ```
//!
//! ## Panics
//!
//! A panic means that the program has a bug (`spec/06-errors.md`). It is turned
//! into an ordinary diagnostic, with the chain of calls that led to it.
//!
//! ## Deep recursion
//!
//! The evaluator recurses when the program does, so a program that recurses
//! forever would exhaust the interpreter's stack and crash it. Every nested
//! evaluation is counted, and too many of them are a panic. Run the interpreter
//! on a thread with `STACK_SIZE` bytes of stack, or that limit comes too late.

use std::collections::HashMap;
use std::rc::Rc;

use plat_diag::{Code, Diagnostic, Span, codes};
use plat_syntax::ast::{ConstDecl, FnDecl, ItemKind, Name, Param, Program};

use crate::env::{Env, Scope};
use crate::ops::Fault;
use crate::value::Value;

/// How many evaluations may be nested (`PT4006`).
pub(crate) const MAX_DEPTH: u32 = 40_000;

/// The stack that the interpreter needs. One nested evaluation takes up to 11 KB
/// in a debug build and 2.4 KB in a release build (measured in M1 step 10), so
/// `MAX_DEPTH` of them take up to 440 MB. This only reserves addresses: the
/// operating system provides memory as the stack grows.
pub const STACK_SIZE: usize = 1024 * 1024 * 1024;

/// How many calls a panic lists.
const MAX_TRACE: usize = 8;

/// Why evaluation left the normal order.
#[derive(Debug)]
pub(crate) enum Flow {
    Return(Value),
    Break(Span),
    Continue(Span),
    Panic(Box<Panic>),
}

pub(crate) type Eval<T = Value> = Result<T, Flow>;

/// The program has a bug. See the module docs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Panic {
    pub code: Code,
    pub message: String,
    pub span: Span,
    pub notes: Vec<String>,
    /// The calls in progress, innermost first: the function's name, and where
    /// it was called.
    pub trace: Vec<(String, Span)>,
    /// How many more there were.
    pub omitted: usize,
}

impl Panic {
    pub fn to_diagnostic(&self) -> Diagnostic {
        let mut d = Diagnostic::error(self.code, self.message.as_str(), self.span)
            .with_primary_label("the program stopped here");
        for (name, span) in &self.trace {
            d = d.with_label(*span, format!("in this call of `{name}`"));
        }
        for note in &self.notes {
            d = d.with_note(note.as_str());
        }
        if self.omitted > 0 {
            d = d.with_note(format!("{} more calls were in progress", self.omitted));
        }
        d
    }
}

struct Frame {
    env: Env,
    /// The function, and where it was called. Nothing for the outermost frame.
    call: Option<(Name, Span)>,
}

enum Constant {
    Pending(Rc<ConstDecl>),
    /// Being computed, so needing it again means that it depends on itself.
    Computing,
    Done(Value),
}

#[derive(Default)]
pub struct Interp {
    functions: HashMap<Name, Rc<FnDecl>>,
    constants: HashMap<Name, Constant>,
    frames: Vec<Frame>,
    depth: u32,
}

/// A call argument that has been evaluated.
pub(crate) struct Argument {
    pub name: Option<Name>,
    pub value: Value,
    pub span: Span,
}

impl Interp {
    pub fn new() -> Interp {
        let mut interp = Interp::default();
        interp.frames.push(Frame {
            env: Env::new(),
            call: None,
        });
        interp
    }

    /// Makes a program's declarations available. A later declaration replaces
    /// an earlier one with the same name, which the REPL relies on.
    pub fn load(&mut self, program: &Program) {
        for item in &program.items {
            match &item.kind {
                ItemKind::Fn(decl) => {
                    self.functions.insert(decl.name.name.clone(), decl.clone());
                }
                ItemKind::Const(decl) => {
                    let constant = Constant::Pending(Rc::new(decl.clone()));
                    self.constants.insert(decl.name.name.clone(), constant);
                }
                _ => {}
            }
        }
    }

    /// Calls a function from outside, such as `main`. `span` is what a panic
    /// points to if there is no such function.
    pub fn call(&mut self, name: &str, args: Vec<Value>, span: Span) -> Result<Value, Box<Panic>> {
        let result = match self.functions.get(name).cloned() {
            Some(decl) => {
                let args = args.into_iter().map(|value| Argument {
                    name: None,
                    value,
                    span,
                });
                let args = args.collect();
                self.call_function(&decl, args, span)
            }
            None => self.fail(
                codes::UNKNOWN_NAME,
                format!("there is no function `{name}`"),
                span,
            ),
        };
        match result {
            Ok(value) => Ok(value),
            Err(Flow::Panic(panic)) => Err(panic),
            // Handled by every call.
            Err(Flow::Return(value)) => Ok(value),
            Err(Flow::Break(span) | Flow::Continue(span)) => Err(self.panic(
                codes::JUMP_OUTSIDE_LOOP,
                "there is no loop here".into(),
                span,
            )),
        }
    }

    // --- Panics --------------------------------------------------------

    fn panic(&self, code: Code, message: String, span: Span) -> Box<Panic> {
        let calls = self.frames.iter().rev();
        let calls = calls.filter_map(|f| f.call.as_ref());
        let trace = calls.clone().take(MAX_TRACE);
        Box::new(Panic {
            code,
            message,
            span,
            notes: Vec::new(),
            trace: trace.map(|(name, at)| (name.to_string(), *at)).collect(),
            omitted: calls.count().saturating_sub(MAX_TRACE),
        })
    }

    pub(crate) fn fail<T>(&self, code: Code, message: impl Into<String>, span: Span) -> Eval<T> {
        Err(Flow::Panic(self.panic(code, message.into(), span)))
    }

    pub(crate) fn fail_with<T>(
        &self,
        code: Code,
        message: impl Into<String>,
        span: Span,
        notes: Vec<String>,
    ) -> Eval<T> {
        let mut panic = self.panic(code, message.into(), span);
        panic.notes = notes;
        Err(Flow::Panic(panic))
    }

    /// Gives a fault its position.
    pub(crate) fn at<T>(&self, span: Span, result: Result<T, Fault>) -> Eval<T> {
        result.or_else(|fault| {
            let notes = fault.note.into_iter().collect();
            self.fail_with(fault.code, fault.message, span, notes)
        })
    }

    // --- State -----------------------------------------------------------

    /// Runs one nested evaluation, unless there are too many already.
    pub(crate) fn deeper<T>(
        &mut self,
        span: Span,
        f: impl FnOnce(&mut Self) -> Eval<T>,
    ) -> Eval<T> {
        if self.depth >= MAX_DEPTH {
            return self.fail(codes::RECURSION_TOO_DEEP, "recursion is too deep", span);
        }
        self.depth += 1;
        let result = f(self);
        self.depth -= 1;
        result
    }

    /// The environment of the call in progress.
    pub(crate) fn env(&mut self) -> &mut Env {
        // `new` pushes the first frame, and `call_function` pops only the one
        // it pushed, so there is always one.
        &mut self.frames.last_mut().expect("a frame").env
    }

    /// Runs `f` in a new scope, and leaves the scope however `f` ends.
    pub(crate) fn scoped<T>(&mut self, f: impl FnOnce(&mut Self) -> Eval<T>) -> Eval<T> {
        let scope: Scope = self.env().enter();
        let result = f(self);
        self.env().leave(scope);
        result
    }

    // --- Names and calls ---------------------------------------------------

    pub(crate) fn lookup(&mut self, name: &Name, span: Span) -> Eval {
        if let Some(value) = self.env().get(name) {
            return Ok(value.clone());
        }
        if let Some(decl) = self.functions.get(name) {
            return Ok(Value::Function(decl.clone()));
        }
        self.fail(codes::UNKNOWN_NAME, format!("unknown name `{name}`"), span)
    }

    /// The value of a constant, or `None` if there is no such constant. It is
    /// computed the first time it is needed, so declarations can be in any
    /// order.
    pub(crate) fn constant(&mut self, name: &Name, span: Span) -> Eval<Option<Value>> {
        let decl = match self.constants.get(name) {
            None => return Ok(None),
            Some(Constant::Done(value)) => return Ok(Some(value.clone())),
            Some(Constant::Computing) => {
                return self.fail(
                    codes::CYCLIC_CONSTANT,
                    format!("the value of `{name}` depends on itself"),
                    span,
                );
            }
            Some(Constant::Pending(decl)) => decl.clone(),
        };
        self.constants.insert(name.clone(), Constant::Computing);
        // A constant sees no local variables.
        self.frames.push(Frame {
            env: Env::new(),
            call: Some((name.clone(), span)),
        });
        let result = self.eval(&decl.value);
        self.frames.pop();
        match result {
            Ok(value) => {
                let done = Constant::Done(value.clone());
                self.constants.insert(name.clone(), done);
                Ok(Some(value))
            }
            Err(flow) => {
                // Try again next time, which matters in the REPL.
                self.constants.insert(name.clone(), Constant::Pending(decl));
                Err(flow)
            }
        }
    }

    pub(crate) fn call_function(
        &mut self,
        decl: &Rc<FnDecl>,
        args: Vec<Argument>,
        span: Span,
    ) -> Eval {
        let Some(body) = &decl.body else {
            let message = format!("`{}` has no body", decl.name.name);
            return self.fail(codes::UNKNOWN_NAME, message, span);
        };
        let values = self.match_arguments(decl, args, span)?;

        let mut env = Env::new();
        for (name, value) in values {
            env.declare(name, value, false);
        }
        self.frames.push(Frame {
            env,
            call: Some((decl.name.name.clone(), span)),
        });
        let result = match self.eval_block(body) {
            Err(Flow::Return(value)) => Ok(value),
            Err(Flow::Break(at) | Flow::Continue(at)) => {
                self.fail(codes::JUMP_OUTSIDE_LOOP, "there is no loop here", at)
            }
            other => other,
        };
        self.frames.pop();
        result
    }

    /// Pairs arguments with parameters: first by position, then by name.
    fn match_arguments(
        &self,
        decl: &FnDecl,
        args: Vec<Argument>,
        span: Span,
    ) -> Eval<Vec<(Name, Value)>> {
        let function = &decl.name.name;
        let params: Vec<Name> = decl
            .params
            .iter()
            .map(|p| match p {
                Param::SelfParam(_) => "self".into(),
                Param::Named { name, .. } => name.name.clone(),
            })
            .collect();
        let mut values: Vec<Option<Value>> = vec![None; params.len()];
        for (position, arg) in args.into_iter().enumerate() {
            let index = match &arg.name {
                None => Some(position).filter(|p| *p < params.len()),
                Some(name) => params.iter().position(|p| p == name),
            };
            let Some(index) = index else {
                let message = match &arg.name {
                    Some(name) => format!("`{function}` has no parameter `{name}`"),
                    None => format!("too many arguments for `{function}`"),
                };
                return self.fail(codes::WRONG_ARGUMENTS, message, arg.span);
            };
            if values[index].replace(arg.value).is_some() {
                let message = format!("parameter `{}` is given twice", params[index]);
                return self.fail(codes::WRONG_ARGUMENTS, message, arg.span);
            }
        }
        let mut bound = Vec::new();
        for (name, value) in params.into_iter().zip(values) {
            match value {
                Some(value) => bound.push((name, value)),
                None => {
                    let message = format!("`{function}` needs an argument for `{name}`");
                    return self.fail(codes::WRONG_ARGUMENTS, message, span);
                }
            }
        }
        Ok(bound)
    }
}

#[cfg(test)]
mod tests;
