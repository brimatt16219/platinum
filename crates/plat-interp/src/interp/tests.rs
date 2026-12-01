//! Whole programs: what they evaluate to, and how they fail.

use plat_diag::{FileId, SourceFile, Span};

mod features;

use super::{Interp, Panic, STACK_SIZE};
use crate::value::debug;

fn with_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let thread = std::thread::Builder::new().stack_size(STACK_SIZE);
    thread
        .spawn(f)
        .expect("thread starts")
        .join()
        .expect("no panic")
}

fn load(src: &str) -> Interp {
    let file = SourceFile::new("test.plat", src).expect("small");
    let parsed = plat_syntax::parse(FileId(0), &file);
    let problems: Vec<_> = parsed
        .diagnostics
        .iter()
        .map(|d| d.message.clone())
        .collect();
    assert!(problems.is_empty(), "{problems:?}\n{src}");
    let mut interp = Interp::new();
    interp.load(&parsed.program);
    interp
}

/// Runs `main` of a program.
fn run(src: &str) -> Result<String, Box<Panic>> {
    let nowhere = Span::point(FileId(0), 0);
    let result = load(src).call("main", Vec::new(), nowhere);
    result.map(|v| debug(&v))
}

/// The value of a function body, or the error's code and text.
fn eval(body: &str) -> String {
    let src = format!("fn main() {{\n{body}\n}}");
    show(run(&src))
}

fn show(result: Result<String, Box<Panic>>) -> String {
    match result {
        Ok(value) => value,
        Err(p) => format!("{} {}", p.code, p.message),
    }
}

#[track_caller]
fn check(cases: &[(&str, &str)]) {
    for (body, expected) in cases {
        assert_eq!(eval(body), *expected, "{body}");
    }
}

#[test]
fn literals_and_operators() {
    check(&[
        ("1 + 2 * 3", "7"),
        ("(1 + 2) * 3", "9"),
        ("10 - 3 - 2", "5"),
        ("7 / 2", "3"),
        ("-7 % 2", "-1"),
        ("0xFF + 0b11", "258"),
        (
            "99999999999999999999 * 99999999999999999999",
            "9999999999999999999800000000000000000001",
        ),
        ("0.1 + 0.2", "0.3"),
        ("0.1f + 0.2f", "0.30000000000000004f"),
        ("255u8", "255u8"),
        ("-128i8", "-128i8"),
        ("1 < 2 && !(2 < 1)", "true"),
        ("1 == 1 || 1 / 0 == 0", "true"),
        ("[1, 2] == [1, 2]", "true"),
        ("(1, \"a\", ())", "(1, \"a\", ())"),
        ("1..3", "1..3"),
        (
            "\"a#{1 + 1}b#{\"c\"}#{1.0f}#{[\"x\"]}\"",
            "\"a2bc1.0[\\\"x\\\"]\"",
        ),
        ("", "()"),
    ]);
}

#[test]
fn literal_and_operator_errors() {
    check(&[
        (
            "256u8",
            "PT4004 256 does not fit in U8, which goes from 0 to 255",
        ),
        (
            "128i8",
            "PT4004 128 does not fit in I8, which goes from -128 to 127",
        ),
        (
            "-129i8",
            "PT4004 -129 does not fit in I8, which goes from -128 to 127",
        ),
        (
            "-1u8",
            "PT4004 -1 does not fit in U8, which goes from 0 to 255",
        ),
        ("1 / 0", "PT4003 division by zero"),
        (
            "10.0 / 3.0",
            "PT1210 the result of this division is not an exact Decimal",
        ),
        ("1 + 2.0", "PT1003 cannot apply `+` to Int and Decimal"),
        (
            "\"a\" + \"b\"",
            "PT1003 cannot apply `+` to String and String",
        ),
        ("1 == \"1\"", "PT1003 cannot compare Int with String"),
        (
            "main == main",
            "PT1003 values of type function cannot be compared",
        ),
        ("1 && true", "PT1003 expected Bool, found Int"),
        ("!1", "PT1003 expected Bool, found Int"),
        ("if 1 { }", "PT1003 expected Bool, found Int"),
        ("1..2.0", "PT1003 expected Int, found Decimal"),
    ]);
}

#[test]
fn variables_and_scopes() {
    check(&[
        ("let x = 1\nx", "1"),
        ("let x = 1\nlet x = x + 1\nx", "2"),
        ("let x = 1\n{ let x = 2 }\nx", "1"),
        ("let (a, (b, _)) = (1, (2, 3))\na + b", "3"),
        ("var x = 1\nx += 2\nx *= 5\nx -= 1\nx /= 2\nx", "7"),
        ("var x = 1\n{ x = 2 }\nx", "2"),
        ("var x = 1\nx = x + x\nx", "2"),
        ("{ let y = 1 }\ny", "PT1001 unknown name `y`"),
        ("let x = 1\nx = 2", "PT1503 cannot assign to `x`"),
        ("y = 2", "PT1001 unknown name `y`"),
        (
            "let (a, b) = (1, 2, 3)",
            "PT1003 expected a tuple of 2, found tuple",
        ),
    ]);
}

#[test]
fn lists_and_tuples() {
    check(&[
        ("[10, 20, 30][1]", "20"),
        ("(1, 2).1", "2"),
        ("var xs = [1, 2]\nxs[0] = 9\nxs", "[9, 2]"),
        ("var xs = [[1], [2]]\nxs[1][0] += 5\nxs", "[[1], [7]]"),
        // Values, not references.
        ("var a = [1, 2]\nlet b = a\na[0] = 9\nb", "[1, 2]"),
        (
            "var a = [1]\nvar b = [a, a]\nb[0][0] = 9\n(a, b)",
            "([1], [[9], [1]])",
        ),
        // The value is computed before the variable changes.
        ("var a = [1, 2]\na[0] = a[1] + a[0]\na", "[3, 2]"),
        ("var a = [1, 2]\na[0] = a\n", "()"),
        (
            "[1][1]",
            "PT4005 index 1 is out of bounds: the list has 1 element",
        ),
        (
            "[][0]",
            "PT4005 index 0 is out of bounds: the list has 0 elements",
        ),
        (
            "[1, 2][-1]",
            "PT4005 index -1 is out of bounds: the list has 2 elements",
        ),
        (
            "[1][99999999999999999999]",
            "PT4005 index 99999999999999999999 is out of bounds: the list has 1 element",
        ),
        ("[1][\"0\"]", "PT1003 expected Int, found String"),
        ("1[0]", "PT1003 expected a List, found Int"),
        ("(1, 2).2", "PT1003 this tuple has only 2 values"),
        ("[1].0", "PT1003 expected a tuple, found List"),
        ("var x = 1\nx[0] = 2", "PT1003 expected a List, found Int"),
    ]);
}

#[test]
fn control_flow() {
    check(&[
        ("if true { 1 } else { 2 }", "1"),
        ("if false { 1 } else if true { 2 } else { 3 }", "2"),
        ("if true { 1 }", "()"),
        ("if false { return 1 }\n-1", "-1"),
        ("let n = 5\n-n", "-5"),
        ("let n = 5\nn - 2\n- 1", "2"),
        ("let n = 5\nn - 2\n-1", "-1"),
        ("var n = 0\nwhile n < 5 { n += 1 }\nn", "5"),
        ("var t = 0\nfor x in [1, 2, 3] { t += x }\nt", "6"),
        ("var t = 0\nfor x in 1..4 { t = t * 10 + x }\nt", "123"),
        ("var t = 0\nfor x in 1..=4 { t = t * 10 + x }\nt", "1234"),
        ("var t = 0\nfor x in 4..1 { t += 1 }\nt", "0"),
        (
            "var t = 0\nfor (a, b) in [(1, 2), (3, 4)] { t += a * b }\nt",
            "14",
        ),
        (
            "var n = 0\nwhile true { n += 1\nif n == 3 { break } }\nn",
            "3",
        ),
        (
            "var t = 0\nfor x in 1..6 { if x % 2 == 0 { continue }\nt += x }\nt",
            "9",
        ),
        // Only the inner loop ends.
        (
            "var t = 0\nfor x in 1..4 { for y in 1..9 { if y > x { break }\nt += 1 } }\nt",
            "6",
        ),
        (
            "for x in [1, 2, 3] { if x == 2 { return x * 10 } }\n0",
            "20",
        ),
        ("let x = 1 + return 5\nx", "5"),
        // The loop visits the list as it was.
        (
            "var xs = [1, 2]\nvar t = 0\nfor x in xs { xs[1] = 50\nt += x }\nt",
            "3",
        ),
        (
            "for x in [1] { let inner = x }\ninner",
            "PT1001 unknown name `inner`",
        ),
        (
            "for x in 5 { }",
            "PT1003 expected a List or a range, found Int",
        ),
        ("break", "PT1005 there is no loop here"),
        ("if true { continue }", "PT1005 there is no loop here"),
    ]);
}

/// `break` inside a called function must not end the caller's loop.
#[test]
fn jumps_stay_inside_their_function() {
    let src = "fn f() { break }\nfn main() { for x in [1] { f() } }";
    assert_eq!(show(run(src)), "PT1005 there is no loop here");
}

#[test]
fn functions() {
    let program = |main: &str| {
        show(run(&format!(
            "fn add(a: Int, b: Int) -> Int {{ a + b }}
             fn fact(n: Int) -> Int {{ if n <= 1 {{ 1 }} else {{ n * fact(n - 1) }} }}
             fn even(n: Int) -> Bool {{ if n == 0 {{ true }} else {{ odd(n - 1) }} }}
             fn odd(n: Int) -> Bool {{ if n == 0 {{ false }} else {{ even(n - 1) }} }}
             fn early(n: Int) -> Int {{ if n > 0 {{ return n }}; -1 }}
             fn secret() -> Int {{ hidden }}
             const FEE: Int = 2 * BASE
             const BASE: Int = 21
             const A: Int = B
             const B: Int = A
             const BAD: Int = 1 / 0
             fn main() {{ {main} }}"
        )))
    };
    for (main, expected) in [
        ("add(1, 2)", "3"),
        ("add(b: 1, a: 10) - add(10, b: 1)", "0"),
        ("fact(25)", "15511210043330985984000000"),
        ("even(50)", "true"),
        ("early(5) * early(-5)", "-5"),
        ("let f = add\nf(1, 2)", "3"),
        ("1 |> add(2) |> fact", "6"),
        ("FEE", "42"),
        // A function sees its own variables only.
        ("let hidden = 1\nsecret()", "PT1001 unknown name `hidden`"),
        ("A", "PT1004 the value of `A` depends on itself"),
        ("BAD", "PT4003 division by zero"),
        ("add(1)", "PT1002 `add` needs an argument for `b`"),
        ("add(1, 2, 3)", "PT1002 too many arguments for `add`"),
        ("add(1, c: 2)", "PT1002 `add` has no parameter `c`"),
        ("add(1, a: 2)", "PT1002 parameter `a` is given twice"),
        ("nope()", "PT1001 unknown name `nope`"),
        // A tag, which needs no declaration.
        ("Nope", "Nope"),
        ("let x = 5\nx()", "PT1003 expected a function, found Int"),
        ("let a = 1\na |> 5", "PT1003 expected a function, found Int"),
        // Parameters are not variables.
        (
            "spawn add(1, 2)",
            "PT4000 the interpreter cannot run this yet",
        ),
    ] {
        assert_eq!(program(main), expected, "{main}");
    }
    assert_eq!(
        show(run("fn f(a: Int) { a = 1 }\nfn main() { f(0) }")),
        "PT1503 cannot assign to `a`"
    );
    assert_eq!(
        show(run("fn other() { }")),
        "PT1001 there is no function `main`"
    );
}

/// Operands, arguments, and elements are evaluated from left to right.
#[test]
fn evaluation_order() {
    for (main, expected) in [
        ("fail(1) + fail(2)", "one"),
        ("pair(fail(1), fail(2))", "one"),
        ("pair(b: fail(2), a: fail(1))", "two"),
        ("[fail(1), fail(2)]", "one"),
        ("\"#{fail(1)} #{fail(2)}\"", "one"),
        ("var xs = [0]\nxs[fail(1)] = fail(2)", "one"),
        ("fail(1) == fail(2)", "one"),
        ("false && fail(2) == 1 || fail(1) == 1", "one"),
        ("fail(1) |> pair(fail(2))", "one"),
    ] {
        let src = format!(
            "fn fail(n: Int) -> Int {{
               if n == 1 {{ assert false, \"one\" }} else {{ assert false, \"two\" }}
               n
             }}
             fn pair(a: Int, b: Int) -> Int {{ a }}
             fn main() {{ {main} }}"
        );
        assert_eq!(
            show(run(&src)),
            format!("PT4002 assertion failed: {expected}"),
            "{main}"
        );
    }
}

#[test]
fn assertions() {
    check(&[
        ("assert 1 + 1 == 2\n5", "5"),
        ("assert false => 1 / 0 == 0\n5", "5"),
        ("assert true => false", "PT4002 assertion failed"),
        ("assert 1 == 2, \"why\"", "PT4002 assertion failed: why"),
        ("assert 1", "PT1003 expected Bool, found Int"),
    ]);
    let panic = run("fn main() { assert [1, 2] == [1] }").expect_err("fails");
    assert_eq!(panic.notes, ["left:  [1, 2]", "right: [1]"]);
}

#[test]
fn panics_say_where() {
    let src =
        "fn inner(n: Int) -> Int { 10 / n }\nfn outer() -> Int { inner(0) }\nfn main() { outer() }";
    let panic = run(src).expect_err("fails");
    let text = |span: Span| &src[span.start as usize..span.end as usize];
    assert_eq!(text(panic.span), "10 / n");
    let trace: Vec<(&str, &str)> = panic
        .trace
        .iter()
        .map(|(name, span)| (name.as_str(), text(*span)))
        .collect();
    assert_eq!(
        trace,
        [("inner", "inner(0)"), ("outer", "outer()"), ("main", "")]
    );

    let d = panic.to_diagnostic();
    assert_eq!(d.code.to_string(), "PT4003");
    assert_eq!(d.secondary.len(), 3);
}

/// After a panic, the interpreter must be usable: the REPL goes on.
#[test]
fn state_survives_a_panic() {
    let src = "fn bad(n: Int) -> Int { if n == 0 { 1 / 0 } else { bad(n - 1) } }
               const C: Int = 1 / 0
               fn assign() -> Int { var x = 1\n x += \"a\"\n x }
               fn c() -> Int { C }
               fn good() -> Int { 7 }";
    let mut interp = load(src);
    let nowhere = Span::point(FileId(0), 0);
    for _ in 0..3 {
        assert!(
            interp
                .call("bad", vec![crate::Value::int(5)], nowhere)
                .is_err()
        );
        assert!(interp.call("c", vec![], nowhere).is_err());
        assert!(interp.call("assign", vec![], nowhere).is_err());
        assert_eq!(interp.frames.len(), 1);
        assert_eq!(interp.depth, 0);
        let good = interp.call("good", vec![], nowhere).expect("still works");
        assert_eq!(debug(&good), "7");
    }
}

/// A failed compound assignment must not lose the variable.
#[test]
fn a_failed_assignment_keeps_the_value() {
    use plat_syntax::ast::ItemKind;
    let src = "fn main() { x += \"a\" }";
    let file = SourceFile::new("t.plat", src).expect("small");
    let parsed = plat_syntax::parse(FileId(0), &file);
    let ItemKind::Fn(decl) = &parsed.program.items[0].kind else {
        panic!("a function")
    };
    let mut interp = Interp::new();
    interp.env().declare("x".into(), crate::Value::int(1), true);
    let body = decl.body.clone().expect("a body");
    assert!(interp.eval_block(&body).is_err());
    assert_eq!(interp.env().get("x").map(debug), Some("1".into()));
}

#[test]
fn infinite_recursion_is_an_error() {
    let shown = with_stack(|| {
        [
            show(run("fn main() { main() }")),
            show(run(
                "fn f(n: Int) -> Int { if n > 0 { 1 + f(n + 1) } else { 0 } }\nfn main() { f(1) }",
            )),
            show(run(
                "fn a() { b() }\nfn b() { [1, a()] }\nfn main() { \"#{a()}\" }",
            )),
            show(run(
                "const A: Int = f()\nfn f() -> Int { main() }\nfn main() -> Int { f() }",
            )),
        ]
    });
    for s in shown {
        assert_eq!(s, "PT4006 recursion is too deep");
    }
}

#[test]
fn long_traces_are_shortened() {
    let panic = with_stack(|| run("fn main() { main() }").expect_err("fails"));
    assert_eq!(panic.trace.len(), super::MAX_TRACE);
    assert!(panic.omitted > 1000, "{}", panic.omitted);
}

/// Recursion that ends is fine for thousands of calls.
#[test]
fn deep_recursion_works() {
    let src = "fn sum(n: Int) -> Int { if n == 0 { 0 } else { n + sum(n - 1) } }\nfn main() { sum(5000) }";
    assert_eq!(with_stack(move || show(run(src))), "12502500");
}

/// The worst shapes that the limit allows must fit in the stack: many nested
/// evaluations for each call, and large Rust functions for each evaluation.
#[test]
fn the_deepest_programs_fit_in_the_stack() {
    let shown = with_stack(|| {
        let nest = |open: &str, close: &str, n: usize| {
            let call = "main()";
            format!(
                "fn main() {{ {}{call}{} }}",
                open.repeat(n),
                close.repeat(n)
            )
        };
        vec![
            show(run(&nest("(", ")", 100))),
            show(run(&nest("[", "]", 100))),
            show(run(&nest("-", "", 100))),
            show(run(&nest("{ ", " }", 50))),
            show(run(&nest("if true { ", " } else { 1 }", 50))),
            show(run(&nest("for x in [1] { ", " }", 50))),
            show(run(&nest("while true { ", " }", 50))),
            show(run(&nest("\"#{", "}\"", 50))),
            show(run(
                &nest("id(", ")", 50).replace("fn main", "fn id(x: Int) { x }\nfn main")
            )),
            show(run(&nest("1 |> id(", ")", 50)
                .replace("fn main", "fn id(x: Int, y: Int) { x }\nfn main"))),
            show(run("fn main() { var xs = [1]\n xs[main()] = 2 }")),
            show(run("fn main() { assert main() == 1 }")),
        ]
    });
    for s in shown {
        assert_eq!(s, "PT4006 recursion is too deep");
    }
}

/// The examples in `plat explain` must produce the code they explain.
#[test]
fn explained_examples_are_accurate() {
    for (code, src) in [
        (
            "PT1001",
            "fn f() -> Int {\n  if true { let x = 1 }\n  x\n}\nfn main() { f() }",
        ),
        (
            "PT1002",
            "fn add(a: Int, b: Int) -> Int { a + b }\nfn main() { add(1) }",
        ),
        ("PT1003", "fn main() -> Float { 1 + 2.0f }"),
        (
            "PT1004",
            "const A: Int = B + 1\nconst B: Int = A + 1\nfn main() { A }",
        ),
        ("PT1005", "fn main() { break }"),
        (
            "PT1006",
            "type Point = { x: Int, y: Int }\nfn main() { Point { x: 1 } }",
        ),
        (
            "PT1007",
            "type Point = { x: Int, y: Int }\nfn main() {\n  let p = Point { x: 1, y: 2 }\n  p.z\n}",
        ),
        (
            "PT1101",
            "type Color = Red | Green\nfn main() {\n  match Green { Red => 1 }\n}",
        ),
        (
            "PT1502",
            "fn twice(n: Int) -> Int { n * 2 }\nfn main() {\n  let n = 1\n  n.twice!\n}",
        ),
        (
            "PT2011",
            "fn keep(f: block() -> Int) {\n  let stored = f\n}\nfn main() { keep { 1 } }",
        ),
        ("PT1210", "fn main() { let share = 10.00 / 3.00 }"),
        ("PT1503", "fn main() {\n  let n = 1\n  n = 2\n}"),
        ("PT4000", "fn f() { }\nfn main() { scope { spawn f() } }"),
        ("PT4002", "fn main() { assert 1 + 1 == 3 }"),
        (
            "PT4003",
            "fn average(t: Int, c: Int) -> Int { t / c }\nfn main() { average(10, 0) }",
        ),
        ("PT4004", "fn main() { let n = 255u8 + 1u8 }"),
        ("PT4005", "fn main() {\n  let xs = [1, 2, 3]\n  xs[3]\n}"),
        (
            "PT4006",
            "fn count(n: Int) -> Int { count(n + 1) }\nfn main() { count(0) }",
        ),
    ] {
        let shown = with_stack(move || show(run(src)));
        assert!(shown.starts_with(code), "{code}: {shown}");
    }
}
