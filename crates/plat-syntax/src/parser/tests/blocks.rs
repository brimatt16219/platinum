//! Blocks, statements, and control flow. A block is shown as `{stmt; stmt => tail}`.

use plat_diag::FileId;

use super::exprs::show;
use super::shapes::{list, run, show_pattern, show_type, with_compiler_stack};
use super::source;
use crate::ast::{Arm, Block, BlockArg, Expr, Place, PlaceStep, Stmt, StmtKind};
use crate::lexer::lex;
use crate::parser::{PResult, Parser, parse};

pub(super) fn show_block(b: &Block) -> String {
    let stmts: Vec<String> = b.stmts.iter().map(show_stmt).collect();
    let stmts = stmts.join("; ");
    match (&b.tail, stmts.as_str()) {
        (None, _) => format!("{{{stmts}}}"),
        (Some(tail), "") => format!("{{=> {}}}", show(tail)),
        (Some(tail), _) => format!("{{{stmts}; => {}}}", show(tail)),
    }
}

pub(super) fn show_block_arg(b: &BlockArg) -> String {
    let params = list(&b.params, |p| p.name.name.clone());
    format!("[{params}]{}", show_block(&b.body))
}

pub(super) fn show_arm(arm: &Arm) -> String {
    let guard = arm
        .guard
        .as_ref()
        .map_or(String::new(), |g| format!(" if {}", show(g)));
    format!(
        "<{}{guard} -> {}>",
        show_pattern(&arm.pattern),
        show(&arm.body)
    )
}

fn show_place(p: &Place) -> String {
    p.path
        .iter()
        .fold(p.root.name.clone(), |shown, step| match step {
            PlaceStep::Field(f) => format!("{shown}.{}", f.name),
            PlaceStep::Index(i) => format!("{shown}[{}]", show(i)),
        })
}

fn show_stmt(s: &Stmt) -> String {
    let ty = |ty: &Option<crate::ast::Type>| {
        ty.as_ref()
            .map_or(String::new(), |t| format!(":{}", show_type(t)))
    };
    let invariants = |list: &[Expr]| {
        list.iter()
            .map(|e| format!(" inv {}", show(e)))
            .collect::<String>()
    };
    match &s.kind {
        StmtKind::Let {
            pattern,
            ty: t,
            value,
        } => {
            format!("let {}{} {}", show_pattern(pattern), ty(t), show(value))
        }
        StmtKind::Var { name, ty: t, value } => {
            format!("var {}{} {}", name.name, ty(t), show(value))
        }
        StmtKind::Assign { place, op, value } => {
            format!("{} {op:?} {}", show_place(place), show(value))
        }
        StmtKind::While {
            cond,
            invariants: inv,
            body,
        } => {
            format!(
                "while {}{} {}",
                show(cond),
                invariants(inv),
                show_block(body)
            )
        }
        StmtKind::For {
            pattern,
            iter,
            invariants: inv,
            body,
        } => {
            let pattern = show_pattern(pattern);
            format!(
                "for {pattern} {}{} {}",
                show(iter),
                invariants(inv),
                show_block(body)
            )
        }
        StmtKind::Assert { cond, message } => match message {
            Some(m) => format!("assert {} {m:?}", show(cond)),
            None => format!("assert {}", show(cond)),
        },
        StmtKind::Expr(e) => show(e),
        StmtKind::Error => "ERROR".into(),
    }
}

fn block(src: &str) -> String {
    run(src, |p| p.parse_block(), show_block)
}

fn expr(src: &str) -> String {
    run(src, |p| p.parse_expr(), show)
}

/// Source and result on separate lines, since blocks are long.
fn cases(sources: &[&str], show: fn(&str) -> String) -> String {
    sources
        .iter()
        .map(|s| format!("{s}\n  --> {}\n\n", show(s)))
        .collect()
}

#[test]
fn statements() {
    insta::assert_snapshot!(cases(
        &[
            "{}",
            "{ x }",
            "{ x; }",
            "{\n  x\n}",
            "{ a; b; c }",
            "{\n  let y = f(x)\n\n  log(y)\n  y + 1\n}",
            "{ let (a, b): (Int, Int) = p }",
            "{ let n: Int where self > 0 = 5 }",
            "{ var total = 0.0f }",
            "{ total += x; total -= 1; total *= 2; total /= 2; total = 0 }",
            "{ acct.balance -= 10; xs[i + 1] = v; rows[i].total = 0 }",
            "{ assert r.ok?; assert a => b, \"why\" }",
            "{ x /// note\n  y /// note\n}",
            "{ /// note\n  x }",
            "{ return }",
            "{\n  return\n  x\n}",
        ],
        block
    ));
}

#[test]
fn loops() {
    insta::assert_snapshot!(cases(
        &[
            "{ while true { f() } }",
            "{ for x in xs { f(x) } }",
            "{ for (k, v) in m.entries { f(k) } }",
            "{\n  while i < accts.len\n    invariant i >= 0\n    invariant sum >= 0\n  {\n    sum += accts[i].balance\n    i += 1\n  }\n  sum\n}",
            "{ while (xs.any? { |x| x > 3 }) { break } }",
            "{ for x in xs.filter(|y| y > 1) { continue } }",
        ],
        block
    ));
}

#[test]
fn if_and_match() {
    insta::assert_snapshot!(cases(
        &[
            "if a { b }",
            "if a { b } else { c }",
            "if a { 1 } else if b { 2 } else if c { 3 } else { 4 }",
            "if a {\n  1\n}\nelse if b {\n  2\n}\nelse {\n  3\n}",
            "if c == USD { a }",
            "if p.closed? { return Err(Closed) }",
            "if (xs.any? { |x| x > 3 }) { a }",
            "if a { 1 } else { 2 } + 3",
            "match s {\n  Circle(r) => r * r,\n  Rect(w, h) => w * h,\n}",
            "match body() {\n  Ok(v) => return Ok(v),\n  Err(e) if n < times => { n += 1 },\n  Err(e) => return Err(e),\n}",
            "match n {\n  0 => a\n  1 | 2 => b\n  _ => c\n}",
            "match n { -1 => { a } -2 => { b }\n  -3 => c,\n  -4 => d }",
            "match x {}",
            "match c { A => USD, B => Money { cents: 1 } }",
            "match x { A => if y { 1 } else { 2 }, _ => match z { _ => 3 } }",
        ],
        expr
    ));
}

#[test]
fn trailing_blocks_and_lambdas() {
    insta::assert_snapshot!(cases(
        &[
            "xs.each { |x| f(x) }",
            "xs.fold(0) { |a, b| a + b }",
            "retry(3) { f() }?",
            "scope_of { x }",
            "f { || 1 }",
            "f { |x: Int, y| x }",
            "xs\n  .reject { |i| i.paid? }\n  .map { |i| i.amount }\n  .sum",
            "xs.each { |x|\n  let y = x\n  y\n}",
            "f(xs.map { |x| x }, y)",
            " fn(x: Int) -> Int { x + 1 }",
            " fn() { f() }",
            " fn(x: Int) -> Int where self > 0 { x }",
            "{ a }",
            "f(x) { a } { b }",
        ],
        expr
    ));
}

#[test]
fn handle_and_scope() {
    insta::assert_snapshot!(cases(
        &[
            "handle Gateway with FakeGateway { up?: true } { f() }",
            "handle Gateway with StripeGateway.new(key) { run_app() }",
            "handle Db with mem { f() }",
            "handle Db with Mem { f() }",
            "handle Db with Mem {}",
            "handle Db with Mem { ..base, a: 1 } { f() }",
            "handle Db with Mem { a, b } { f() }",
            "handle A with a {\n  handle B with b {\n    f()\n  }\n}",
            "scope {\n  let u = spawn Db.find(id)\n  u.await?\n}",
        ],
        expr
    ));
}

#[test]
fn statement_errors() {
    insta::assert_snapshot!(cases(
        &[
            "{ let x }",
            "{ let = 1\n  ok }",
            "{ let X = }",
            "{ var 1 = 2; ok }",
            "{ a b }",
            "{ f() = 1; ok }",
            "{ a + b += 1; ok }",
            "{ a => b; ok }",
            "{ while { } }",
            "{ while x ok }",
            "{ for in xs { } }",
            "{ assert a, b; ok }",
            "{ assert a, \"#{b}\"; ok }",
            "{ 5 { a } }",
            "{ a; ); b }",
            "{ a",
            "{ f(1, 2\n  let y = 3\n  y }",
            "{ [1, (2\n  let y = 3\n  f(y }",
            "{ let a = \n  let b = 2\n  b }",
            "{ let a = {\n  let b = 2\n  b }",
            "{ \"#{f(let}\"; ok }",
            "{ \"#{let x}\"; ok }",
        ],
        block
    ));
}

#[test]
fn control_flow_errors() {
    insta::assert_snapshot!(cases(
        &[
            "if { a }",
            "if a b",
            "if a { b } else c",
            "if x = 1 { a }",
            "match x",
            "match { }",
            "match x { A 1, B => 2 }",
            "match x { A => , B => 2 }",
            "match x { A => 1 B => 2 }",
            "match x { 1 + => 2, B => 3 }",
            "match x { A => 1, ), B => 2 }",
            "match x { A if => 1, B => 2 }",
            "match x { A => 1,",
            "handle gateway with g { a }",
            "handle G g { a }",
            " fn(x) { x }",
            " fn(x: Int) x",
            "f { |x y| a }; b",
            "scope a",
        ],
        expr
    ));
}

/// Every statement after a mistake is still found.
#[test]
fn one_mistake_per_statement() {
    let shown =
        block("{\n  let = 1\n  let a = +\n  f(1\n  let b = 2\n  g())\n  x y\n  let c = 3\n}");
    for kept in ["let b 2", "let c 3"] {
        assert!(shown.contains(kept), "{shown}");
    }
    assert!(shown.matches("PT0").count() <= 6, "{shown}");
}

#[test]
fn explained_statement_example_is_accurate() {
    let shown = block("{ total() = 5 }");
    assert_eq!(shown.matches("PT0").count(), 1, "{shown}");
    assert!(shown.contains("PT0108"), "{shown}");
}

/// A long `else if` chain is flat, not deep.
#[test]
fn long_else_if_chains_are_fine() {
    let src = format!(
        "if a {{ 1 }}{} else {{ 3 }}",
        " else if b { 2 }".repeat(5000)
    );
    assert!(!expr(&src).contains("PT0"));
}

#[test]
fn deep_blocks_are_one_error() {
    for (open, close) in [
        ("{ ", "}"),
        ("if a { ", "}"),
        ("while a { ", "}"),
        ("match a { _ => ", "}"),
        ("f { ", "}"),
        ("fn() { ", "}"),
        ("handle A with a { ", "}"),
        ("scope { ", "}"),
    ] {
        let src = format!("{{ {}x{} }}", open.repeat(20_000), close.repeat(20_000));
        let shown = with_compiler_stack(move || block(&src));
        assert_eq!(shown.matches("PT0").count(), 1, "{open}");
        assert!(shown.contains("PT0103"), "{open}");
    }
}

/// Function bodies from the examples parse without errors.
#[test]
fn example_bodies_parse() {
    let sources = [
        include_str!("../../../../../examples/shapes.plat"),
        include_str!("../../../../../examples/bank.plat"),
        include_str!("../../../../../examples/refund.plat"),
        include_str!("../../../../../examples/dashboard.plat"),
        include_str!("../../../../../examples/hello.plat"),
    ];
    let mut bodies = 0;
    for src in sources {
        let file = source(src);
        let lexed = lex(FileId(0), &file);
        let mut p = Parser::new(FileId(0), file.text(), &lexed);
        // A `{` in the first column, or ending the line of a `fn main` or
        // `test`, opens a body.
        for (i, line) in src.lines().enumerate() {
            let starts = line == "{"
                || ((line.starts_with("fn ") || line.starts_with("test ")) && line.ends_with('{'));
            if !starts {
                continue;
            }
            let offset: usize = src.lines().take(i).map(|l| l.len() + 1).sum();
            let brace = (offset + line.len() - 1) as u32;
            p.pos = lexed
                .tokens
                .iter()
                .position(|t| t.span.start == brace)
                .expect("a brace");
            let body: PResult<Block> = p.parse_block();
            assert!(body.is_ok());
            bodies += 1;
        }
        let problems: Vec<_> = p
            .diagnostics
            .iter()
            .map(|d| (&d.message, d.primary.span))
            .collect();
        assert!(problems.is_empty(), "{problems:?}");
    }
    assert!(bodies >= 12, "only {bodies} bodies found");
}

#[test]
fn any_token_sequence_is_handled() {
    let pieces = [
        "let ", "a ", "A ", "= ", "if ", "else ", "match ", "=> ", "{", "}", "(", ")", "|", ",",
        ";", "\n", "\"#{", "}\"", "handle ", "fn",
    ];
    let mut frontier = vec!["{".to_string()];
    for _ in 0..4 {
        frontier = frontier
            .iter()
            .flat_map(|s| pieces.iter().map(move |p| format!("{s}{p}")))
            .collect();
        for src in &frontier {
            let shown = block(src);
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
    // The whole-file entry point too, since it decides what is silent.
    assert!(
        !parse(FileId(0), &source("import a\n"))
            .diagnostics
            .has_errors()
    );
}
