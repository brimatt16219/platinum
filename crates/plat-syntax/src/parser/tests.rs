//! Parser tests.
//!
//! `show` renders the tree compactly, one item per line, followed by the
//! diagnostics as `code line:col message`.

mod blocks;
mod exprs;
mod shapes;

use plat_diag::{FileId, SourceFile};

use super::{MAX_DEPTH, PResult, Parser, parse};
use crate::ast::{Ident, ItemKind};
use crate::lexer::lex;
use crate::token::TokenKind;

fn source(src: &str) -> SourceFile {
    SourceFile::new("test.plat", src).expect("small test input")
}

fn names(idents: &[Ident], separator: &str) -> String {
    let names: Vec<&str> = idents.iter().map(|i| i.name.as_str()).collect();
    names.join(separator)
}

fn show(src: &str) -> String {
    let file = source(src);
    let parsed = parse(FileId(0), &file);
    let mut out = String::new();
    for item in &parsed.program.items {
        let text = &src[item.span.start as usize..item.span.end as usize];
        match &item.kind {
            ItemKind::Import(i) => {
                out.push_str(&format!("import {}", names(&i.path, ".")));
                if let Some(alias) = &i.alias {
                    out.push_str(&format!(" as {}", alias.name));
                }
                out.push_str(&format!(" {{{}}}", names(&i.names, ", ")));
            }
            _ => out.push_str(&format!("error {text:?}")),
        }
        out.push('\n');
    }
    for d in &parsed.diagnostics {
        let at = file.line_col(d.primary.span.start);
        out.push_str(&format!(
            "{} {}:{} {}\n",
            d.code, at.line, at.col, d.message
        ));
    }
    out
}

#[test]
fn imports() {
    insta::assert_snapshot!(show(
        "import std\nimport std.list as l { map, filter, Set }\nimport std.test; import std.result\nimport a {\n  b,\n  c,\n}\nimport d {\n  e\n}\nimport f {}"
    ));
}

#[test]
fn import_errors() {
    insta::assert_snapshot!(show(
        "import\nimport std.\nimport Std\nimport a as\nimport a as B\nimport a b\nimport ok"
    ));
}

/// Several mistakes in one list are all reported, and the good names are kept.
#[test]
fn list_recovery() {
    insta::assert_snapshot!(show("import a { b, 1, c, 2 d, e f, (x, y), g }\nimport ok"));
}

/// The next declaration ends an unclosed list, so it is still parsed.
#[test]
fn unclosed_list_stops_at_the_next_item() {
    insta::assert_snapshot!(show(
        "import a { b, c\nimport d\nimport e { f,\n\nimport g {"
    ));
}

/// Newlines cannot be trusted after an unclosed `(`; the first column can.
#[test]
fn recovery_does_not_depend_on_newlines() {
    insta::assert_snapshot!(show("import a (\nimport b\nimport c ([{\nimport d"));
}

#[test]
fn top_level_junk() {
    insta::assert_snapshot!(show(
        "puts(1)\nimport a\n}\nimport b\n) ] }\nlet x = 1\nimport c"
    ));
}

/// The lexer reported `$`, so the parser adds nothing about it.
#[test]
fn lexer_errors_are_not_repeated() {
    insta::assert_snapshot!(show("$\nimport $\nimport a { b, $, c }\nimport ok"));
}

/// Every lexer and parser error in one file, in source order.
#[test]
fn many_errors_in_one_file() {
    insta::assert_snapshot!(show(
        "import std.\nimport a { 1 }\nimport \"oops\nx\nimport fine"
    ));
}

#[test]
fn nesting_limit_is_a_diagnostic() {
    fn deeper(p: &mut Parser<'_>, levels: u32) -> PResult<()> {
        if levels == 0 {
            return Ok(());
        }
        p.nested(|p| deeper(p, levels - 1))
    }
    let file = source("x");
    let mut p = Parser::new(FileId(0), file.text(), &lex(FileId(0), &file));

    assert!(deeper(&mut p, MAX_DEPTH).is_ok());
    assert!(p.diagnostics.is_empty());
    assert_eq!(p.depth, 0, "depth is restored");

    assert!(deeper(&mut p, MAX_DEPTH + 1).is_err());
    let codes: Vec<String> = p.diagnostics.iter().map(|d| d.code.to_string()).collect();
    assert_eq!(codes, ["PT0103"]);
    assert_eq!(p.depth, 0, "depth is restored after an error too");
}

/// Parsing always finishes, never panics, and produces ordered spans that fit
/// the source. An import that fails must have been reported.
#[test]
fn any_token_sequence_is_handled() {
    let pieces = [
        "import ", "a ", ".", "as ", "{", "}", "(", ")", ",", "X ", "1 ", "\n", "fn ", "$", "\"",
    ];
    let mut inputs = vec![String::new()];
    let mut frontier = inputs.clone();
    for _ in 0..4 {
        frontier = frontier
            .iter()
            .flat_map(|s| pieces.iter().map(move |p| format!("{s}{p}")))
            .collect();
        inputs.extend(frontier.iter().cloned());
    }

    for src in &inputs {
        let file = source(src);
        let parsed = parse(FileId(0), &file);
        let mut end = 0;
        for item in &parsed.program.items {
            let span = item.span;
            assert!(span.start >= end && span.end <= file.len(), "{src:?}");
            assert!(file.slice(span).is_some(), "{src:?}");
            end = span.end;
        }
        let skipped = |text: &str| text.starts_with("fn");
        let silent_error = parsed.program.items.iter().any(|item| {
            let text = file.slice(item.span).unwrap_or("");
            item.kind == ItemKind::Error && !skipped(text)
        });
        assert!(
            !silent_error || parsed.diagnostics.has_errors(),
            "an error node without a diagnostic: {src:?}"
        );
        for d in &parsed.diagnostics {
            assert!(file.slice(d.primary.span).is_some(), "{src:?}");
        }
    }
}

/// Each example in `plat explain` must produce the code it explains.
#[test]
fn explained_examples_are_accurate() {
    for (code, src) in [
        ("PT0100", "import std.list map\n"),
        (
            "PT0101",
            "import std.list { map, filter\nimport std.string\n",
        ),
        ("PT0102", "import std.list\n}\n"),
        ("PT0104", "puts(\"hello\")\n"),
    ] {
        let parsed = parse(FileId(0), &source(src));
        let codes: Vec<String> = parsed
            .diagnostics
            .iter()
            .map(|d| d.code.to_string())
            .collect();
        assert_eq!(codes, [code], "{src:?}");
    }
}

/// A declaration's span covers its text and nothing after it.
#[test]
fn item_spans_exclude_the_newline() {
    let file = source("import a { b }\n\nimport c\n");
    let items = parse(FileId(0), &file).program.items;
    let texts: Vec<_> = items.iter().map(|i| file.slice(i.span)).collect();
    assert_eq!(texts, [Some("import a { b }"), Some("import c")]);
}

/// The last token is `Eof`, and the cursor never moves past it.
#[test]
fn bump_stops_at_eof() {
    let file = source("a");
    let mut p = Parser::new(FileId(0), file.text(), &lex(FileId(0), &file));
    for _ in 0..5 {
        p.bump();
    }
    assert_eq!(p.peek_kind(), TokenKind::Eof);
}
