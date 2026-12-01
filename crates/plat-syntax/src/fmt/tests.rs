use std::path::Path;

use plat_diag::{FileId, SourceFile};

use super::{FormatError, format};
use crate::doc::WIDTH;
use crate::lexer::lex;

fn source(src: &str) -> SourceFile {
    SourceFile::new("test.plat", src).expect("small")
}

fn fmt(src: &str) -> Result<String, String> {
    format(FileId(0), &source(src)).map_err(|e| match e {
        FormatError::Syntax(d) => format!(
            "syntax: {:?}",
            d.iter().map(|d| &d.message).collect::<Vec<_>>()
        ),
        FormatError::Internal(what) => format!("INTERNAL: {what}"),
    })
}

/// Formats, and checks that formatting again changes nothing.
fn stable(src: &str) -> String {
    let once = fmt(src).unwrap_or_else(|e| panic!("{e}\n--- source\n{src}"));
    let twice = fmt(&once).unwrap_or_else(|e| panic!("second time: {e}\n--- first result\n{once}"));
    assert_eq!(once, twice, "not idempotent\n--- source\n{src}");
    once
}

/// Like `stable`, for statements in a function.
fn body(src: &str) -> String {
    stable(&format!("fn f() {{\n{src}\n}}\n"))
}

/// The stack the compiler promises itself (DECISIONS D-31).
fn with_compiler_stack(f: impl FnOnce() + Send + 'static) {
    let thread = std::thread::Builder::new().stack_size(16 * 1024 * 1024);
    thread
        .spawn(f)
        .expect("thread starts")
        .join()
        .expect("no panic");
}

#[test]
fn the_deepest_programs_fit_in_the_stack() {
    with_compiler_stack(|| {
        let nest = |open: &str, close: &str, n| format!("{}a{}", open.repeat(n), close.repeat(n));
        body(&nest("if a { ", "}", 55));
        body(&nest("f(", ")", 110));
        body(&nest("R { x: ", " }", 110));
        body(&nest("f { ", "}", 55));
        body(&format!("a{}", " + a".repeat(900)));
        body(&format!("a{}", ".f(x)".repeat(900)));
    });
}

fn files(dir: &str) -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(dir);
    let mut found = Vec::new();
    for entry in std::fs::read_dir(root).expect("a directory") {
        let path = entry.expect("readable").path();
        if path.extension().is_some_and(|e| e == "plat") {
            let text = std::fs::read_to_string(&path).expect("readable");
            found.push((path.display().to_string(), text));
        }
    }
    found.sort();
    found
}

/// All programs in the repository that parse.
fn valid_programs() -> Vec<(String, String)> {
    let dirs = [
        "examples",
        "examples/broken",
        "tests/ui/lex",
        "tests/ui/parse",
    ];
    let all = dirs.iter().flat_map(|d| files(d));
    let valid: Vec<_> = all
        .filter(|(_, text)| !matches!(fmt(text), Err(e) if e.starts_with("syntax")))
        .collect();
    assert!(valid.len() >= 10, "only {} programs", valid.len());
    valid
}

#[test]
fn every_program_is_stable() {
    with_compiler_stack(check_every_program_is_stable);
}

fn check_every_program_is_stable() {
    for (_, text) in valid_programs() {
        stable(&text);
    }
}

/// The examples are the style reference. This shows what formatting changes.
#[test]
fn examples_formatted() {
    let mut all = String::new();
    for (path, text) in files("examples") {
        let name = path.rsplit(['/', '\\']).next().unwrap_or("").to_string();
        all.push_str(&format!("=== {name}\n{}\n", stable(&text)));
    }
    insta::assert_snapshot!(all);
}

#[test]
fn line_breaks_follow_the_author() {
    insta::assert_snapshot!(
        [
            body("f( a,b )"),
            body("f(a,\n b)"),
            body("f(\n a, b)"),
            body("let xs=[1,2,\n3]"),
            body("let m = Money{cents:1,ccy}"),
            body("let m = Money {\n cents: 1, ccy }"),
            body("xs.map{|x|x}.sum"),
            body("xs.map { |x| x }\n.sum"),
            body("xs.each { |x|\n f(x) }"),
            body("f(a, xs.map { |x|\n g(x)\n})"),
            body("let y = a+b\n *c"),
            body("let y = a +\n b - c"),
            body("if a{b}else{c}"),
            body("if a {\nb } else { c }"),
            body("match x { A=>1, B=>2 }"),
            body("match x { A=>1\n B=>{2} }"),
            body("a; b;c"),
            body("xs.each { |x| a; b }"),
            stable("type A=B|C"),
            stable("type A = B\n | C"),
            stable("type A =\n | B | C(x:Int)"),
            stable("cap C { fn a() -> Int }"),
            stable("cap C { fn a()\n fn b() }"),
            stable("trait T { fn a(self) requires x }"),
            stable("impl T { fn a(self) ensures x { while a invariant b { c } } }"),
            stable("fn f() { while a invariant b { c } }"),
            body("f(Money {\n cents: 1 }, xs.map { |x|\n a\n b })"),
            body("let y = total + xs.map { |x|\n a\n b }"),
            body("match x { A => f {\n a }, B => c }"),
        ]
        .join("----\n")
    );
}

#[test]
fn long_lines_are_split() {
    let long = "argument_number_".to_string();
    let args: Vec<String> = (0..6).map(|i| format!("{long}{i}")).collect();
    let args = args.join(", ");
    insta::assert_snapshot!([
        body(&format!("some_function({args})")),
        body(&format!("let total = [{args}]")),
        body(&format!("let x = {}", args.replace(", ", " + "))),
        body("let total = invoices_of_the_customer.reject { |i| i.paid? }.map { |i| i.amount_in_cents }.sum_of_all_values"),
        body("receiver.one_call_with_a_long_name(the_first_argument_of_the_call, the_second_argument_of_the_call)"),
        stable("pub fn refund(p: Payment, amt: Money) -> Result[Refund, Closed | OverLimit | CurrencyMismatch | GatewayDown] { x }"),
        stable("pub fn a_long_name_for_a_function(first_parameter: Int, second_parameter: Int, third_parameter: Int) { x }"),
        stable("type Shape = Circle(radius: Float) | Rectangle(width: Float, height: Float) | Triangle(a: Float, b: Float)"),
        stable("import std.collections.lists { first_name, second_name, third_name, fourth_name, fifth_name, sixth }"),
    ]
    .join("----\n"));
}

#[test]
fn headers() {
    insta::assert_snapshot!(
        [
            stable("fn main() needs Console{x}"),
            stable("fn main() needs Console, Net\n{x}"),
            stable("fn f(a:Int)->Int requires a>0{a}"),
            stable("fn f() needs A requires x ensures y { a }"),
            stable("fn f()\n -> Int { a }"),
            stable("fn f[T:Ord+Show,U](self,x:T)->U where self>0{x}"),
            stable("trait T{fn a(self)->Int requires x\n fn b(self)}"),
            stable("impl[T:Show]Show for List[T]{pub fn a(self){}}"),
            stable("/// doc\n#[a] #[b(X, 1)]\npub fn f(){}"),
            stable("type F = fn(Int)->Int needs Net,Clock"),
            stable("type One = | A\ntype Id = Id(Int)"),
            body("while a\n invariant b\n invariant c { d }"),
            body("handle A with B{x:1}{c}"),
        ]
        .join("----\n")
    );
}

#[test]
fn comments() {
    insta::assert_snapshot!(
        [
            stable("// top\n\n// second\nfn f() {} // after\n\n\n\n// end"),
            body("// first\na // after a\n// own\n\n// another\nb\n// last"),
            body("// only"),
            body("f(a, // one\n b) // two"),
            body("f(a, b\n // end\n)"),
            body("let x = a + // why\n b"),
            body("let x = /* inline */ a"),
            body("match x {\n // first\n A => 1, // one\n\n B => 2\n // last\n}"),
            body("if a { // why\n b\n} else {\n // nothing\n}"),
            body("xs\n // step one\n .map(f)\n .sum"),
            stable("type M = {\n // cents\n cents: Int, // always positive\n ccy: Currency\n}"),
            stable("type S =\n // round\n | Circle // a\n | Rect"),
            stable("fn f()\n // why\n needs A // a\n ensures b // b\n{ }"),
            stable("impl T {\n // one\n fn a() {}\n\n // two\n}"),
            stable("/* a\n   b */\nfn f() {}"),
            body("let s = \"#{ /* kept */ x }\" // after"),
        ]
        .join("----\n")
    );
}

/// Cases where printing the obvious thing would change the meaning.
#[test]
fn meaning_is_kept() {
    for (src, part) in [
        ("a; -1", "a\n  -1"),
        ("a; |x| x", "a;\n  |x| x"),
        ("a; - 1 // c", "a\n  -1 // c"),
        ("a; // c\n |x| x", "a; // c\n  |x| x"),
        ("x ?", "x ?"),
        ("a.b ?.c", "a.b ?.c"),
        ("x? ?", "x??"),
        ("(x)?", "(x)?"),
        ("f { || |x| x }", "f { || |x| x }"),
        ("f { || 1 }", "f { 1 }"),
        ("fn_() ?", "fn_()?"),
        ("a - -b", "a - -b"),
        ("- - a", "--a"),
        (
            "match x { - 1 => a, 1 ..= 2 => b }",
            "match x { -1 => a, 1..=2 => b }",
        ),
        (
            "match x { A => { a } -1 => b }",
            "match x { A => { a }, -1 => b }",
        ),
        ("0xFF + 1_000.50 + 2.0e-3f", "0xFF + 1_000.50 + 2.0e-3f"),
        ("r#\"a\"b\"#", "r#\"a\"b\"#"),
        ("(a + b) * c", "(a + b) * c"),
        ("a+b*c", "a + b * c"),
        (
            "if (xs.any? { |x| x }) { a }",
            "if (xs.any? { |x| x }) { a }",
        ),
        ("{ a; }", "{ a }"),
    ] {
        let out = body(src);
        assert!(out.contains(part), "{src:?} became\n{out}");
    }
}

#[test]
fn strings_are_untouched() {
    let src =
        "fn f() {\n      let s = \"\"\"\n        a #{ x  +  y }\n          b\n        \"\"\"\n}\n";
    let out = stable(src);
    assert!(
        out.contains("\"\"\"\n        a #{ x  +  y }\n          b\n        \"\"\""),
        "{out}"
    );
}

#[test]
fn windows_line_endings_become_unix() {
    let out = stable("// a\r\nfn f() {\r\n  a\r\n\r\n  b\r\n}\r\n");
    assert_eq!(out, "// a\nfn f() {\n  a\n\n  b\n}\n");
}

#[test]
fn files_that_do_not_parse_are_refused() {
    assert!(matches!(fmt("fn"), Err(e) if e.starts_with("syntax")));
}

#[test]
fn empty_files() {
    assert_eq!(stable(""), "");
    assert_eq!(stable("\n\n"), "");
    assert_eq!(stable("// only a comment"), "// only a comment\n");
}

#[test]
fn lines_fit_when_they_can() {
    with_compiler_stack(check_lines_fit_when_they_can);
}

fn check_lines_fit_when_they_can() {
    for (path, text) in valid_programs() {
        for line in stable(&text).lines() {
            // Comments and strings are never split, and neither are lines that
            // consist of one long token.
            let splittable = line.contains(", ") && !line.contains("//") && !line.contains('"');
            assert!(
                line.chars().count() <= WIDTH || !splittable,
                "{path}: {line}"
            );
        }
    }
}

/// The programs with the most variety, for the generated tests.
fn varied_programs() -> Vec<(String, String)> {
    let mut all = valid_programs();
    all.retain(|(path, _)| {
        ["valid_program.plat", "refund.plat", "bank.plat"]
            .iter()
            .any(|n| path.ends_with(n))
    });
    assert_eq!(all.len(), 3);
    all
}

/// Inserts `piece` before each token in turn. That takes over a minute, so by
/// default only before every seventh. Set PLAT_EXHAUSTIVE=1 after changing the
/// formatter or the parser.
fn with_piece_everywhere(text: &str, piece: &str, mut check: impl FnMut(&str)) {
    let file = source(text);
    let mut last = u32::MAX;
    let step = if std::env::var_os("PLAT_EXHAUSTIVE").is_some() {
        1
    } else {
        7
    };
    let mut place = 0;
    for t in lex(FileId(0), &file).tokens {
        let start = t.span.start;
        // Not twice in one place, and not inside a string.
        let in_string = matches!(
            t.kind,
            crate::token::TokenKind::StrMiddle { .. }
                | crate::token::TokenKind::StrEnd { .. }
                | crate::token::TokenKind::InterpStart
        );
        if start == last || in_string {
            continue;
        }
        last = start;
        place += 1;
        if place % step != 0 {
            continue;
        }
        let (before, after) = text.split_at(start as usize);
        check(&format!("{before}{piece}{after}"));
    }
}

/// A comment anywhere must survive, and the result must be stable. Places
/// where the insertion breaks the syntax do not count.
#[test]
fn comments_anywhere_survive() {
    with_compiler_stack(check_comments_anywhere_survive);
}

fn check_comments_anywhere_survive() {
    let mut checked = 0;
    for (path, text) in varied_programs() {
        for piece in ["/* note */ ", "// note\n", "\n// note\n"] {
            with_piece_everywhere(&text, piece, |changed| match fmt(changed) {
                Err(e) if e.starts_with("syntax") => {}
                Err(e) => panic!("{path}: {e}\n{changed}"),
                Ok(out) => {
                    checked += 1;
                    assert!(out.contains("note"));
                    let twice = fmt(&out).unwrap_or_else(|e| panic!("{path}: {e}\n{out}"));
                    assert_eq!(out, twice, "{path}: not idempotent\n--- source\n{changed}");
                }
            });
        }
    }
    assert!(checked > 150, "only {checked}");
}

/// A line break anywhere must not upset the formatter either.
#[test]
fn line_breaks_anywhere_are_stable() {
    with_compiler_stack(check_line_breaks_anywhere_are_stable);
}

fn check_line_breaks_anywhere_are_stable() {
    let mut checked = 0;
    for (path, text) in varied_programs() {
        for piece in ["\n", "\n\n\n"] {
            with_piece_everywhere(&text, piece, |changed| match fmt(changed) {
                Err(e) if e.starts_with("syntax") => {}
                Err(e) => panic!("{path}: {e}\n{changed}"),
                Ok(out) => {
                    checked += 1;
                    let twice = fmt(&out).unwrap_or_else(|e| panic!("{path}: {e}\n{out}"));
                    assert_eq!(out, twice, "{path}: not idempotent\n--- source\n{changed}");
                }
            });
        }
    }
    assert!(checked > 150, "only {checked}");
}
