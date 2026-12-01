use super::*;

fn ints(items: &[i64]) -> Value {
    Value::list(items.iter().map(|n| Value::int(*n)).collect())
}

fn money(cents: i64) -> Value {
    Value::Record(Rc::new(Record {
        type_name: "Money".into(),
        field_names: ["cents".into(), "ccy".into()].into(),
        fields: Items(vec![
            Value::int(cents),
            Value::variant(Some("Currency"), "USD", vec![]),
        ]),
    }))
}

/// A linked list: `Cons(Cons(Cons(... Nil)))`.
fn chain(length: usize) -> Value {
    let mut value = Value::variant(Some("Chain"), "Nil", vec![]);
    for _ in 0..length {
        value = Value::variant(Some("Chain"), "Cons", vec![value]);
    }
    value
}

#[test]
fn copying_shares_and_changing_copies() {
    let mut a = ints(&[1, 2, 3]);
    let b = a.clone();
    let (Value::List(x), Value::List(y)) = (&a, &b) else {
        panic!("lists")
    };
    assert!(Rc::ptr_eq(x, y), "a copy shares its contents");

    let Value::List(x) = &mut a else {
        panic!("a list")
    };
    Rc::make_mut(x).push(Value::int(4));
    assert_eq!(debug(&a), "[1, 2, 3, 4]");
    assert_eq!(debug(&b), "[1, 2, 3]", "the other owner must not see it");
}

#[test]
fn a_single_owner_changes_in_place() {
    let mut a = ints(&[1, 2, 3]);
    let Value::List(x) = &mut a else {
        panic!("a list")
    };
    let before = Rc::as_ptr(x);
    Rc::make_mut(x)[0] = Value::int(9);
    assert_eq!(before, Rc::as_ptr(x), "no copy was made");
    assert_eq!(debug(&a), "[9, 2, 3]");
}

/// One call per cell would need far more than the stack of a test thread.
#[test]
fn very_deep_values_do_not_overflow_the_stack() {
    let a = chain(1_000_000);
    let b = chain(1_000_000);
    assert_eq!(equal(&a, &b), Ok(true));
    assert_eq!(equal(&a, &chain(999_999)), Ok(false));
    assert!(debug(&a).starts_with("Cons(Cons("));
    drop(a);

    // A shared tail must survive the other owner.
    let tail = b.clone();
    let longer = Value::variant(Some("Chain"), "Cons", vec![b]);
    drop(longer);
    let expected = "Cons(".len() + ")".len();
    assert_eq!(debug(&tail).len(), 1_000_000 * expected + "Nil".len());

    let mut nested = ints(&[]);
    for _ in 0..1_000_000 {
        nested = Value::list(vec![nested]);
    }
    assert_eq!(compare(&nested, &nested.clone()), Ok(Some(Ordering::Equal)));
}

#[test]
fn equality() {
    assert_eq!(equal(&ints(&[1, 2]), &ints(&[1, 2])), Ok(true));
    assert_eq!(equal(&ints(&[1, 2]), &ints(&[1, 3])), Ok(false));
    assert_eq!(equal(&ints(&[1, 2]), &ints(&[1])), Ok(false));
    assert_eq!(equal(&money(1), &money(1)), Ok(true));
    assert_eq!(equal(&money(1), &money(2)), Ok(false));
    assert_eq!(equal(&Value::some(Value::Unit), &Value::none()), Ok(false));

    // Scale does not matter, only the number.
    let decimal = |s: &str| Value::Decimal(Decimal::from_str_exact(s).expect("a decimal"));
    assert_eq!(equal(&decimal("1.5"), &decimal("1.50")), Ok(true));

    // Tags have no type, so different tags are simply different.
    let tag = |name| Value::variant(None, name, vec![]);
    assert_eq!(equal(&tag("NotFound"), &tag("NotFound")), Ok(true));
    assert_eq!(equal(&tag("NotFound"), &tag("Closed")), Ok(false));

    let nan = Value::Float(f64::NAN);
    assert_eq!(equal(&nan, &nan), Ok(false));
}

/// There are no implicit conversions (spec 03), so these are mistakes.
#[test]
fn different_types_are_not_comparable() {
    let usd = Value::variant(Some("Currency"), "USD", vec![]);
    let pairs = [
        (Value::int(1), Value::Float(1.0)),
        (Value::int(1), Value::Sized(1, IntSuffix::I64)),
        (
            Value::Sized(1, IntSuffix::U8),
            Value::Sized(1, IntSuffix::I8),
        ),
        (Value::Bool(true), Value::str("true")),
        (usd, Value::none()),
        (Value::tuple(vec![]), Value::tuple(vec![Value::Unit])),
    ];
    for (a, b) in pairs {
        assert!(equal(&a, &b).is_err(), "{a:?} {b:?}");
        assert!(compare(&a, &b).is_err(), "{a:?} {b:?}");
    }
    let error = equal(&Value::int(1), &Value::str("1"));
    let expected = Incomparable {
        left: "Int".into(),
        right: "String".into(),
    };
    assert_eq!(error, Err(expected));
}

#[test]
fn ordering() {
    use Ordering::*;
    let cases = [
        (Value::int(2), Value::int(10), Less),
        (Value::str("b"), Value::str("a"), Greater),
        (ints(&[1, 2]), ints(&[1, 2]), Equal),
        (ints(&[1, 2]), ints(&[1, 3]), Less),
        (ints(&[2]), ints(&[1, 9]), Greater),
        (ints(&[1]), ints(&[1, 0]), Less),
        (ints(&[]), ints(&[1]), Less),
        // The first difference decides, even after a list that is shorter.
        (
            Value::tuple(vec![ints(&[1]), Value::int(9)]),
            Value::tuple(vec![ints(&[1, 2]), Value::int(0)]),
            Less,
        ),
        (
            Value::tuple(vec![ints(&[1]), Value::int(9)]),
            Value::tuple(vec![ints(&[1]), Value::int(0)]),
            Greater,
        ),
        (
            Value::list(vec![ints(&[1]), ints(&[5])]),
            Value::list(vec![ints(&[1]), ints(&[4, 4]), ints(&[])]),
            Greater,
        ),
    ];
    for (a, b, order) in cases {
        assert_eq!(
            compare(&a, &b),
            Ok(Some(order)),
            "{} {}",
            debug(&a),
            debug(&b)
        );
        assert_eq!(compare(&b, &a), Ok(Some(order.reverse())), "reversed");
    }
    let nan = Value::Float(f64::NAN);
    assert_eq!(compare(&nan, &Value::Float(1.0)), Ok(None));
}

#[test]
fn showing() {
    let decimal = |s: &str| Value::Decimal(Decimal::from_str_exact(s).expect("a decimal"));
    for (value, shown, debugged) in [
        (Value::Unit, "()", "()"),
        (Value::Bool(true), "true", "true"),
        (Value::int(-5), "-5", "-5"),
        (Value::Sized(255, IntSuffix::U8), "255", "255u8"),
        (decimal("1.50"), "1.50", "1.50"),
        (decimal("3"), "3", "3.0"),
        (Value::Float(1.0), "1.0", "1.0f"),
        (
            Value::Float(0.1 + 0.2),
            "0.30000000000000004",
            "0.30000000000000004f",
        ),
        (Value::Float(1e21), "1e21", "1e21f"),
        (Value::str("a\"b"), "a\"b", "\"a\\\"b\""),
        (ints(&[1, 2]), "[1, 2]", "[1, 2]"),
        (Value::list(vec![Value::str("a")]), "[\"a\"]", "[\"a\"]"),
        (
            Value::tuple(vec![Value::int(1), Value::Unit]),
            "(1, ())",
            "(1, ())",
        ),
        (
            money(5),
            "Money { cents: 5, ccy: USD }",
            "Money { cents: 5, ccy: USD }",
        ),
        (Value::some(Value::int(1)), "Some(1)", "Some(1)"),
        (Value::none(), "None", "None"),
    ] {
        assert_eq!(show(&value), shown);
        assert_eq!(debug(&value), debugged);
    }
}

/// What `debug` writes for a string is a literal with the same value.
#[test]
fn quoted_strings_read_back() {
    use plat_diag::{FileId, SourceFile};
    use plat_syntax::ast::{ExprKind, ItemKind, Literal};

    let texts = [
        "",
        "plain",
        "a\nb\t\r\\",
        "say \"hi\"",
        "#{x} # {",
        "\u{0}\u{7f}",
        "é😀",
    ];
    for text in texts {
        let src = format!("const X: String = {}", debug(&Value::str(text)));
        let file = SourceFile::new("t.plat", src.as_str()).expect("small");
        let parsed = plat_syntax::parse(FileId(0), &file);
        assert!(!parsed.diagnostics.has_errors(), "{src}");
        let ItemKind::Const(c) = &parsed.program.items[0].kind else {
            panic!("a constant")
        };
        assert_eq!(
            c.value.kind,
            ExprKind::Literal(Literal::Str(text.into())),
            "{src}"
        );
    }
}

#[test]
fn record_fields() {
    let Value::Record(r) = money(7) else {
        panic!("a record")
    };
    assert_eq!(r.get("cents").map(debug), Some("7".into()));
    assert!(r.get("missing").is_none());
}
