//! # Environments: how names find values
//!
//! An **environment** is the set of variables that exist at some point while a
//! program runs. One `Env` belongs to one call of one function. It is a list of
//! bindings, and a name refers to the *last* binding with that name:
//!
//! ```text
//! fn f(n: Int) {                 n
//!   let x = 1                    n x
//!   if n > 0 {                   n x |          a new scope starts here
//!     let x = 2                  n x | x        this `x` hides the outer one
//!     g(x)
//!   }                            n x            leaving the block drops it
//! }
//! ```
//!
//! Searching from the end gives shadowing for free, and leaving a scope cuts
//! the list back to where the scope began. Functions have few variables, so a
//! linear search is fast enough. (The VM will use positions computed by the
//! compiler instead of names.)
//!
//! ## Moving values out
//!
//! `xs.push!(4)` can change the list in place only if `xs` is its one owner
//! (see `value`). But to call a method, the interpreter needs the list in hand
//! while the variable still holds it, which makes two owners. `take` solves
//! that: it moves the value out of the variable, leaving `()`, until the new
//! value is stored with `set`.

use plat_syntax::ast::Name;

use crate::value::Value;

#[derive(Debug, Clone)]
struct Binding {
    name: Name,
    value: Value,
    /// Declared with `var`.
    mutable: bool,
}

/// Why a variable cannot be assigned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignError {
    NotFound,
    /// Declared with `let`, or a parameter.
    Immutable,
}

/// Marks the beginning of a scope, so that it can be left again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "leave the scope with it"]
pub struct Scope(usize);

/// Bindings that are out of sight for a while. See `hide_since`.
#[derive(Debug)]
#[must_use = "bring the bindings back with it"]
pub struct Hidden(Vec<Binding>);

#[derive(Debug, Clone, Default)]
pub struct Env {
    bindings: Vec<Binding>,
}

impl Env {
    pub fn new() -> Env {
        Env::default()
    }

    // --- Scopes --------------------------------------------------------

    pub fn enter(&self) -> Scope {
        Scope(self.bindings.len())
    }

    /// Drops everything declared since the scope began.
    pub fn leave(&mut self, scope: Scope) {
        self.bindings.truncate(scope.0);
    }

    /// Hides everything declared since a point. A trailing block runs in the
    /// environment it was written in, where it must see only what was declared
    /// before it, even if it is called while inner scopes are open.
    pub fn hide_since(&mut self, scope: Scope) -> Hidden {
        let at = scope.0.min(self.bindings.len());
        Hidden(self.bindings.split_off(at))
    }

    /// Brings hidden bindings back. Scopes opened meanwhile must be closed.
    pub fn unhide(&mut self, hidden: Hidden) {
        self.bindings.extend(hidden.0);
    }

    // --- Variables -----------------------------------------------------

    /// Declares a variable. An older one with the same name is hidden.
    pub fn declare(&mut self, name: Name, value: Value, mutable: bool) {
        self.bindings.push(Binding {
            name,
            value,
            mutable,
        });
    }

    fn find(&mut self, name: &str) -> Option<&mut Binding> {
        let mut bindings = self.bindings.iter_mut().rev();
        bindings.find(|b| b.name.as_str() == name)
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        let mut bindings = self.bindings.iter().rev();
        let found = bindings.find(|b| b.name.as_str() == name)?;
        Some(&found.value)
    }

    fn find_mutable(&mut self, name: &str) -> Result<&mut Binding, AssignError> {
        let binding = self.find(name).ok_or(AssignError::NotFound)?;
        if binding.mutable {
            Ok(binding)
        } else {
            Err(AssignError::Immutable)
        }
    }

    /// Assigns a `var`.
    pub fn set(&mut self, name: &str, value: Value) -> Result<(), AssignError> {
        self.find_mutable(name)?.value = value;
        Ok(())
    }

    /// Moves the value out of a `var`, leaving `()`. See the module docs.
    pub fn take(&mut self, name: &str) -> Result<Value, AssignError> {
        let binding = self.find_mutable(name)?;
        Ok(std::mem::replace(&mut binding.value, Value::Unit))
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;
    use crate::value::debug;

    fn shown(env: &Env, name: &str) -> Option<String> {
        env.get(name).map(debug)
    }

    #[test]
    fn inner_scopes_shadow_and_end() {
        let mut env = Env::new();
        env.declare("x".into(), Value::int(1), false);
        let scope = env.enter();
        assert_eq!(shown(&env, "x"), Some("1".into()));
        env.declare("x".into(), Value::int(2), false);
        env.declare("y".into(), Value::int(3), false);
        assert_eq!(shown(&env, "x"), Some("2".into()));
        env.leave(scope);
        assert_eq!(shown(&env, "x"), Some("1".into()));
        assert_eq!(shown(&env, "y"), None);
    }

    #[test]
    fn only_vars_can_be_assigned() {
        let mut env = Env::new();
        env.declare("a".into(), Value::int(1), true);
        env.declare("b".into(), Value::int(1), false);
        assert_eq!(env.set("a", Value::int(2)), Ok(()));
        assert_eq!(env.set("b", Value::int(2)), Err(AssignError::Immutable));
        assert_eq!(env.set("c", Value::int(2)), Err(AssignError::NotFound));
        assert_eq!(shown(&env, "a"), Some("2".into()));
        assert_eq!(shown(&env, "b"), Some("1".into()));
    }

    /// An inner `let` hides an outer `var`, also for assignment.
    #[test]
    fn assignment_respects_shadowing() {
        let mut env = Env::new();
        env.declare("x".into(), Value::int(1), true);
        let scope = env.enter();
        env.declare("x".into(), Value::int(2), false);
        assert_eq!(env.set("x", Value::int(3)), Err(AssignError::Immutable));
        env.leave(scope);
        assert_eq!(env.set("x", Value::int(3)), Ok(()));
    }

    #[test]
    fn assigning_from_an_inner_scope_lasts() {
        let mut env = Env::new();
        env.declare("total".into(), Value::int(0), true);
        let scope = env.enter();
        assert_eq!(env.set("total", Value::int(5)), Ok(()));
        env.leave(scope);
        assert_eq!(shown(&env, "total"), Some("5".into()));
    }

    /// The point of `take`: without it, every `push!` would copy the list.
    #[test]
    fn taking_leaves_a_single_owner() {
        let mut env = Env::new();
        env.declare("xs".into(), Value::list(vec![Value::int(1)]), true);

        let Some(Value::List(shared)) = env.get("xs").cloned() else {
            panic!("a list")
        };
        assert_eq!(Rc::strong_count(&shared), 2, "the variable owns it too");
        drop(shared);

        let Ok(Value::List(mut owned)) = env.take("xs") else {
            panic!("a list")
        };
        assert_eq!(Rc::strong_count(&owned), 1);
        let before = Rc::as_ptr(&owned);
        Rc::make_mut(&mut owned).push(Value::int(2));
        assert_eq!(before, Rc::as_ptr(&owned), "changed in place");
        assert_eq!(env.set("xs", Value::List(owned)), Ok(()));
        assert_eq!(shown(&env, "xs"), Some("[1, 2]".into()));
    }

    #[test]
    fn hidden_bindings_come_back() {
        let mut env = Env::new();
        env.declare("x".into(), Value::int(1), true);
        let block_written_here = env.enter();
        env.declare("x".into(), Value::int(2), false);

        let hidden = env.hide_since(block_written_here);
        let scope = env.enter();
        env.declare("local".into(), Value::Unit, false);
        assert_eq!(shown(&env, "x"), Some("1".into()));
        assert_eq!(env.set("x", Value::int(9)), Ok(()));
        env.leave(scope);
        env.unhide(hidden);

        assert_eq!(shown(&env, "x"), Some("2".into()));
        assert_eq!(shown(&env, "local"), None);
        env.leave(block_written_here);
        assert_eq!(shown(&env, "x"), Some("9".into()));
    }
}
