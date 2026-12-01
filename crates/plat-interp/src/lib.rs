//! # plat-interp: running programs
//!
//! A **tree-walking interpreter** runs a program by walking its tree: to
//! evaluate `a + b`, evaluate `a`, evaluate `b`, and add. It is the simplest
//! way to run a language, and slow compared with the bytecode VM of M6. It
//! stays after that as the reference: the VM and the native backend must give
//! the same results (CLAUDE.md, ground rule 6).
//!
//! - `value`: what programs compute with.
//! - `env`: how names find values.
//! - `ops`: what operators do.
//! - `interp`: the state of a running program, calls, and panics.
//! - `eval`: expressions and statements.
//! - `calls`: functions, closures, constructors, and trailing blocks.
//! - `captures`: which variables a closure keeps.
//! - `decls`: types, traits, and methods.
//! - `members`: records, fields, and methods.
//! - `patterns`: `match`.
//!
//! M1 runs programs without checking types first, so mistakes that M2 will
//! reject are found while running.

mod calls;
mod captures;
mod decls;
pub mod env;
mod eval;
pub mod interp;
mod members;
pub mod ops;
mod patterns;
pub mod value;

pub use env::{AssignError, Env};
pub use interp::{Interp, Panic, STACK_SIZE};
pub use value::{BlockValue, Closure, Constructor, Incomparable, Items, Record, Value, Variant};
