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
//! Flow::Return                    the call that it names (see `calls`)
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
use plat_syntax::ast::{ConstDecl, ItemKind, Lambda, Name, Program};

use crate::decls::Decls;
use crate::env::{Env, Scope};
use crate::ops::Fault;
use crate::value::{BlockValue, Value};

/// How many evaluations may be nested (`PT4006`).
pub(crate) const MAX_DEPTH: u32 = 40_000;

/// The stack that the interpreter needs. One nested evaluation takes up to 9.6 KB
/// in a debug build and 2.5 KB in a release build (measured in M1 step 11), so
/// `MAX_DEPTH` of them take up to 390 MB. This only reserves addresses: the
/// operating system provides memory as the stack grows.
pub const STACK_SIZE: usize = 1024 * 1024 * 1024;

/// How many calls a panic lists.
const MAX_TRACE: usize = 8;

/// Why evaluation left the normal order.
#[derive(Debug)]
pub(crate) enum Flow {
    /// `frame` is the position of the frame of the call that ends.
    Return {
        frame: usize,
        value: Value,
    },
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

pub struct Interp {
    pub(crate) decls: Decls,
    constants: HashMap<Name, Constant>,
    frames: Vec<Frame>,
    /// The frame whose variables the running code sees. Usually the last one,
    /// but see `calls`.
    pub(crate) current: usize,
    depth: u32,
    /// The names in the lambdas that have been evaluated so far.
    pub(crate) names: HashMap<*const Lambda, LambdaNames>,
}

type LambdaNames = (Rc<Lambda>, Rc<[Name]>);

pub(crate) type BlockRef = Rc<BlockValue>;

/// A call argument that has been evaluated.
pub(crate) struct Argument {
    pub name: Option<Name>,
    pub value: Value,
    pub span: Span,
}

impl Default for Interp {
    fn default() -> Interp {
        Interp::new()
    }
}

impl Interp {
    pub fn new() -> Interp {
        let outermost = Frame {
            env: Env::new(),
            call: None,
        };
        Interp {
            decls: Decls::new(),
            constants: HashMap::new(),
            frames: vec![outermost],
            current: 0,
            depth: 0,
            names: HashMap::new(),
        }
    }

    /// Makes a program's declarations available. A later declaration replaces
    /// an earlier one with the same name, which the REPL relies on.
    pub fn load(&mut self, program: &Program) {
        self.decls.load(program);
        for item in &program.items {
            if let ItemKind::Const(decl) = &item.kind {
                let constant = Constant::Pending(Rc::new(decl.clone()));
                self.constants.insert(decl.name.name.clone(), constant);
            }
        }
    }

    /// Calls a function from outside, such as `main`. `span` is what a panic
    /// points to if there is no such function.
    pub fn call(&mut self, name: &str, args: Vec<Value>, span: Span) -> Result<Value, Box<Panic>> {
        let result = match self.decls.functions.get(name).cloned() {
            Some(decl) => {
                let args = args.into_iter().map(|value| Argument {
                    name: None,
                    value,
                    span,
                });
                let args = args.collect();
                self.call_function(&decl, args, None, span)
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
            Err(Flow::Return { value, .. }) => Ok(value),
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
        // `current` is the frame of a call that has not ended, so it exists.
        &mut self.frames[self.current].env
    }

    pub(crate) fn env_ref(&self) -> &Env {
        &self.frames[self.current].env
    }

    /// Begins a call, and returns the frame that was current before.
    pub(crate) fn enter_frame(&mut self, env: Env, name: Name, span: Span) -> usize {
        let call = Some((name, span));
        self.frames.push(Frame { env, call });
        std::mem::replace(&mut self.current, self.frames.len() - 1)
    }

    /// Ends the last call.
    pub(crate) fn leave_frame(&mut self, caller: usize) {
        self.frames.pop();
        self.current = caller;
    }

    /// Runs `f` in a new scope, and leaves the scope however `f` ends.
    pub(crate) fn scoped<T>(&mut self, f: impl FnOnce(&mut Self) -> Eval<T>) -> Eval<T> {
        let scope: Scope = self.env().enter();
        let result = f(self);
        self.env().leave(scope);
        result
    }

    // --- Names -------------------------------------------------------------

    pub(crate) fn lookup(&mut self, name: &Name, span: Span) -> Eval {
        if let Some(value) = self.find(name, span)? {
            return Ok(value);
        }
        // `x?` as `(x)?` (DECISIONS D-16).
        if let Some(plain) = name.strip_suffix('?')
            && let Some(value) = self.find(&plain.into(), span)?
        {
            return self.propagate(value, span);
        }
        self.fail(codes::UNKNOWN_NAME, format!("unknown name `{name}`"), span)
    }

    fn find(&self, name: &Name, span: Span) -> Eval<Option<Value>> {
        match self.env_ref().get(name) {
            Some(Value::Block(_)) => return self.block_escapes(span),
            Some(value) => return Ok(Some(value.clone())),
            None => {}
        }
        let function = self.decls.functions.get(name);
        Ok(function.map(|decl| Value::Function(decl.clone())))
    }

    pub(crate) fn has_constant(&self, name: &Name) -> bool {
        self.constants.contains_key(name)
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
        let caller = self.enter_frame(Env::new(), name.clone(), span);
        let result = match self.eval(&decl.value) {
            Err(Flow::Return { .. }) => {
                let message = "a constant has nothing to return from";
                self.fail(codes::JUMP_OUTSIDE_LOOP, message, decl.value.span)
            }
            Err(Flow::Break(at) | Flow::Continue(at)) => {
                self.fail(codes::JUMP_OUTSIDE_LOOP, "there is no loop here", at)
            }
            other => other,
        };
        self.leave_frame(caller);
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
}

#[cfg(test)]
mod tests;
