//! Types and patterns, rendered as compact trees such as `(or A (Some x))`.

use plat_diag::FileId;

use super::source;
use crate::ast::{Literal, Pattern, PatternKind, Type, TypeKind, VariantField};
use crate::lexer::lex;
use crate::parser::{MAX_DEPTH, PResult, Parser};
use crate::token::TokenKind;

pub(super) fn list<T>(items: &[T], show: impl Fn(&T) -> String) -> String {
    let shown: Vec<String> = items.iter().map(show).collect();
    shown.join(" ")
}

fn show_fields(fields: &[VariantField]) -> String {
    list(fields, |f| match &f.name {
        Some(name) => format!("{}:{}", name.name, show_type(&f.ty)),
        None => show_type(&f.ty),
    })
}

pub(super) fn show_type(ty: &Type) -> String {
    let needs = |caps: &[crate::ast::Ident]| list(caps, |c| c.name.clone());
    match &ty.kind {
        TypeKind::Named { name, args } if args.is_empty() => name.name.clone(),
        TypeKind::Named { name, args } => format!("{}[{}]", name.name, list(args, show_type)),
        TypeKind::Tag { name, fields } => format!("{}({})", name.name, show_fields(fields)),
        TypeKind::Unit => "()".into(),
        TypeKind::Tuple(types) => format!("(tuple {})", list(types, show_type)),
        TypeKind::Record(fields) => {
            let fields = list(fields, |f| format!("{}:{}", f.name.name, show_type(&f.ty)));
            format!("{{{fields}}}")
        }
        TypeKind::Fn {
            params,
            ret,
            needs: caps,
        } => {
            let (params, ret) = (list(params, show_type), show_type(ret));
            format!("(fn [{params}] {ret} needs[{}])", needs(caps))
        }
        TypeKind::Block { params, ret } => {
            format!("(block [{}] {})", list(params, show_type), show_type(ret))
        }
        TypeKind::Union(types) => format!("(or {})", list(types, show_type)),
        TypeKind::Refined { .. } => "refined".into(),
        TypeKind::Error => "ERROR".into(),
    }
}

pub(super) fn show_literal(literal: &Literal) -> String {
    match literal {
        Literal::Int {
            value,
            suffix: None,
        } => value.to_string(),
        Literal::Int {
            value,
            suffix: Some(s),
        } => format!("{value}:{}", s.type_name()),
        Literal::Decimal(d) => format!("{d}d"),
        Literal::Float(f) => format!("{f:?}f"),
        Literal::Str(s) => format!("{s:?}"),
        Literal::Bool(b) => b.to_string(),
        Literal::Unit => "()".into(),
    }
}

pub(super) fn show_pattern(pattern: &Pattern) -> String {
    match &pattern.kind {
        PatternKind::Wildcard => "_".into(),
        PatternKind::Binding(name) => name.name.clone(),
        PatternKind::Literal(l) => show_literal(l),
        PatternKind::Range {
            low,
            high,
            inclusive,
        } => {
            let op = if *inclusive { "..=" } else { ".." };
            format!("({op} {} {})", show_literal(low), show_literal(high))
        }
        PatternKind::Constructor { name, args } if args.is_empty() => name.name.clone(),
        PatternKind::Constructor { name, args } => {
            format!("({} {})", name.name, list(args, show_pattern))
        }
        PatternKind::Record {
            name,
            fields,
            ignore_rest,
        } => {
            let fields = list(fields, |f| match &f.pattern {
                Some(p) => format!("{}:{}", f.name.name, show_pattern(p)),
                None => f.name.name.clone(),
            });
            let rest = if *ignore_rest { " .." } else { "" };
            format!("{}{{{fields}{rest}}}", name.name)
        }
        PatternKind::Tuple(items) => format!("(tuple {})", list(items, show_pattern)),
        PatternKind::List { items, rest } => {
            let rest = rest
                .as_ref()
                .map_or(String::new(), |r| format!(" ..{}", r.name));
            format!("[{}{rest}]", list(items, show_pattern))
        }
        PatternKind::Or(options) => format!("(or {})", list(options, show_pattern)),
        PatternKind::Error => "ERROR".into(),
    }
}

/// Parses `src` with one grammar rule. Shows the tree, any input left over, and
/// the diagnostics.
pub(super) fn run<T>(
    src: &str,
    rule: fn(&mut Parser<'_>) -> PResult<T>,
    show: fn(&T) -> String,
) -> String {
    let file = source(src);
    let lexed = lex(FileId(0), &file);
    let mut p = Parser::new(FileId(0), file.text(), &lexed);
    let mut out = match rule(&mut p) {
        Ok(node) => show(&node),
        Err(_) => "FAILED".into(),
    };
    p.skip_newlines();
    if !p.at(TokenKind::Eof) {
        out.push_str(&format!(
            "   rest: {:?}",
            &src[p.peek().span.start as usize..]
        ));
    }
    for d in lexed.diagnostics.iter().chain(&p.diagnostics) {
        let span = d.primary.span;
        out.push_str(&format!(
            "\n    {} {}..{} {}",
            d.code, span.start, span.end, d.message
        ));
    }
    out
}

/// Runs `f` with the stack the compiler promises itself (DECISIONS D-31).
pub(super) fn with_compiler_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let thread = std::thread::Builder::new().stack_size(16 * 1024 * 1024);
    thread
        .spawn(f)
        .expect("thread starts")
        .join()
        .expect("no panic")
}

fn ty(src: &str) -> String {
    run(src, |p| p.parse_type(), show_type)
}

fn pat(src: &str) -> String {
    run(src, |p| p.parse_pattern(), show_pattern)
}

pub(super) fn table(sources: &[&str], show: fn(&str) -> String) -> String {
    list(sources, |s| format!("{s:<40} {}\n", show(s))).replace("\n ", "\n")
}

#[test]
fn types() {
    insta::assert_snapshot!(table(
        &[
            "Int",
            "List[T]",
            "Map[String, List[Int]]",
            "Result[User, NotFound | Timeout(after: Int)]",
            "A | B | C(Int, Float)",
            "()",
            "(Int, String,)",
            "{ cents: Int, open?: Bool }",
            " fn() -> Int",
            " fn(A, B) -> C needs Net, Clock",
            " fn(A) -> fn(B) -> C",
            "block(Int) -> Result[T, E]",
            "List[\n  Int\n]",
            " fn(Int) -> Int needs Net, b: Int",
        ],
        ty
    ));
}

#[test]
fn type_errors() {
    insta::assert_snapshot!(table(
        &[
            "int",
            "List[",
            "List[]",
            "List[1, Int]",
            "(Int)",
            "(Int, 1)",
            "{}",
            "{ cents }",
            "{ cents: }",
            " fn(Int)",
            " fn(Int) ->",
            "Timeout()",
            "Timeout(after)",
            "A |",
            "List[$]",
        ],
        ty
    ));
}

#[test]
fn patterns() {
    insta::assert_snapshot!(table(
        &[
            "_",
            "x",
            "None",
            "Some(Circle(r))",
            "Money { cents, ccy: USD, .. }",
            "Money { .. }",
            "(a, (b, _))",
            "()",
            "[]",
            "[a, b]",
            "[first, ..rest]",
            "A | B(1 | 2) | _",
            "0xFF",
            "-1",
            "255u8",
            "-1.50",
            "1.5f",
            "true",
            "1..10",
            "-10..=-1",
            r#""a\tb""#,
            r#"r"C:\n""#,
            "\"\"\"\n  a\n    b\n  \"\"\"",
        ],
        pat
    ));
}

#[test]
fn pattern_errors() {
    insta::assert_snapshot!(table(
        &[
            "fn",
            "Some()",
            "(a)",
            "Money { }",
            "Money { .., cents }",
            "[..rest, a]",
            "[..]",
            "-x",
            "-\"a\"",
            "1..",
            "1..x",
            "[a, $, b]",
            "(a, +)",
            r##""a #{x}""##,
            r##"[a, "#{f("#{y}")}", b]"##,
            "0.00000000000000000000000000001",
            "1e999f",
            "[1e999f, 1e-999f]",
        ],
        pat
    ));
}

/// The examples in `plat explain` for codes that patterns produce.
#[test]
fn explained_pattern_examples_are_accurate() {
    for (src, code) in [
        ("0.00000000000000000000000000001", "PT0105"),
        ("1e999f", "PT0105"),
        (r##""user #{id}""##, "PT0106"),
    ] {
        let shown = pat(src);
        assert_eq!(shown.matches("PT0").count(), 1, "{shown}");
        assert!(shown.contains(code), "{shown}");
    }
    assert!(!pat(r##""\#{id}""##).contains("PT0"));
}

/// Far more nesting than the stack could hold is one diagnostic, whether or
/// not the delimiters are closed.
#[test]
fn deep_nesting_is_one_error() {
    with_compiler_stack(check_deep_nesting);
}

fn check_deep_nesting() {
    let deep = 100_000;
    let nest = |open: &str, inner: &str, close: &str, n: usize| {
        format!("{}{inner}{}", open.repeat(n), close.repeat(n))
    };
    for shown in [
        ty(&nest("List[", "Int", "]", deep)),
        ty(&format!(" {}", nest("fn() -> ", "Int", "", deep))),
        pat(&nest("Some(", "x", ")", deep)),
        pat(&nest("[", "x", "]", deep)),
    ] {
        let summary: String = shown.chars().take(200).collect();
        assert_eq!(shown.matches("PT0").count(), 1, "{summary}");
        assert!(shown.contains("PT0103"), "{summary}");
    }
    for unclosed in [ty(&"List[".repeat(deep)), pat(&"Some(".repeat(deep))] {
        assert!(unclosed.contains("PT0103"));
        assert!(
            unclosed.matches("PT0").count() <= 2,
            "one more for the missing closer"
        );
    }
    // One below the limit is fine, so the limit is exact.
    let levels = MAX_DEPTH as usize - 1;
    assert!(!ty(&nest("List[", "Int", "]", levels)).contains("PT0"));
    assert!(ty(&nest("List[", "Int", "]", levels + 1)).contains("PT0103"));
}

/// Any short token sequence finishes without a panic, and a failed rule has
/// always been reported.
#[test]
fn any_token_sequence_is_handled() {
    let pieces = [
        "A", "x ", "(", ")", "[", "]", "{", "}", ",", ":", "|", "..", "1 ", "-", "fn", "->", "$",
        "\"#{", "\n",
    ];
    let mut frontier = vec![String::new()];
    for _ in 0..4 {
        frontier = frontier
            .iter()
            .flat_map(|s| pieces.iter().map(move |p| format!("{s}{p}")))
            .collect();
        for src in &frontier {
            for shown in [ty(src), pat(src)] {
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
}
