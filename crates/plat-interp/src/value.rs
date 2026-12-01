//! # Values: what programs compute with
//!
//! ## Value semantics, cheaply
//!
//! In Platinum, `let b = a` behaves as if `a` were copied, whatever its size
//! (`spec/07-memory.md`). Really copying a list on every assignment would be
//! far too slow. So large values sit behind an `Rc`, a pointer that counts how
//! many owners its contents have, and "copying" one only increments the count.
//!
//! Sharing is invisible as long as nobody changes the contents. Before a
//! change, `Rc::make_mut` looks at the count:
//!
//! ```text
//! count 1   nobody else can tell: change it in place
//! count 2+  someone else sees it: copy first, then change the copy
//! ```
//!
//! This is **copy on write**. It is also where Perceus (M6) starts from, which
//! makes the first case happen more often and decides it in the compiler.
//!
//! ## No cycles
//!
//! A value can only contain values that existed before it, so a chain of owners
//! never comes back to its start. That is why counting is enough, and there is
//! no garbage collector.
//!
//! ## Long chains
//!
//! Values can be nested much more deeply than source code, for example a linked
//! list of a million cells built in a loop. Anything that visits a whole value
//! by recursion would overflow the stack on it. That includes Rust's automatic
//! `drop`. So `Items` (the contents of every container) is dropped with a work
//! list instead, and comparing and showing use one too.

use std::cmp::Ordering;
use std::fmt::Write as _;
use std::ops::{Deref, DerefMut};
use std::rc::Rc;

use num_bigint::BigInt;
use plat_syntax::IntSuffix;
use plat_syntax::ast::{BlockArg, FnDecl, Lambda, Name};
use rust_decimal::Decimal;

use crate::env::Scope;

#[derive(Debug, Clone)]
pub enum Value {
    Unit,
    Bool(bool),
    /// `Int` never overflows.
    Int(BigInt),
    /// `I64`, `U8`, and so on. All of them fit in an `i128`.
    Sized(i128, IntSuffix),
    Decimal(Decimal),
    Float(f64),
    Str(Rc<str>),
    List(Rc<Items>),
    Tuple(Rc<Items>),
    Record(Rc<Record>),
    Variant(Rc<Variant>),
    Range(Rc<RangeValue>),
    Function(Rc<FnDecl>),
    Closure(Rc<Closure>),
    /// A variant with fields that it does not have yet, such as `Some`.
    Constructor(Rc<Constructor>),
    /// A trailing block. Not a value of the language: it can only be called.
    Block(Rc<BlockValue>),
}

/// A record such as `Money { cents: 1250, ccy: USD }`.
#[derive(Debug, Clone)]
pub struct Record {
    pub type_name: Name,
    /// Shared by all records of the type, in declaration order.
    pub field_names: Rc<[Name]>,
    pub fields: Items,
}

impl Record {
    /// The position of a field.
    pub fn index_of(&self, field: &str) -> Option<usize> {
        self.field_names.iter().position(|n| n.as_str() == field)
    }

    pub fn get(&self, field: &str) -> Option<&Value> {
        self.fields.get(self.index_of(field)?)
    }
}

/// A variant such as `Circle(1.0f)`, or a tag such as `NotFound`.
#[derive(Debug, Clone)]
pub struct Variant {
    /// The declared type, or `None` for a tag, which has no declaration.
    pub type_name: Option<Name>,
    pub name: Name,
    pub fields: Items,
}

#[derive(Debug, Clone)]
pub struct RangeValue {
    pub low: BigInt,
    pub high: BigInt,
    pub inclusive: bool,
}

/// A first-class function value: code, and the variables it uses. They are
/// captured by value, when the closure is created (`spec/07-memory.md`).
#[derive(Debug, Clone)]
pub struct Closure {
    pub lambda: Rc<Lambda>,
    pub names: Vec<Name>,
    /// One for each name.
    pub captured: Items,
}

/// Makes variants. It can be called like a function.
#[derive(Debug, Clone)]
pub struct Constructor {
    /// `None` for a tag.
    pub type_name: Option<Name>,
    pub name: Name,
    pub fields: Vec<Option<Name>>,
}

/// A trailing block, as the function it is passed to sees it.
#[derive(Debug, Clone)]
pub struct BlockValue {
    pub arg: Rc<BlockArg>,
    /// The call it was written in (the position of its frame), and which of
    /// that call's variables it can see. `None` once a closure has captured it,
    /// because the closure may outlive the call.
    pub home: Option<(usize, Scope)>,
}

impl Value {
    pub fn int(n: impl Into<BigInt>) -> Value {
        Value::Int(n.into())
    }

    pub fn str(s: &str) -> Value {
        Value::Str(s.into())
    }

    pub fn list(items: Vec<Value>) -> Value {
        Value::List(Rc::new(Items(items)))
    }

    pub fn tuple(items: Vec<Value>) -> Value {
        Value::Tuple(Rc::new(Items(items)))
    }

    /// A value of a declared variant type, or a tag if `type_name` is `None`.
    pub fn variant(type_name: Option<&str>, name: &str, fields: Vec<Value>) -> Value {
        Value::Variant(Rc::new(Variant {
            type_name: type_name.map(Name::from),
            name: name.into(),
            fields: Items(fields),
        }))
    }

    pub fn some(value: Value) -> Value {
        Value::variant(Some("Option"), "Some", vec![value])
    }

    pub fn none() -> Value {
        Value::variant(Some("Option"), "None", Vec::new())
    }

    pub fn ok(value: Value) -> Value {
        Value::variant(Some("Result"), "Ok", vec![value])
    }

    pub fn err(value: Value) -> Value {
        Value::variant(Some("Result"), "Err", vec![value])
    }

    /// What kind of value this is, for error messages.
    pub fn type_name(&self) -> &str {
        match self {
            Value::Unit => "Unit",
            Value::Bool(_) => "Bool",
            Value::Int(_) => "Int",
            Value::Sized(_, size) => size.type_name(),
            Value::Decimal(_) => "Decimal",
            Value::Float(_) => "Float",
            Value::Str(_) => "String",
            Value::List(_) => "List",
            Value::Tuple(_) => "tuple",
            Value::Record(r) => &r.type_name,
            Value::Variant(v) => v.type_name.as_ref().unwrap_or(&v.name),
            Value::Range(_) => "range",
            Value::Function(_) | Value::Closure(_) | Value::Constructor(_) => "function",
            Value::Block(_) => "block",
        }
    }

    /// The type that `impl` would name, if it has a name.
    pub fn declared_type(&self) -> Option<&str> {
        match self {
            Value::Variant(v) => v.type_name.as_ref().map(Name::as_str),
            Value::Tuple(_)
            | Value::Range(_)
            | Value::Function(_)
            | Value::Closure(_)
            | Value::Constructor(_)
            | Value::Block(_) => None,
            _ => Some(self.type_name()),
        }
    }
}

// --- Containers ----------------------------------------------------------------

/// The contents of a container. Use it like a `Vec`.
#[derive(Debug, Clone, Default)]
pub struct Items(pub Vec<Value>);

impl Deref for Items {
    type Target = Vec<Value>;

    fn deref(&self) -> &Vec<Value> {
        &self.0
    }
}

impl DerefMut for Items {
    fn deref_mut(&mut self) -> &mut Vec<Value> {
        &mut self.0
    }
}

/// Drops nested values one after the other instead of inside each other. See
/// the module docs.
impl Drop for Items {
    fn drop(&mut self) {
        let mut work = std::mem::take(&mut self.0);
        while let Some(mut value) = work.pop() {
            // If this is the last owner, move the contents to the work list,
            // so that dropping `value` finds it empty. Otherwise dropping it
            // only decrements the count.
            if let Some(inner) = value.contents_if_unique() {
                work.append(inner);
            }
        }
    }
}

impl Value {
    fn contents_if_unique(&mut self) -> Option<&mut Vec<Value>> {
        Some(match self {
            Value::List(rc) | Value::Tuple(rc) => &mut Rc::get_mut(rc)?.0,
            Value::Record(rc) => &mut Rc::get_mut(rc)?.fields.0,
            Value::Variant(rc) => &mut Rc::get_mut(rc)?.fields.0,
            Value::Closure(rc) => &mut Rc::get_mut(rc)?.captured.0,
            _ => return None,
        })
    }
}

// --- Comparing -------------------------------------------------------------------

/// Two values that cannot be compared, such as a `Bool` and a `String`, or
/// functions. The type checker will reject these (M2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Incomparable {
    pub left: String,
    pub right: String,
}

impl Incomparable {
    fn new(a: &Value, b: &Value) -> Incomparable {
        Incomparable {
            left: a.type_name().to_string(),
            right: b.type_name().to_string(),
        }
    }
}

/// `a == b`.
pub fn equal(a: &Value, b: &Value) -> Result<bool, Incomparable> {
    let mut work = vec![(a, b)];
    while let Some((a, b)) = work.pop() {
        let same = match (a, b) {
            (Value::Unit, Value::Unit) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Sized(a, x), Value::Sized(b, y)) if x == y => a == b,
            (Value::Decimal(a), Value::Decimal(b)) => a == b,
            (Value::Float(a), Value::Float(b)) => a == b,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::List(x), Value::List(y)) => {
                work.extend(x.iter().zip(y.iter()).rev());
                x.len() == y.len()
            }
            (Value::Tuple(x), Value::Tuple(y)) if x.len() == y.len() => {
                work.extend(x.iter().zip(y.iter()).rev());
                true
            }
            (Value::Record(x), Value::Record(y)) if x.type_name == y.type_name => {
                work.extend(x.fields.iter().zip(y.fields.iter()).rev());
                true
            }
            (Value::Variant(x), Value::Variant(y)) if x.type_name == y.type_name => {
                work.extend(x.fields.iter().zip(y.fields.iter()).rev());
                x.name == y.name && x.fields.len() == y.fields.len()
            }
            // A union can contain tags and one declared type.
            (Value::Variant(x), Value::Variant(y))
                if x.type_name.is_none() || y.type_name.is_none() =>
            {
                false
            }
            (Value::Range(x), Value::Range(y)) => {
                (&x.low, &x.high, x.inclusive) == (&y.low, &y.high, y.inclusive)
            }
            _ => return Err(Incomparable::new(a, b)),
        };
        if !same {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The order of two values, or `None` if there is none, as for the `Float` NaN.
/// Lists and tuples are ordered by their first difference.
pub fn compare(a: &Value, b: &Value) -> Result<Option<Ordering>, Incomparable> {
    let mut work = vec![(a, b)];
    // If one list is the start of the other, the shorter one comes first. The
    // lengths matter only once everything inside has compared equal.
    let mut lengths: Vec<(usize, Ordering)> = Vec::new();
    loop {
        while let Some(&(depth, order)) = lengths.last() {
            if depth != work.len() {
                break;
            }
            lengths.pop();
            if order != Ordering::Equal {
                return Ok(Some(order));
            }
        }
        let Some((a, b)) = work.pop() else {
            return Ok(Some(Ordering::Equal));
        };
        let order = match (a, b) {
            (Value::Unit, Value::Unit) => Ordering::Equal,
            (Value::Bool(a), Value::Bool(b)) => a.cmp(b),
            (Value::Int(a), Value::Int(b)) => a.cmp(b),
            (Value::Sized(a, x), Value::Sized(b, y)) if x == y => a.cmp(b),
            (Value::Decimal(a), Value::Decimal(b)) => a.cmp(b),
            (Value::Float(a), Value::Float(b)) => match a.partial_cmp(b) {
                Some(order) => order,
                None => return Ok(None),
            },
            (Value::Str(a), Value::Str(b)) => a.cmp(b),
            (Value::List(x), Value::List(y)) => {
                lengths.push((work.len(), x.len().cmp(&y.len())));
                work.extend(x.iter().zip(y.iter()).rev());
                Ordering::Equal
            }
            (Value::Tuple(x), Value::Tuple(y)) if x.len() == y.len() => {
                work.extend(x.iter().zip(y.iter()).rev());
                Ordering::Equal
            }
            _ => return Err(Incomparable::new(a, b)),
        };
        if order != Ordering::Equal {
            return Ok(Some(order));
        }
    }
}

// --- Showing ---------------------------------------------------------------------

/// How a value appears in `"#{value}"` and `puts`: a string as its text, and
/// everything else as in `debug`, except that numbers have no suffix.
pub fn show(value: &Value) -> String {
    match value {
        Value::Str(s) => s.to_string(),
        Value::Float(f) => format!("{f:?}"),
        Value::Decimal(d) => d.to_string(),
        Value::Sized(n, _) => n.to_string(),
        other => debug(other),
    }
}

/// A value in Platinum syntax, as the REPL and error messages show it. Reading
/// it back gives the same value, where the language has a way to write it.
pub fn debug(value: &Value) -> String {
    enum Piece<'a> {
        Value(&'a Value),
        Text(&'a str),
    }
    /// Adds `items` in reverse, since the work list is a stack.
    fn push_all<'a>(work: &mut Vec<Piece<'a>>, items: &'a [Value], close: &'a str) {
        work.push(Piece::Text(close));
        for (i, item) in items.iter().enumerate().rev() {
            work.push(Piece::Value(item));
            if i > 0 {
                work.push(Piece::Text(", "));
            }
        }
    }

    let mut out = String::new();
    let mut work = vec![Piece::Value(value)];
    while let Some(piece) = work.pop() {
        let value = match piece {
            Piece::Text(s) => {
                out.push_str(s);
                continue;
            }
            Piece::Value(value) => value,
        };
        match value {
            Value::Unit => out.push_str("()"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Int(n) => out.push_str(&n.to_string()),
            Value::Sized(n, size) => {
                out.push_str(&format!("{n}{}", size.type_name().to_lowercase()));
            }
            Value::Decimal(d) => {
                out.push_str(&d.to_string());
                // Without a point it would be an Int.
                if d.scale() == 0 {
                    out.push_str(".0");
                }
            }
            Value::Float(f) if f.is_finite() => out.push_str(&format!("{f:?}f")),
            Value::Float(f) => out.push_str(&f.to_string()),
            Value::Str(s) => quote(s, &mut out),
            Value::List(items) => {
                out.push('[');
                push_all(&mut work, items, "]");
            }
            Value::Tuple(items) => {
                out.push('(');
                push_all(&mut work, items, ")");
            }
            Value::Record(r) => {
                out.push_str(&format!("{} {{ ", r.type_name));
                work.push(Piece::Text(" }"));
                let fields = r.field_names.iter().zip(r.fields.iter()).enumerate();
                for (i, (name, field)) in fields.rev() {
                    work.push(Piece::Value(field));
                    work.push(Piece::Text(": "));
                    work.push(Piece::Text(name));
                    if i > 0 {
                        work.push(Piece::Text(", "));
                    }
                }
            }
            Value::Variant(v) => {
                out.push_str(&v.name);
                if !v.fields.is_empty() {
                    out.push('(');
                    push_all(&mut work, &v.fields, ")");
                }
            }
            Value::Range(r) => {
                let dots = if r.inclusive { "..=" } else { ".." };
                out.push_str(&format!("{}{dots}{}", r.low, r.high));
            }
            Value::Function(f) => out.push_str(&format!("<fn {}>", f.name.name)),
            Value::Closure(_) => out.push_str("<fn>"),
            Value::Constructor(c) => out.push_str(&format!("<fn {}>", c.name)),
            Value::Block(_) => out.push_str("<block>"),
        }
    }
    out
}

/// A string literal with this value.
fn quote(text: &str, out: &mut String) {
    out.push('"');
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            // Otherwise it would be an interpolation.
            '#' if chars.peek() == Some(&'{') => out.push_str("\\#"),
            c if c.is_control() => {
                // Writing to a String cannot fail.
                let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests;
