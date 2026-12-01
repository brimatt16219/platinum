//! Declarations, and whole programs.

use plat_diag::FileId;

use super::blocks::show_block;
use super::exprs::show;
use super::shapes::{list, show_type};
use super::source;
use crate::ast::{
    AttrArg, Attribute, ClauseKind, FnDecl, Generic, Item, ItemKind, Method, Param, TypeBody,
};
use crate::parser::parse;

fn show_generics(generics: &[Generic]) -> String {
    if generics.is_empty() {
        return String::new();
    }
    let shown = list(generics, |g| {
        let bounds: Vec<&str> = g.bounds.iter().map(|b| b.name.as_str()).collect();
        match bounds.as_slice() {
            [] => g.name.name.clone(),
            _ => format!("{}:{}", g.name.name, bounds.join("+")),
        }
    });
    format!("[{shown}]")
}

fn show_fn(f: &FnDecl) -> String {
    let params = list(&f.params, |p| match p {
        Param::SelfParam(_) => "self".into(),
        Param::Named { name, ty } => format!("{}:{}", name.name, show_type(ty)),
    });
    let ret = f
        .ret
        .as_ref()
        .map_or(String::new(), |t| format!(" -> {}", show_type(t)));
    let clauses: String = f
        .clauses
        .iter()
        .map(|c| match &c.kind {
            ClauseKind::Needs(caps) => format!(" needs {}", list(caps, |c| c.name.clone())),
            ClauseKind::Requires(e) => format!(" requires {}", show(e)),
            ClauseKind::Ensures(e) => format!(" ensures {}", show(e)),
        })
        .collect();
    let body = f
        .body
        .as_ref()
        .map_or(String::new(), |b| format!(" {}", show_block(b)));
    let generics = show_generics(&f.generics);
    format!("fn {}{generics}({params}){ret}{clauses}{body}", f.name.name)
}

fn show_docs(docs: usize, attributes: &[Attribute]) -> String {
    let mut out = match docs {
        0 => String::new(),
        n => format!("({n} docs) "),
    };
    for a in attributes {
        let args = list(&a.args, |arg| match arg {
            AttrArg::Name(n) => n.name.clone(),
            AttrArg::Literal(l, _) => super::shapes::show_literal(l),
        });
        out.push_str(&format!("@{}({args}) ", a.name.name));
    }
    out
}

fn show_method(m: &Method) -> String {
    let is_pub = if m.is_pub { "pub " } else { "" };
    format!(
        "{}{is_pub}{}",
        show_docs(m.docs.len(), &m.attributes),
        show_fn(&m.decl)
    )
}

fn show_item(item: &Item) -> String {
    let mut out = show_docs(item.docs.len(), &item.attributes);
    if item.is_pub {
        out.push_str("pub ");
    }
    let members = |fns: Vec<String>| fns.iter().map(|f| format!("\n    {f}")).collect::<String>();
    out.push_str(&match &item.kind {
        ItemKind::Import(i) => format!("import {}", list(&i.path, |p| p.name.clone())),
        ItemKind::Fn(f) => show_fn(f),
        ItemKind::Type(t) => {
            let body = match &t.body {
                TypeBody::Record(fields) => {
                    let fields = list(fields, |f| format!("{}:{}", f.name.name, show_type(&f.ty)));
                    format!("record {{{fields}}}")
                }
                TypeBody::Variants(variants) => {
                    let variants = list(variants, |v| match v.fields.len() {
                        0 => v.name.name.clone(),
                        n => format!("{}/{n}", v.name.name),
                    });
                    format!("variants {variants}")
                }
                TypeBody::Alias(ty) => format!("alias {}", show_type(ty)),
            };
            let opaque = if t.is_opaque { "opaque " } else { "" };
            format!(
                "{opaque}type {}{} {body}",
                t.name.name,
                show_generics(&t.generics)
            )
        }
        ItemKind::Trait(t) => {
            let methods = members(t.methods.iter().map(show_method).collect());
            format!(
                "trait {}{}{methods}",
                t.name.name,
                show_generics(&t.generics)
            )
        }
        ItemKind::Impl(i) => {
            let target = i.target.as_ref().map_or(String::new(), |t| {
                format!("{}[{}] for ", t.name.name, list(&t.args, show_type))
            });
            let methods = i.methods.iter().map(show_method);
            let (generics, ty) = (show_generics(&i.generics), show_type(&i.for_type));
            format!("impl{generics} {target}{ty}{}", members(methods.collect()))
        }
        ItemKind::Cap(c) => {
            format!(
                "cap {}{}",
                c.name.name,
                members(c.operations.iter().map(show_method).collect())
            )
        }
        ItemKind::Const(c) => {
            format!(
                "const {}:{} {}",
                c.name.name,
                show_type(&c.ty),
                show(&c.value)
            )
        }
        ItemKind::Test(t) => format!("test {:?} {}", t.name, show_block(&t.body)),
        ItemKind::Error => "ERROR".into(),
    });
    out
}

fn program(src: &str) -> String {
    let file = source(src);
    let parsed = parse(FileId(0), &file);
    let mut out: Vec<String> = parsed.program.items.iter().map(show_item).collect();
    for d in &parsed.diagnostics {
        let at = file.line_col(d.primary.span.start);
        out.push(format!("  {} {}:{} {}", d.code, at.line, at.col, d.message));
    }
    out.join("\n")
}

fn cases(sources: &[&str]) -> String {
    sources
        .iter()
        .map(|s| format!("{s}\n----\n{}\n\n", program(s)))
        .collect()
}

#[test]
fn functions() {
    insta::assert_snapshot!(cases(&[
        "fn main() {}",
        "fn main() needs Console, Net {\n  f()\n}",
        "fn empty?(self) -> Bool { true }",
        "fn first[T](xs: List[T]) -> Option[T] { None }",
        "fn largest[T: Ord + Show, U](xs: NonEmpty[T],) -> T { xs[0] }",
        "pub fn refund(p: Payment, amt: Money) -> Result[Refund, OverLimit | Closed]\n  needs Gateway\n  requires amt.ccy == p.amount.ccy\n  ensures result.ok? => result.unwrap.amount.cents <= p.amount.cents\n{\n  Ok(r)\n}",
        "fn f(n: Int where self > 0) -> Int where self > 0 { n }",
        "fn t(a: A)\n  -> R\n{\n  a\n}",
        "fn retry[T, E](times: Int, body: block() -> Result[T, E]) -> Result[T, E] { body() }",
        "fn g(f: fn(Int) -> Int needs Net, n: Int) { f(n) }",
        "fn h() -> fn(Int) -> Int\n  needs Net\n{ x }",
        "fn r() -> { a: Int } { x }",
    ]));
}

#[test]
fn types() {
    insta::assert_snapshot!(cases(&[
        "type Money = { cents: Int where self >= 0, ccy: Currency }",
        "type P = {\n  x: Int,\n  y: Int\n}",
        "type Currency = USD | EUR | GBP",
        "type Shape =\n  | Circle(radius: Float)\n  | Rect(w: Float, h: Float)",
        "type Option[T] = Some(T) | None",
        "type Id = Id(Int)",
        "type One = | A",
        "type Money = Decimal",
        "type Cents = Int where self >= 0",
        "type NonEmpty[T] = List[T] where self.len > 0",
        "opaque type UserId = Int",
        "pub opaque type T = { a: Int }",
        "type F = fn(Int) -> Int",
    ]));
}

#[test]
fn traits_impls_and_caps() {
    insta::assert_snapshot!(cases(&[
        "trait Show {\n  fn show(self) -> String\n}",
        "trait Eq[T] {\n  fn eq(self, o: T) -> Bool\n  fn ne(self, o: T) -> Bool { !self.eq(o) }\n  fn x(self)\n    -> Int\n    requires a\n}",
        "impl Show for Money {\n  fn show(self) -> String { \"a\" }\n}",
        "impl[T: Show] Show for List[T] { fn show(self) -> String { s } fn b(self) { } }",
        "impl Add[Int] for Money { fn add(self, o: Int) -> Money { self } }",
        "impl Money {\n  pub fn zero() -> Money { m }\n\n  fn secret(self) { }\n}",
        "cap Gateway {\n  fn refund(id: Id, amt: Money) -> Result[Refund, Down]\n  fn status(id: Id) -> Status\n}",
        "cap Db { fn find(id: Int) -> Result[User, NotFound] }",
        "cap Empty {}",
        "trait T {\n  fn a(self) /// note\n  fn b(self)\n}",
    ]));
}

#[test]
fn other_items() {
    insta::assert_snapshot!(cases(&[
        "const FEE: Int = 1",
        "const LIMITS: List[Int] = [\n  1,\n  2\n]",
        "test \"adds\" {\n  assert 1 + 1 == 2\n}",
        "/// one\n/// two\nfn f() {}",
        "#[derive(Eq, Show)]\ntype A = B | C",
        "#[derive(Eq)] #[limit(10, \"x\")] type A = B | C",
        "/// doc\n#[measure]\n/// more\npub fn f() {}",
        "import a\n/// the end",
        "fn f() {} fn g() {}",
        "fn f() {}; fn g() {}",
    ]));
}

#[test]
fn item_errors() {
    insta::assert_snapshot!(cases(&[
        "fn",
        "fn F() {}\nfn ok() {}",
        "fn f {}\nfn ok() {}",
        "fn f(x) {}\nfn ok() {}",
        "fn f(x Int, y: Int) -> Int { x }",
        "fn f() ->\nfn ok() {}",
        "fn f()\nfn ok() {}",
        "fn f() -> Int x }\nfn ok() {}",
        "fn f() needs console {}\nfn ok() {}",
        "fn f() {\n  let x = 1\nfn ok() {}",
        "fn f[]() {}",
        "type A\ntype Ok = Int",
        "type a = Int\ntype Ok = Int",
        "type A =\ntype Ok = Int",
        "type A = {}\ntype Ok = Int",
        "type A = Int | List[T] | () | B",
        "type A = B extra\ntype Ok = Int",
        "type A = { x: Int, y }\ntype Ok = Int",
        "trait T {\n  fn a(\n  fn b(self)\n}\nfn ok() {}",
        "trait T {\n  x\n  fn b(self)\n}\nfn ok() {}",
        "trait T { fn a(self) fn b(self) }",
        "impl (A, B) for T { }\nfn ok() {}",
        "impl T {\n  fn a(self)\n  fn b(self) { }\n}",
        "impl T {\n  fn a() { }\nfn ok() {}",
        "cap c {}\nfn ok() {}",
        "const fee: Int = 1\nfn ok() {}",
        "const FEE = 1\nfn ok() {}",
        "test adds {}\nfn ok() {}",
        "test \"#{x}\" {}\nfn ok() {}",
        "pub import a",
        "pub test \"t\" {}",
        "pub\nfn ok() {}",
        "#[derive]",
        "#[derive(]\nfn ok() {}",
        "#[1]\nfn ok() {}",
        "let x = 1\nfn ok() {}",
    ]));
}

/// Every example, broken ones included, is syntactically valid. Their trees
/// are snapshots, so a change in parsing shows up as a readable difference.
#[test]
fn examples_parse() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut paths = Vec::new();
    for dir in [root.clone(), root.join("broken")] {
        for entry in std::fs::read_dir(dir).expect("examples exist") {
            let path = entry.expect("readable").path();
            if path.extension().is_some_and(|e| e == "plat") {
                paths.push(path);
            }
        }
    }
    paths.sort();
    assert!(paths.len() >= 8);
    let mut all = String::new();
    for path in paths {
        let name = path
            .file_name()
            .expect("a file")
            .to_string_lossy()
            .into_owned();
        let text = std::fs::read_to_string(&path).expect("readable");
        let shown = program(&text);
        assert!(
            !shown.contains("PT0") && !shown.contains("ERROR"),
            "{name}:\n{shown}"
        );
        all.push_str(&format!("=== {name}\n{shown}\n\n"));
    }
    insta::assert_snapshot!(all);
}

/// Cutting any example short at any token, or leaving one token out, must never
/// panic or hang, and must be reported unless what is left is valid.
#[test]
fn damaged_examples_are_handled() {
    let src = include_str!("../../../../../examples/refund.plat");
    let file = source(src);
    let tokens = crate::lexer::lex(FileId(0), &file).tokens;
    for t in &tokens {
        let (start, end) = (t.span.start as usize, t.span.end as usize);
        let cut = &src[..start];
        let without = format!("{}{}", &src[..start], &src[end..]);
        for damaged in [cut, without.as_str()] {
            let shown = program(damaged);
            assert!(!shown.contains("ERROR") || shown.contains("PT0"), "{shown}");
        }
    }
}

/// One damaged declaration must not spoil the ones after it.
#[test]
fn damage_stays_in_one_item() {
    let src = include_str!("../../../../../examples/refund.plat");
    let last = "test \"gateway outage is reported, not thrown\" {";
    let intact = program(src);
    let tail = intact.lines().last().expect("a last item").to_string();
    let body_end = src.find(last).expect("the last test");
    let file = source(src);
    for t in crate::lexer::lex(FileId(0), &file).tokens {
        let (start, end) = (t.span.start as usize, t.span.end as usize);
        // A removed quote can legitimately change everything on its line only,
        // and a removed `}` cannot reach past the next first-column keyword.
        if end >= body_end {
            break;
        }
        let damaged = format!("{}{}", &src[..start], &src[end..]);
        let shown = program(&damaged);
        assert!(
            shown.contains(&tail),
            "removing {:?} at {start}:\n{shown}",
            &src[start..end]
        );
    }
}

#[test]
fn any_token_sequence_is_handled() {
    let pieces = [
        "fn ", "f", "(", ")", "{", "}", "type ", "T ", "= ", "| ", "-> ", "pub ", "impl ", "for ",
        "cap ", "#[", "]", "\n", "needs ", "/// d\n",
    ];
    let mut frontier = vec![String::new()];
    for _ in 0..4 {
        frontier = frontier
            .iter()
            .flat_map(|s| pieces.iter().map(move |p| format!("{s}{p}")))
            .collect();
        for src in &frontier {
            let shown = program(src);
            assert!(
                !shown.contains("ERROR") || shown.contains("PT0"),
                "{src:?}: {shown}"
            );
        }
    }
}

/// Docs and attributes on members (D-33).
#[test]
fn member_docs_and_attributes() {
    insta::assert_snapshot!(cases(&[
        "trait T {
  /// about a
  fn a(self)

  /// about b
  /// more
  fn b(self) { }
  /// about c
  fn c(self)
}",
        "cap C {
  /// about a
  fn a() -> Int
  /// about b
  fn b() -> Int
}",
        "impl T {
  /// about a
  #[runtime_check]
  /// more
  pub fn a(self) { }
  #[x] fn b() { } /// note
  fn c() { }
}",
        "trait T {
  fn a(self) /// note
  /// about b
  fn b(self)
}",
        "trait T {
  /// about a
  fn a(self)
    -> Int
    /// note
    requires x
  /// about b
  fn b(self)
}",
        "impl T {
  /// about a
  fn a(self)
  /// about b
  fn b(self) { }
}",
        "impl T {
  fn 1() { }
  /// about b
  fn b(self) { }
}",
        "impl T {
  fn a() { }
  /// dangling
}",
        "impl T {
  fn a() { }
  #[dangling]
}
fn ok() {}",
        "trait T {
  pub fn a(self)
  fn b(self)
}",
    ]));
}
