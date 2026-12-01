//! # Matching patterns
//!
//! Matching a value against a pattern answers two questions at once: does it
//! fit, and if so, what do the pattern's names stand for? The names are collected
//! first and declared only after the whole pattern fits, so a pattern that fails
//! halfway leaves nothing behind.
//!
//! A constructor that is not the value's own simply does not fit, whatever its
//! type, because a tag union can mix types. Comparing different types of
//! literals is a mistake, though, as it is for `==`.

use std::cmp::Ordering;

use plat_diag::codes;
use plat_syntax::ast::{Arm, Expr, Literal, Name, Pattern, PatternKind};

use crate::eval::literal_value;
use crate::interp::{Eval, Interp};
use crate::ops::Fault;
use crate::value::{Value, compare, debug, equal};

pub(crate) type Bindings = Vec<(Name, Value)>;

impl Interp {
    /// Declares the names of a pattern that must fit, as in `let`.
    pub(crate) fn bind(&mut self, pattern: &Pattern, value: Value) -> Eval<()> {
        let mut bindings = Vec::new();
        if !self.fits(pattern, &value, &mut bindings)? {
            let message = format!("this pattern does not match {}", debug(&value));
            return self.fail(codes::NOT_EXHAUSTIVE, message, pattern.span);
        }
        self.declare_all(bindings);
        Ok(())
    }

    fn declare_all(&mut self, bindings: Bindings) {
        for (name, value) in bindings {
            self.env().declare(name, value, false);
        }
    }

    pub(crate) fn eval_match(&mut self, scrutinee: &Expr, arms: &[Arm], e: &Expr) -> Eval {
        let value = self.eval(scrutinee)?;
        for arm in arms {
            let mut bindings = Vec::new();
            if !self.fits(&arm.pattern, &value, &mut bindings)? {
                continue;
            }
            // `None` if the guard says no.
            let result = self.scoped(|i| {
                i.declare_all(bindings);
                if let Some(guard) = &arm.guard
                    && !i.condition(guard)?
                {
                    return Ok(None);
                }
                i.eval(&arm.body).map(Some)
            })?;
            if let Some(result) = result {
                return Ok(result);
            }
        }
        let message = format!("no arm matches {}", debug(&value));
        self.fail(codes::NOT_EXHAUSTIVE, message, e.span)
    }

    fn fits(&self, pattern: &Pattern, value: &Value, out: &mut Bindings) -> Eval<bool> {
        match &pattern.kind {
            PatternKind::Wildcard => Ok(true),
            PatternKind::Binding(name) => {
                out.push((name.name.clone(), value.clone()));
                Ok(true)
            }
            PatternKind::Literal(literal) => {
                let expected = self.at(pattern.span, literal_value(literal))?;
                let same = equal(value, &expected).map_err(Fault::from);
                self.at(pattern.span, same)
            }
            PatternKind::Range {
                low,
                high,
                inclusive,
            } => {
                let at_least = self
                    .ordered(pattern, low, value)?
                    .is_some_and(Ordering::is_ge);
                let high = self.ordered(pattern, high, value)?;
                let below = high.is_some_and(|o| o.is_lt() || (*inclusive && o.is_eq()));
                Ok(at_least && below)
            }
            PatternKind::Constructor { name, args } => {
                let Value::Variant(v) = value else {
                    let fault = Fault::expected(&format!("a value for `{}`", name.name), value);
                    return self.at(pattern.span, Err(fault));
                };
                let declared = self.decls.constructor(&name.name);
                let type_name = declared.and_then(|c| c.type_name.clone());
                if v.name != name.name || v.type_name != type_name {
                    return Ok(false);
                }
                if v.fields.len() != args.len() {
                    let message = format!(
                        "`{}` has {} fields, but this pattern has {}",
                        v.name,
                        v.fields.len(),
                        args.len()
                    );
                    return self.fail(codes::WRONG_ARGUMENTS, message, pattern.span);
                }
                self.all_fit(args, &v.fields, out)
            }
            PatternKind::Record { name, fields, .. } => {
                let declared = self.decls.record(&name.name).map(|(name, _)| name);
                let record = match value {
                    Value::Record(r) if declared.as_ref() == Some(&r.type_name) => r,
                    _ => {
                        let fault = Fault::expected(&name.name, value);
                        return self.at(pattern.span, Err(fault));
                    }
                };
                for field in fields {
                    let Some(value) = record.get(&field.name.name) else {
                        let message = format!("{} has no field `{}`", name.name, field.name.name);
                        return self.fail(codes::UNKNOWN_MEMBER, message, field.name.span);
                    };
                    match &field.pattern {
                        None => out.push((field.name.name.clone(), value.clone())),
                        Some(pattern) => {
                            if !self.fits(pattern, value, out)? {
                                return Ok(false);
                            }
                        }
                    }
                }
                Ok(true)
            }
            PatternKind::Tuple(patterns) => match value {
                Value::Tuple(items) if items.len() == patterns.len() => {
                    self.all_fit(patterns, items, out)
                }
                _ => {
                    let what = format!("a tuple of {}", patterns.len());
                    self.at(pattern.span, Err(Fault::expected(&what, value)))
                }
            },
            PatternKind::List { items, rest } => {
                let Value::List(values) = value else {
                    return self.at(pattern.span, Err(Fault::expected("a List", value)));
                };
                let enough = match rest {
                    Some(_) => values.len() >= items.len(),
                    None => values.len() == items.len(),
                };
                if !enough || !self.all_fit(items, &values[..items.len()], out)? {
                    return Ok(false);
                }
                if let Some(rest) = rest {
                    let values = values[items.len()..].to_vec();
                    out.push((rest.name.clone(), Value::list(values)));
                }
                Ok(true)
            }
            PatternKind::Or(options) => {
                let before = out.len();
                for option in options {
                    if self.fits(option, value, out)? {
                        return Ok(true);
                    }
                    out.truncate(before);
                }
                Ok(false)
            }
            // Programs with syntax errors are not run.
            PatternKind::Error => Ok(false),
        }
    }

    fn all_fit(&self, patterns: &[Pattern], values: &[Value], out: &mut Bindings) -> Eval<bool> {
        for (pattern, value) in patterns.iter().zip(values) {
            if !self.fits(pattern, value, out)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// How the value compares with the end of a range.
    fn ordered(&self, pattern: &Pattern, end: &Literal, value: &Value) -> Eval<Option<Ordering>> {
        let end = self.at(pattern.span, literal_value(end))?;
        self.at(pattern.span, compare(value, &end).map_err(Fault::from))
    }
}
