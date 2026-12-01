//! Expressions, rendered as S-expressions: `a + b * c` is `(+ a (* b c))`.

use plat_diag::FileId;

use super::blocks::{show_arm, show_block, show_block_arg};
use super::shapes::{list, run, show_literal, show_type, table, with_compiler_stack};
use super::source;
use crate::ast::{Arg, BlockArg, Expr, ExprKind, StrPart};
use crate::lexer::lex;
use crate::parser::{Arrow, Brace, Ctx, MAX_HEIGHT, PResult, Parser};

fn show_args(args: &[Arg]) -> String {
    list(args, |a| match &a.name {
        Some(name) => format!("{}:{}", name.name, show(&a.value)),
        None => show(&a.value),
    })
}

fn call(head: String, args: &[Arg], block: &Option<BlockArg>) -> String {
    let block = block
        .as_ref()
        .map_or(String::new(), |b| format!(" {}", show_block_arg(b)));
    match args {
        [] => format!("({head}{block})"),
        _ => format!("({head} {}{block})", show_args(args)),
    }
}

pub(super) fn show(e: &Expr) -> String {
    match &e.kind {
        ExprKind::Literal(l) => show_literal(l),
        ExprKind::Interpolated(parts) => {
            let parts = list(parts, |p| match p {
                StrPart::Text(t) => format!("{t:?}"),
                StrPart::Expr(e) => show(e),
            });
            format!("(str {parts})")
        }
        ExprKind::Name(n) | ExprKind::UpperName(n) => n.clone(),
        ExprKind::SelfValue => "self".into(),
        ExprKind::ResultValue => "result".into(),
        ExprKind::Unary { op, operand } => format!("({} {})", op.symbol(), show(operand)),
        ExprKind::Binary { op, lhs, rhs } => {
            format!("({} {} {})", op.symbol(), show(lhs), show(rhs))
        }
        ExprKind::Try(e) => format!("(? {})", show(e)),
        ExprKind::Paren(e) => format!("<{}>", show(e)),
        ExprKind::Field { base, name } => format!("(. {} {})", show(base), name.name),
        ExprKind::TupleField { base, index } => format!("(. {} {index})", show(base)),
        ExprKind::Index { base, index } => format!("(index {} {})", show(base), show(index)),
        ExprKind::Call {
            callee,
            args,
            block,
        } => call(format!("call {}", show(callee)), args, block),
        ExprKind::MethodCall {
            receiver,
            name,
            args,
            block,
        } => call(format!(".{} {}", name.name, show(receiver)), args, block),
        ExprKind::List(items) => format!("[{}]", list(items, show)),
        ExprKind::Tuple(items) => format!("(tuple {})", list(items, show)),
        ExprKind::Record {
            name,
            update,
            fields,
        } => {
            let update = update
                .as_ref()
                .map_or(String::new(), |u| format!("..{} ", show(u)));
            let fields = list(fields, |f| match &f.value {
                Some(v) => format!("{}:{}", f.name.name, show(v)),
                None => f.name.name.clone(),
            });
            format!("{}{{{update}{fields}}}", name.name)
        }
        ExprKind::Lambda(l) => {
            let params = list(&l.params, |p| match &p.ty {
                Some(ty) => format!("{}:{}", p.name.name, show_type(ty)),
                None => p.name.name.clone(),
            });
            format!("(\\[{params}] {})", show(&l.body))
        }
        ExprKind::Return(None) => "(return)".into(),
        ExprKind::Return(Some(e)) => format!("(return {})", show(e)),
        ExprKind::Break => "break".into(),
        ExprKind::Continue => "continue".into(),
        ExprKind::Spawn(e) => format!("(spawn {})", show(e)),
        ExprKind::Error => "ERROR".into(),
        ExprKind::Block(b) => show_block(b),
        ExprKind::If {
            branches,
            otherwise,
        } => {
            let branches = list(branches, |b| {
                format!("{} {}", show(&b.cond), show_block(&b.body))
            });
            let otherwise = otherwise
                .as_ref()
                .map_or(String::new(), |b| format!(" else {}", show_block(b)));
            format!("(if {branches}{otherwise})")
        }
        ExprKind::Match { scrutinee, arms } => {
            format!("(match {} {})", show(scrutinee), list(arms, show_arm))
        }
        ExprKind::Handle { cap, handler, body } => {
            format!(
                "(handle {} {} {})",
                cap.name,
                show(handler),
                show_block(body)
            )
        }
        ExprKind::Scope(b) => format!("(scope {})", show_block(b)),
    }
}

fn expr(src: &str) -> String {
    run(src, |p| p.parse_expr(), show)
}

fn contract(src: &str) -> String {
    run(src, |p| p.parse_predicate(), show)
}

/// As in the head of an `if`, or in an arm's guard.
fn in_ctx(p: &mut Parser<'_>, no_brace: bool, arrow: Arrow) -> PResult<Expr> {
    let brace = if no_brace { Brace::Body } else { Brace::Expr };
    let ctx = Ctx {
        brace,
        arrow,
        ..Ctx::NORMAL
    };
    p.with_ctx(ctx, |p| p.parse_expr())
}

fn head(src: &str) -> String {
    run(src, |p| in_ctx(p, true, Arrow::Misplaced), show)
}

fn guard(src: &str) -> String {
    run(src, |p| in_ctx(p, false, Arrow::Ends), show)
}

#[test]
fn precedence() {
    insta::assert_snapshot!(table(
        &[
            "a + b * c",
            "a * b + c",
            "a - b - c",
            "a / b * c % d",
            "a + b * c |> f",
            "a |> f |> g(1)",
            "a || b && c",
            "a && b || c && d",
            "a == b && c != d",
            "a + 1 < b - 1",
            "1..n + 1",
            "a |> f == b |> g",
            "-a + b",
            "!a && b",
            "- -a",
            "-a.b",
            "!a.empty?",
            "-1",
            "(a + b) * c",
            "a\n  + b\n  * c",
        ],
        expr
    ));
}

#[test]
fn postfix() {
    insta::assert_snapshot!(table(
        &[
            "f()",
            "f(a, b,)",
            "f(cents: 5000, x)",
            "f(a)(b)",
            "x.f",
            "x.f.g",
            "x.f(a).g(b)",
            "xs[0][1]",
            "xs[i + 1].f",
            "pair.0.1",
            "f(a)?",
            "f(a)?.b?.c",
            "(a)?",
            "xs.empty?",
            "task.test.result",
            "result.unwrap.0.balance",
            "self.cents / 100",
            "Gateway.refund(p.id, amt)",
            "f(\n  a,\n  b\n)",
            "xs\n  .map(f)\n  .sum",
        ],
        expr
    ));
}

#[test]
fn operands() {
    insta::assert_snapshot!(table(
        &[
            "()",
            "(a)",
            "(a, b)",
            "[]",
            "[1, 2, 3,]",
            "USD",
            "Some(x)",
            "Money { cents: 1250, ccy }",
            "Account { ..acct, balance: 0 }",
            "|x| x + 1",
            "|| 42",
            "|x: Int, y| x",
            "|x| |y| x + y",
            "f(|x| x, y)",
            "return",
            "return a + b",
            "a || return b",
            "break",
            "spawn Db.find_user(id)",
            r#"r"raw""#,
        ],
        expr
    ));
}

#[test]
fn interpolation() {
    insta::assert_snapshot!(table(
        &[
            r##""a #{x} b""##,
            r##""#{a}#{b}""##,
            r##""\#{no} #{yes}\n""##,
            r##""#{f("in #{y}")}""##,
            r##""#{Money { cents: 1, ccy }}""##,
            "\"\"\"\n  a #{x}\n    b\n  \"\"\"",
            // Errors stay inside the string.
            r##"f("#{}", b)"##,
            r##"f("#{+}", b)"##,
            r##"f("#{a b}", b)"##,
            r##"f("#{ ) }", b)"##,
            r##"f("#{g(}", b)"##,
            r##"f("#{xs[1)}", b)"##,
            r##"f("#{a, b}", c)"##,
        ],
        expr
    ));
}

#[test]
fn implication() {
    insta::assert_snapshot!(table(
        &[
            "a => b",
            "a => b => c",
            "a || b => c && d",
            "(a => b) && c",
            "all(a => b)",
            "result.ok? => result.unwrap.balance >= 0",
        ],
        contract
    ));
}

/// Braces and `=>` mean different things in heads and guards (D-24).
#[test]
fn contexts() {
    insta::assert_snapshot!(table(
        &[
            "c == USD { a }",
            "(Money { cents: 1 }) { a }",
            "f(M { c: 1 }) {"
        ],
        head
    ));
    insta::assert_snapshot!("guards", table(&["a > 1 => b", "f(a => b) => c"], guard));
}

#[test]
fn errors() {
    insta::assert_snapshot!(table(
        &[
            "",
            "a +",
            "+ a",
            "a + * b",
            "a < b < c",
            "a == b == c",
            "1..2..3",
            "a => b",
            "f(a => b)",
            "f(a b)",
            "f(a, , b)",
            "f(a",
            "f(xs[1)",
            "[a, (b, c]",
            "[a, ), b]",
            "xs[]",
            "xs[1",
            "a.",
            "a.Foo",
            "a.0x1",
            "a.1_0",
            "(a,)",
            "Money { }",
            "Money { ..m }",
            "Money { cents: 1, ..m }",
            "Money { cents 1, ccy }",
            "|x",
            "|x y| z",
            "|x: A | B| x",
            "f($)",
        ],
        expr
    ));
}

#[test]
fn refined_types() {
    let ty = |src: &str| {
        run(
            src,
            |p| p.parse_type(),
            |t| match &t.kind {
                crate::ast::TypeKind::Refined { base, predicate } => {
                    format!("{} where {}", show_type(base), show(predicate))
                }
                _ => show_type(t),
            },
        )
    };
    let sources = [
        "Int where self > 0",
        "Int where self >= 0, ccy: Currency",
        "Decimal where self >= 0.00 && self <= 100.00",
        "List[T] where self.len > 0 => ok",
        "Int where self > 0 = 5",
        "Int where",
    ];
    let shown: Vec<String> = sources
        .iter()
        .map(|s| format!("{s:<46} {}", ty(s)))
        .collect();
    insta::assert_snapshot!(shown.join("\n"));
}

/// The examples in `plat explain` for codes that expressions produce.
#[test]
fn explained_expression_examples_are_accurate() {
    for (src, code) in [
        ("0 <= n <= 100", "PT0107"),
        ("1..5..10", "PT0107"),
        ("paid => shipped", "PT0110"),
    ] {
        let shown = expr(src);
        assert_eq!(shown.matches("PT0").count(), 1, "{shown}");
        assert!(shown.contains(code), "{shown}");
    }
    for fixed in ["0 <= n && n <= 100", "!paid || shipped"] {
        assert!(!expr(fixed).contains("PT0"), "{fixed}");
    }
}

/// Every binary operator against every other, compared with a separate
/// definition of the table: full parenthesization by precedence climbing over
/// a flat list, written without the parser's loop.
#[test]
fn every_pair_of_operators_groups_by_the_table() {
    let table: &[(&str, u8)] = &[
        ("||", 2),
        ("&&", 3),
        ("==", 4),
        ("<", 4),
        ("..", 5),
        ("|>", 6),
        ("+", 7),
        ("-", 7),
        ("*", 8),
        ("/", 8),
        ("%", 8),
    ];
    for &(op1, level1) in table {
        for &(op2, level2) in table {
            let shown = expr(&format!("a {op1} b {op2} c"));
            let right = format!("({op1} a ({op2} b c))");
            let left = format!("({op2} ({op1} a b) c)");
            let expected = if level2 > level1 { &right } else { &left };
            let tree = shown.lines().next().unwrap_or("");
            assert_eq!(tree, expected, "a {op1} b {op2} c");
            let chained = level1 == level2 && matches!(level1, 4 | 5);
            assert_eq!(shown.contains("PT0107"), chained, "{shown}");
        }
    }
}

fn height(e: &Expr) -> usize {
    1 + match &e.kind {
        ExprKind::Unary { operand: e, .. } | ExprKind::Try(e) | ExprKind::Paren(e) => height(e),
        ExprKind::Field { base, .. } | ExprKind::TupleField { base, .. } => height(base),
        ExprKind::Binary { lhs, rhs, .. } => height(lhs).max(height(rhs)),
        ExprKind::Index { base, index } => height(base).max(height(index)),
        ExprKind::Call {
            callee: base, args, ..
        }
        | ExprKind::MethodCall {
            receiver: base,
            args,
            ..
        } => {
            let deepest = args.iter().map(|a| height(&a.value)).max();
            height(base).max(deepest.unwrap_or(0))
        }
        ExprKind::List(items) => items.iter().map(height).max().unwrap_or(0),
        _ => 0,
    }
}

/// Long chains make deep trees without recursion. All of them must stop at the
/// limit, with one error, and no tree may exceed it.
#[test]
fn long_chains_are_limited() {
    with_compiler_stack(check_long_chains_are_limited);
}

fn check_long_chains_are_limited() {
    let n = 50_000;
    for src in [
        format!("a{}", " + a".repeat(n)),
        format!("a{}", ".f".repeat(n)),
        format!("a{}", "()".repeat(n)),
        format!("a{}", "[0]".repeat(n)),
        format!("f(){}", "?".repeat(n)),
        format!("{}a", "-".repeat(n)),
        format!("{}a{}", "(".repeat(n), ")".repeat(n)),
        format!("{}a{}", "[".repeat(n), "]".repeat(n)),
        "|x| ".repeat(n) + "a",
        "a => ".repeat(n) + "a",
        // Mixed: each level of nesting adds its own chain.
        (0..100).fold("a".to_string(), |s, _| {
            format!("({s}){}", " + a".repeat(50))
        }),
    ] {
        let start: String = src.chars().take(12).collect();
        let shown = contract(&src);
        assert_eq!(shown.matches("PT0").count(), 1, "{start}");
        assert!(shown.contains("PT0103"), "{start}");
    }
}

#[test]
fn chains_below_the_limit_are_fine() {
    with_compiler_stack(check_chains_below_the_limit_are_fine);
}

fn check_chains_below_the_limit_are_fine() {
    for (src, deep) in [
        (format!("a{}", " + a".repeat(900)), 900),
        (format!("a{}", ".f(a + a)".repeat(900)), 900),
        (
            (0..20).fold("a".to_string(), |s, _| {
                format!("({s}){}", " + a".repeat(30))
            }),
            600,
        ),
    ] {
        let file = source(&src);
        let mut p = Parser::new(FileId(0), file.text(), &lex(FileId(0), &file));
        let tree = p.parse_expr().expect("below the limit");
        assert!(height(&tree) >= deep);
        assert!(height(&tree) <= MAX_HEIGHT as usize);
    }
}

#[test]
fn any_token_sequence_is_handled() {
    let pieces = [
        "a ", "A ", "1 ", "+", "-", "<", "=>", "|", "?", ".", "(", ")", "[", "]", "{", "}", ",",
        ":", "..", "return ", "\"#{", "}\"", "$", "\n",
    ];
    let mut frontier = vec![String::new()];
    for _ in 0..4 {
        frontier = frontier
            .iter()
            .flat_map(|s| pieces.iter().map(move |p| format!("{s}{p}")))
            .collect();
        for src in &frontier {
            let shown = expr(src);
            assert!(
                !shown.starts_with("FAILED") || shown.contains("PT0"),
                "{src:?}: {shown}"
            );
            assert!(
                !shown.contains("ERROR") || shown.contains("PT0"),
                "{src:?}: {shown}"
            );
        }
    }
}

/// A function type between bars must not take the closing bar (D-31).
#[test]
fn function_types_between_bars() {
    for src in [
        "|f: fn() -> Int| f()",
        "|f: fn(A) -> fn(B) -> C, x| f(x)",
        "|f: block() -> Int| f()",
        "|x: List[A | B]| x",
    ] {
        let shown = expr(src);
        assert!(shown.starts_with(r"(\["), "{shown}");
        assert!(!shown.contains("PT0") && !shown.contains("rest"), "{shown}");
    }
}
