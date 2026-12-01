//! # Operators
//!
//! What `+`, `<`, `!`, and the others do to values. These are plain functions on
//! values: they know nothing about variables or positions in the source.
//!
//! ## No surprises in arithmetic
//!
//! - `Int` is unbounded, so it never overflows.
//! - A sized integer such as `U8` that overflows is an error, never a wrap
//!   around. Calculate with an `i128`, which is larger, then check.
//! - `Decimal` is exact. The library rounds when a result has too many digits,
//!   which would be silent damage in a program about money. So calculate with
//!   unbounded integers (a decimal is an integer divided by a power of ten) and
//!   fail if the exact result does not fit.
//! - `Float` follows IEEE 754, including infinities and NaN.
//! - There are no conversions, so both sides must have the same type.

use std::cmp::Ordering;

use num_bigint::{BigInt, Sign};
use plat_diag::{Code, codes};
use plat_syntax::IntSuffix;
use plat_syntax::ast::{BinaryOp, UnaryOp};
use rust_decimal::Decimal;

use crate::value::{Incomparable, RangeValue, Value, compare, equal};

/// What went wrong, without a position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    pub code: Code,
    pub message: String,
    pub note: Option<String>,
}

impl Fault {
    pub fn new(code: Code, message: impl Into<String>) -> Fault {
        Fault {
            code,
            message: message.into(),
            note: None,
        }
    }

    pub fn with_note(mut self, note: impl Into<String>) -> Fault {
        self.note = Some(note.into());
        self
    }

    /// A value of one type where another is needed.
    pub fn expected(what: &str, found: &Value) -> Fault {
        let found = found.type_name();
        Fault::new(
            codes::TYPE_MISMATCH,
            format!("expected {what}, found {found}"),
        )
    }
}

impl From<Incomparable> for Fault {
    fn from(e: Incomparable) -> Fault {
        let message = if e.left == e.right {
            format!("values of type {} cannot be compared", e.left)
        } else {
            format!("cannot compare {} with {}", e.left, e.right)
        };
        Fault::new(codes::TYPE_MISMATCH, message)
    }
}

pub fn unary(op: UnaryOp, value: &Value) -> Result<Value, Fault> {
    Ok(match (op, value) {
        (UnaryOp::Not, Value::Bool(b)) => Value::Bool(!b),
        (UnaryOp::Not, other) => return Err(Fault::expected("Bool", other)),
        (UnaryOp::Neg, Value::Int(n)) => Value::Int(-n),
        (UnaryOp::Neg, Value::Sized(n, size)) => sized(-n, *size)?,
        (UnaryOp::Neg, Value::Decimal(d)) => Value::Decimal(-*d),
        (UnaryOp::Neg, Value::Float(f)) => Value::Float(-f),
        (UnaryOp::Neg, other) => return Err(Fault::expected("a number", other)),
    })
}

/// Any operator whose two sides are always evaluated. `&&`, `||`, `=>`, and
/// `|>` are not among them.
pub fn binary(op: BinaryOp, a: &Value, b: &Value) -> Result<Value, Fault> {
    use BinaryOp::*;
    let ordered = |test: fn(Ordering) -> bool| -> Result<Value, Fault> {
        // Without an order (NaN), every comparison is false.
        Ok(Value::Bool(compare(a, b)?.is_some_and(test)))
    };
    match op {
        Eq => Ok(Value::Bool(equal(a, b)?)),
        NotEq => Ok(Value::Bool(!equal(a, b)?)),
        Lt => ordered(Ordering::is_lt),
        LtEq => ordered(Ordering::is_le),
        Gt => ordered(Ordering::is_gt),
        GtEq => ordered(Ordering::is_ge),
        Range | RangeInclusive => range(a, b, op == RangeInclusive),
        _ => arithmetic(op, a, b),
    }
}

fn range(a: &Value, b: &Value, inclusive: bool) -> Result<Value, Fault> {
    match (a, b) {
        (Value::Int(low), Value::Int(high)) => Ok(Value::Range(std::rc::Rc::new(RangeValue {
            low: low.clone(),
            high: high.clone(),
            inclusive,
        }))),
        (Value::Int(_), other) | (other, _) => Err(Fault::expected("Int", other)),
    }
}

fn arithmetic(op: BinaryOp, a: &Value, b: &Value) -> Result<Value, Fault> {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => int(op, x, y),
        (Value::Sized(x, s), Value::Sized(y, t)) if s == t => sized_op(op, *x, *y, *s),
        (Value::Decimal(x), Value::Decimal(y)) => decimal(op, *x, *y),
        (Value::Float(x), Value::Float(y)) => Ok(Value::Float(match op {
            BinaryOp::Add => x + y,
            BinaryOp::Sub => x - y,
            BinaryOp::Mul => x * y,
            BinaryOp::Div => x / y,
            BinaryOp::Rem => x % y,
            _ => return Err(unsupported(op, a, b)),
        })),
        _ => Err(unsupported(op, a, b)),
    }
}

fn unsupported(op: BinaryOp, a: &Value, b: &Value) -> Fault {
    let (x, y, op) = (a.type_name(), b.type_name(), op.symbol());
    let fault = Fault::new(
        codes::TYPE_MISMATCH,
        format!("cannot apply `{op}` to {x} and {y}"),
    );
    let number = |v: &Value| {
        matches!(
            v,
            Value::Int(_) | Value::Sized(..) | Value::Decimal(_) | Value::Float(_)
        )
    };
    match (a, b) {
        (Value::Str(_), _) | (_, Value::Str(_)) => {
            fault.with_note("to join text, use interpolation: \"#{a}#{b}\"")
        }
        _ if number(a) && number(b) => {
            fault.with_note("numbers are never converted implicitly; convert one side")
        }
        _ => fault,
    }
}

fn by_zero() -> Fault {
    Fault::new(codes::DIVISION_BY_ZERO, "division by zero")
}

fn int(op: BinaryOp, x: &BigInt, y: &BigInt) -> Result<Value, Fault> {
    let zero = y.sign() == Sign::NoSign;
    Ok(Value::Int(match op {
        BinaryOp::Add => x + y,
        BinaryOp::Sub => x - y,
        BinaryOp::Mul => x * y,
        // Truncates toward zero, and the remainder has the sign of `x`, as
        // spec 03 says.
        BinaryOp::Div if !zero => x / y,
        BinaryOp::Rem if !zero => x % y,
        _ => return Err(by_zero()),
    }))
}

/// The smallest and largest values of a sized integer.
fn limits(size: IntSuffix) -> (i128, i128) {
    use IntSuffix::*;
    match size {
        I8 => (i8::MIN.into(), i8::MAX.into()),
        I16 => (i16::MIN.into(), i16::MAX.into()),
        I32 => (i32::MIN.into(), i32::MAX.into()),
        I64 => (i64::MIN.into(), i64::MAX.into()),
        U8 => (0, u8::MAX.into()),
        U16 => (0, u16::MAX.into()),
        U32 => (0, u32::MAX.into()),
        U64 => (0, u64::MAX.into()),
    }
}

/// A sized integer, if it is in range.
pub fn sized(n: i128, size: IntSuffix) -> Result<Value, Fault> {
    let (low, high) = limits(size);
    if (low..=high).contains(&n) {
        return Ok(Value::Sized(n, size));
    }
    let name = size.type_name();
    Err(Fault::new(
        codes::NUMBER_OVERFLOW,
        format!("{n} does not fit in {name}, which goes from {low} to {high}"),
    ))
}

fn sized_op(op: BinaryOp, x: i128, y: i128, size: IntSuffix) -> Result<Value, Fault> {
    // Both fit in 64 bits, so only a product can be too large for 128.
    let n = match op {
        BinaryOp::Add => Some(x + y),
        BinaryOp::Sub => Some(x - y),
        BinaryOp::Mul => x.checked_mul(y),
        BinaryOp::Div if y != 0 => Some(x / y),
        BinaryOp::Rem if y != 0 => Some(x % y),
        _ => return Err(by_zero()),
    };
    match n {
        Some(n) => sized(n, size),
        None => Err(Fault::new(
            codes::NUMBER_OVERFLOW,
            format!("the result does not fit in {}", size.type_name()),
        )),
    }
}

// --- Decimals ------------------------------------------------------------------

/// `n / 10^scale`
struct Exact {
    n: BigInt,
    scale: u32,
}

fn ten_to(power: u32) -> BigInt {
    BigInt::from(10).pow(power)
}

impl Exact {
    fn new(d: Decimal) -> Exact {
        Exact {
            n: d.mantissa().into(),
            scale: d.scale(),
        }
    }

    /// The same number with more digits after the point.
    fn at_scale(&self, scale: u32) -> BigInt {
        &self.n * ten_to(scale - self.scale)
    }

    fn into_value(mut self) -> Result<Value, Fault> {
        // Drop zeros at the end only if there is no room for them, so that
        // 1.50 + 1.50 is 3.00.
        loop {
            let fits = i128::try_from(&self.n).ok();
            let fits = fits.and_then(|n| Decimal::try_from_i128_with_scale(n, self.scale).ok());
            if let Some(d) = fits {
                return Ok(Value::Decimal(d));
            }
            let ten = BigInt::from(10);
            if self.scale == 0 || (&self.n % &ten).sign() != Sign::NoSign {
                return Err(Fault::new(
                    codes::NUMBER_OVERFLOW,
                    "the exact result has too many digits for a Decimal",
                ));
            }
            self.n /= ten;
            self.scale -= 1;
        }
    }
}

fn decimal(op: BinaryOp, x: Decimal, y: Decimal) -> Result<Value, Fault> {
    let (a, b) = (Exact::new(x), Exact::new(y));
    let scale = a.scale.max(b.scale);
    let (m, n) = (a.at_scale(scale), b.at_scale(scale));
    let result = match op {
        BinaryOp::Add => Exact { n: m + n, scale },
        BinaryOp::Sub => Exact { n: m - n, scale },
        BinaryOp::Mul => Exact {
            n: &a.n * &b.n,
            scale: a.scale + b.scale,
        },
        BinaryOp::Rem if !y.is_zero() => Exact { n: m % n, scale },
        BinaryOp::Div if !y.is_zero() => return divide(m, n),
        _ => return Err(by_zero()),
    };
    result.into_value()
}

/// `m / n`, if it has an exact decimal form: after removing the factors that it
/// shares with `m`, `n` may only consist of twos and fives.
fn divide(m: BigInt, n: BigInt) -> Result<Value, Fault> {
    // A Decimal has at most 28 digits after the point, so an exact result has
    // the form k / 10^28.
    const MAX_SCALE: u32 = 28;
    let numerator = m * ten_to(MAX_SCALE);
    if (&numerator % &n).sign() != Sign::NoSign {
        return Err(Fault::new(
            codes::INEXACT_DIVISION,
            "the result of this division is not an exact Decimal",
        )
        .with_note("say how to round: a.div(b, scale: 2, round: HalfEven)"));
    }
    let mut result = Exact {
        n: numerator / n,
        scale: MAX_SCALE,
    };
    let ten = BigInt::from(10);
    while result.scale > 0 && (&result.n % &ten).sign() == Sign::NoSign {
        result.n /= &ten;
        result.scale -= 1;
    }
    result.into_value()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::debug;

    fn dec(s: &str) -> Value {
        Value::Decimal(Decimal::from_str_exact(s).expect("a decimal"))
    }

    fn run(op: BinaryOp, a: Value, b: Value) -> String {
        match binary(op, &a, &b) {
            Ok(v) => debug(&v),
            Err(e) => e.code.to_string(),
        }
    }

    #[test]
    fn int_division_truncates_toward_zero() {
        use BinaryOp::{Div, Rem};
        for (a, b, quotient, remainder) in [
            (7, 2, "3", "1"),
            (-7, 2, "-3", "-1"),
            (7, -2, "-3", "1"),
            (-7, -2, "3", "-1"),
        ] {
            assert_eq!(run(Div, Value::int(a), Value::int(b)), quotient);
            assert_eq!(run(Rem, Value::int(a), Value::int(b)), remainder);
        }
        assert_eq!(run(Div, Value::int(1), Value::int(0)), "PT4003");
        assert_eq!(run(Rem, Value::int(1), Value::int(0)), "PT4003");
    }

    #[test]
    fn sized_integers_never_wrap() {
        use BinaryOp::*;
        use IntSuffix::*;
        let n = |n: i128, size| Value::Sized(n, size);
        assert_eq!(run(Add, n(255, U8), n(1, U8)), "PT4004");
        assert_eq!(run(Sub, n(0, U8), n(1, U8)), "PT4004");
        assert_eq!(run(Add, n(254, U8), n(1, U8)), "255u8");
        let (min, max) = (i128::from(i64::MIN), i128::from(i64::MAX));
        assert_eq!(run(Mul, n(max, I64), n(max, I64)), "PT4004");
        assert_eq!(run(Div, n(min, I64), n(-1, I64)), "PT4004");
        assert_eq!(run(Rem, n(min, I64), n(-1, I64)), "0i64");
        assert_eq!(run(Div, n(1, I8), n(0, I8)), "PT4003");
        let max = i128::from(u64::MAX);
        assert_eq!(run(Mul, n(max, U64), n(max, U64)), "PT4004");
        assert!(unary(UnaryOp::Neg, &n(-128, I8)).is_err());
    }

    #[test]
    fn decimals_are_exact() {
        use BinaryOp::*;
        assert_eq!(run(Add, dec("0.1"), dec("0.2")), "0.3");
        assert_eq!(run(Add, dec("1.50"), dec("1.50")), "3.00");
        assert_eq!(run(Sub, dec("1"), dec("0.99")), "0.01");
        assert_eq!(run(Mul, dec("1.10"), dec("1.10")), "1.2100");
        assert_eq!(run(Rem, dec("5.5"), dec("2")), "1.5");
        assert_eq!(run(Rem, dec("-5.5"), dec("2")), "-1.5");
        assert_eq!(run(Eq, dec("1.0"), dec("1.00")), "true");
    }

    #[test]
    fn decimals_fail_instead_of_rounding() {
        use BinaryOp::*;
        let tiny = || dec("0.0000000000000000000000000001");
        assert_eq!(run(Mul, tiny(), dec("0.1")), "PT4004");
        let huge = || dec("79228162514264337593543950335");
        assert_eq!(run(Add, huge(), dec("1")), "PT4004");
        assert_eq!(
            run(Add, huge(), dec("0.1")),
            "PT4004",
            "the library would round this"
        );
        // Zeros at the end may be dropped when there is no room for them.
        assert_eq!(
            run(Mul, huge(), dec("1.0")),
            "79228162514264337593543950335.0"
        );
    }

    #[test]
    fn decimal_division() {
        use BinaryOp::Div;
        assert_eq!(run(Div, dec("10.00"), dec("4")), "2.5");
        assert_eq!(run(Div, dec("1"), dec("8")), "0.125");
        assert_eq!(run(Div, dec("6"), dec("3")), "2.0");
        assert_eq!(run(Div, dec("10"), dec("3")), "PT1210");
        assert_eq!(run(Div, dec("1"), dec("0.00")), "PT4003");
    }

    #[test]
    fn floats_follow_ieee() {
        use BinaryOp::*;
        let f = Value::Float;
        assert_eq!(run(Div, f(1.0), f(0.0)), "inf");
        assert_eq!(run(Div, f(0.0), f(0.0)), "NaN");
        for op in [Eq, Lt, LtEq, Gt, GtEq] {
            assert_eq!(run(op, f(f64::NAN), f(f64::NAN)), "false");
        }
        assert_eq!(run(NotEq, f(f64::NAN), f(f64::NAN)), "true");
        assert_eq!(run(Add, f(0.1), f(0.2)), "0.30000000000000004f");
    }

    #[test]
    fn types_are_never_mixed() {
        use BinaryOp::*;
        let values = [
            Value::int(1),
            Value::Sized(1, IntSuffix::U8),
            Value::Sized(1, IntSuffix::I64),
            dec("1.0"),
            Value::Float(1.0),
            Value::Bool(true),
            Value::str("1"),
            Value::Unit,
        ];
        for op in [Add, Sub, Mul, Div, Rem, Lt, Eq, Range] {
            for (i, a) in values.iter().enumerate() {
                for (j, b) in values.iter().enumerate() {
                    if i != j {
                        assert_eq!(
                            run(op, a.clone(), b.clone()),
                            "PT1003",
                            "{a:?} {op:?} {b:?}"
                        );
                    }
                }
            }
        }
        assert_eq!(run(Add, Value::str("a"), Value::str("b")), "PT1003");
        assert_eq!(run(Add, Value::Bool(true), Value::Bool(true)), "PT1003");
    }
}
