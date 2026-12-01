//! # The formatter: `plat fmt`
//!
//! Parses a file and prints the tree back in one style. The rules are
//! DECISIONS D-34. The main one: a construct stays on one line if its author
//! wrote it on one line and it fits. Otherwise every element gets its own line.
//! So the author may choose to split something, but not how it looks then.
//!
//! ## How it works
//!
//! ```text
//! source -> tree -> Doc (text with possible breaks) -> text
//! ```
//!
//! This module does the middle step, with one method per kind of node. The
//! layout engine in `doc.rs` then decides which breaks to use.
//!
//! Literals and interpolated strings are copied from the source, because their
//! spelling matters (`0xFF`, `1_000`, a triple-quoted string).
//!
//! ## Comments
//!
//! The tree has no comments, so the lexer lists them separately and this module
//! puts them back by position (DECISIONS D-26). Certain nodes are *anchors*:
//! declarations, statements, match arms, list elements, and clauses.
//!
//! - A comment before an anchor goes on its own line above it.
//! - A comment after an anchor on the same line stays at the end of that line.
//! - Any other comment, such as one in the middle of an expression, goes above
//!   the anchor that contains it.
//!
//! ## Safety
//!
//! A formatter that changes what a program means is worse than none. So the
//! result is parsed again and compared with the original tree, and the comments
//! are compared too. If anything differs, the file is left alone and the
//! problem is reported as a compiler bug.

use plat_diag::{DiagnosticBag, FileId, SourceFile, Span};

use crate::ast::*;
use crate::doc::{Doc, render};
use crate::dump::dump;
use crate::lexer::lex;
use crate::parser::parse;
use crate::token::{Keyword, Token, TokenKind};

#[derive(Debug)]
pub enum FormatError {
    /// The file does not parse, so there is nothing to format.
    Syntax(DiagnosticBag),
    /// The formatter is wrong. The file was not changed.
    Internal(String),
}

/// Formats one file. Needs as much stack as `parse`.
pub fn format(file: FileId, source: &SourceFile) -> Result<String, FormatError> {
    let parsed = parse(file, source);
    if parsed.diagnostics.has_errors() {
        return Err(FormatError::Syntax(parsed.diagnostics));
    }
    // The output always uses `\n`, so work on text that does too.
    let text = source.text().replace("\r\n", "\n");
    let internal = |what: &str| FormatError::Internal(what.to_string());
    let source =
        SourceFile::new(source.name(), text).map_err(|_| internal("the file is too large"))?;
    let parsed = parse(file, &source);

    let mut formatter = Formatter::new(file, &source);
    let doc = formatter.program(&parsed.program);
    let out = render(&doc);

    let result =
        SourceFile::new(source.name(), out).map_err(|_| internal("the result is too large"))?;
    let again = parse(file, &result);
    if again.diagnostics.has_errors() {
        return Err(internal("the result does not parse"));
    }
    if dump(&parsed.program) != dump(&again.program) {
        return Err(internal("the result means something else"));
    }
    if comment_texts(file, &source) != comment_texts(file, &result) {
        return Err(internal("a comment was lost or changed"));
    }
    Ok(result.text().to_string())
}

/// All comments, sorted, since some may move.
fn comment_texts(file: FileId, source: &SourceFile) -> Vec<String> {
    let comments = lex(file, source).comments;
    let texts = comments.iter().filter_map(|span| source.slice(*span));
    let mut texts: Vec<String> = texts.map(|t| t.trim_end().to_string()).collect();
    texts.sort();
    texts
}

struct Comment {
    span: Span,
    /// Already printed, or copied along with the text around it.
    used: bool,
}

struct Formatter<'src> {
    src: &'src str,
    tokens: Vec<Token>,
    comments: Vec<Comment>,
}

/// Lines of a body, with the author's blank lines (at most one in a row).
struct Lines {
    docs: Vec<Doc>,
    /// Where the last line's code or comment ended in the source.
    last_end: Option<u32>,
}

/// One element of a list, with its position in the source.
struct Element<'a, T> {
    start: u32,
    end: u32,
    value: &'a T,
}

fn join(parts: Vec<Doc>, separator: &str) -> Doc {
    let mut docs = Vec::new();
    for (i, part) in parts.into_iter().enumerate() {
        if i > 0 {
            docs.push(Doc::text(separator));
        }
        docs.push(part);
    }
    Doc::Concat(docs)
}

fn names(idents: &[Ident], separator: &str) -> String {
    let names: Vec<&str> = idents.iter().map(|i| i.name.as_str()).collect();
    names.join(separator)
}

/// Can the clauses stay on the header's line? Only a single `needs` may.
fn has_simple_clauses(decl: &FnDecl) -> bool {
    let needs = |c: &Clause| matches!(c.kind, ClauseKind::Needs(_));
    decl.clauses.len() <= 1 && decl.clauses.iter().all(needs)
}

/// Operators that are laid out as one chain.
fn same_level(a: BinaryOp, b: BinaryOp) -> bool {
    use BinaryOp::*;
    let level = |op| match op {
        Implies => 1,
        Or => 2,
        And => 3,
        Eq | NotEq | Lt | LtEq | Gt | GtEq => 4,
        Range | RangeInclusive => 5,
        Pipe => 6,
        Add | Sub => 7,
        Mul | Div | Rem => 8,
    };
    level(a) == level(b)
}

impl<'src> Formatter<'src> {
    fn new(file: FileId, source: &'src SourceFile) -> Formatter<'src> {
        let lexed = lex(file, source);
        let comments = lexed.comments.into_iter();
        Formatter {
            src: source.text(),
            tokens: lexed.tokens,
            comments: comments.map(|span| Comment { span, used: false }).collect(),
        }
    }

    // --- Looking at the source -------------------------------------------

    fn slice(&self, start: u32, end: u32) -> &'src str {
        self.src.get(start as usize..end as usize).unwrap_or("")
    }

    fn text(&self, span: Span) -> &'src str {
        self.slice(span.start, span.end)
    }

    fn has_newline(&self, start: u32, end: u32) -> bool {
        self.slice(start, end).contains('\n')
    }

    /// Did the author leave a blank line between two places?
    fn blank_between(&self, start: u32, end: u32) -> bool {
        self.slice(start, end).matches('\n').count() > 1
    }

    /// Is this position the first thing on its line?
    fn newline_before(&self, pos: u32) -> bool {
        let before = self.slice(0, pos);
        let blank = &before[before.trim_end().len()..];
        blank.contains('\n')
    }

    fn has_comments(&self, start: u32, end: u32) -> bool {
        let mut comments = self.comments.iter();
        comments.any(|c| start <= c.span.start && c.span.start < end)
    }

    /// The tokens from a position on.
    fn tokens_from(&self, pos: u32) -> &[Token] {
        let first = self.tokens.partition_point(|t| t.span.start < pos);
        &self.tokens[first..]
    }

    /// The next closing delimiter. After the last element of a list, that is
    /// the list's own.
    fn closer_after(&self, pos: u32) -> u32 {
        use TokenKind::*;
        let mut tokens = self.tokens_from(pos).iter();
        let closer = tokens.find(|t| matches!(t.kind, RParen | RBracket | RBrace | Bar | Eof));
        closer.map_or(pos, |t| t.span.start)
    }

    /// The first plain string token in a range, as written.
    fn string_in(&self, start: u32, end: u32) -> &'src str {
        let found = self.tokens_from(start).iter().find(|t| {
            t.span.start < end && matches!(t.kind, TokenKind::Str { .. } | TokenKind::RawStr)
        });
        found.map_or("", |t| self.text(t.span))
    }

    // --- Comments ------------------------------------------------------

    /// Marks comments in text that is copied as it is.
    fn skip_comments(&mut self, span: Span) {
        for c in &mut self.comments {
            c.used |= span.contains(c.span.start);
        }
    }

    /// Takes the unused comments that start in a range.
    fn take(&mut self, start: u32, end: u32) -> Vec<Span> {
        let mut taken = Vec::new();
        for c in &mut self.comments {
            if !c.used && start <= c.span.start && c.span.start < end {
                c.used = true;
                taken.push(c.span);
            }
        }
        taken
    }

    /// Takes the comments that follow on the same line. Only separators may
    /// come in between. Also returns where the last one ends.
    fn take_trailing(&mut self, end: u32) -> (Doc, u32) {
        let mut docs = Vec::new();
        let mut end = end;
        for i in 0..self.comments.len() {
            let span = self.comments[i].span;
            if self.comments[i].used || span.start < end {
                continue;
            }
            let between = self.slice(end, span.start);
            if !between.chars().all(|c| matches!(c, ' ' | '\t' | ',' | ';')) {
                break;
            }
            self.comments[i].used = true;
            docs.push(Doc::Suffix(format!(" {}", self.text(span).trim_end())));
            end = span.end;
        }
        (Doc::Concat(docs), end)
    }

    fn comment(&self, span: Span) -> Doc {
        Doc::Verbatim(self.text(span).trim_end().to_string())
    }

    /// Comments on lines of their own, above what follows.
    fn comments_above(&self, spans: Vec<Span>) -> Doc {
        let mut docs = Vec::new();
        for span in spans {
            docs.extend([self.comment(span), Doc::HardLine]);
        }
        Doc::Concat(docs)
    }

    // --- Lines -----------------------------------------------------------

    fn start_line(&self, lines: &mut Lines, start: u32) {
        let Some(last) = lines.last_end else { return };
        lines.docs.push(Doc::HardLine);
        if self.blank_between(last, start) {
            lines.docs.push(Doc::HardLine);
        }
    }

    /// Adds comments on their own lines.
    fn comment_lines(&self, lines: &mut Lines, spans: Vec<Span>) {
        for span in spans {
            self.start_line(lines, span.start);
            lines.docs.push(self.comment(span));
            lines.last_end = Some(span.end);
        }
    }

    /// Adds an anchor, with the comments around and inside it. Those above it
    /// are taken from `from` on.
    fn anchor(
        &mut self,
        lines: &mut Lines,
        from: u32,
        (start, end): (u32, u32),
        build: impl FnOnce(&mut Self) -> Doc,
    ) {
        let before = self.take(from, start);
        self.comment_lines(lines, before);
        let doc = build(self);
        let inside = self.take(start, end);
        let (trailing, trailing_end) = self.take_trailing(end);
        self.start_line(lines, start);
        let inside = self.comments_above(inside);
        lines.docs.push(Doc::Concat(vec![inside, doc, trailing]));
        lines.last_end = Some(trailing_end);
    }

    // --- Declarations ------------------------------------------------------

    fn program(&mut self, program: &Program) -> Doc {
        let mut lines = Lines {
            docs: Vec::new(),
            last_end: None,
        };
        for item in &program.items {
            // The docs are printed as part of the item.
            for doc in &item.docs {
                self.skip_comments(*doc);
            }
            let range = (item.span.start, item.span.end);
            self.anchor(&mut lines, 0, range, |f| f.item(item));
        }
        let rest = self.take(0, u32::MAX);
        self.comment_lines(&mut lines, rest);
        Doc::Concat(lines.docs)
    }

    fn item(&mut self, item: &Item) -> Doc {
        let mut docs = vec![self.docs_and_attributes(&item.docs, &item.attributes)];
        if item.is_pub {
            docs.push(Doc::text("pub "));
        }
        docs.push(match &item.kind {
            ItemKind::Import(i) => self.import(i),
            ItemKind::Fn(decl) => self.function(decl),
            ItemKind::Type(decl) => self.type_decl(decl),
            ItemKind::Trait(t) => {
                let generics = self.generics(&t.generics, t.name.span.end);
                let head = vec![Doc::text(format!("trait {}", t.name.name)), generics];
                self.members(head, &t.methods, item.span)
            }
            ItemKind::Cap(c) => {
                let head = vec![Doc::text(format!("cap {}", c.name.name))];
                self.members(head, &c.operations, item.span)
            }
            ItemKind::Impl(i) => self.implementation(i, item.span),
            ItemKind::Const(c) => {
                let (ty, value) = (self.ty(&c.ty), self.expr(&c.value));
                let name = Doc::text(format!("const {}: ", c.name.name));
                Doc::Concat(vec![name, ty, Doc::text(" = "), value])
            }
            ItemKind::Test(t) => {
                let name = self.string_in(item.span.start, t.body.span.start);
                let body = self.block(&t.body);
                Doc::Concat(vec![Doc::text(format!("test {name} ")), body])
            }
            ItemKind::Error => Doc::Nil,
        });
        Doc::Concat(docs)
    }

    /// Each on its own line, in their original order.
    fn docs_and_attributes(&mut self, docs: &[Span], attributes: &[Attribute]) -> Doc {
        let mut lines: Vec<(u32, Doc)> = Vec::new();
        for doc in docs {
            self.skip_comments(*doc);
            lines.push((doc.start, self.comment(*doc)));
        }
        for a in attributes {
            let mut text = vec![Doc::text(format!("#[{}", a.name.name))];
            if !a.args.is_empty() {
                let elements = a.args.iter().map(|arg| {
                    let span = match arg {
                        AttrArg::Name(n) => n.span,
                        AttrArg::Literal(_, span) => *span,
                    };
                    (span.start, span.end, arg)
                });
                let elements = elements.collect();
                let open_at = a.name.span.end;
                text.push(self.list("(", ")", open_at, elements, |f, arg| match arg {
                    AttrArg::Name(n) => Doc::text(n.name.as_str()),
                    AttrArg::Literal(_, span) => f.verbatim(*span),
                }));
            }
            text.push(Doc::text("]"));
            lines.push((a.span.start, Doc::Concat(text)));
        }
        lines.sort_by_key(|(start, _)| *start);
        let mut out = Vec::new();
        for (_, doc) in lines {
            out.extend([doc, Doc::HardLine]);
        }
        Doc::Concat(out)
    }

    fn import(&mut self, import: &Import) -> Doc {
        let mut docs = vec![Doc::text(format!("import {}", names(&import.path, ".")))];
        let mut end = import.path.last().map_or(0, |p| p.span.end);
        if let Some(alias) = &import.alias {
            docs.push(Doc::text(format!(" as {}", alias.name)));
            end = alias.span.end;
        }
        if !import.names.is_empty() {
            docs.push(Doc::text(" "));
            let elements = import.names.iter().map(|n| (n.span.start, n.span.end, n));
            let name = |_: &mut Self, n: &Ident| Doc::text(n.name.as_str());
            docs.push(self.list("{", "}", end, elements.collect(), name));
        }
        Doc::Concat(docs)
    }

    /// A function header and body. See D-34 for when the header is split.
    fn function(&mut self, decl: &FnDecl) -> Doc {
        let body_start = decl.body.as_ref().map(|b| b.span.start);
        let mut head = vec![
            Doc::text(format!("fn {}", decl.name.name)),
            self.generics(&decl.generics, decl.name.span.end),
        ];
        let open_at = match decl.generics.last() {
            Some(g) => self.closer_after(g.bounds.last().unwrap_or(&g.name).span.end),
            None => decl.name.span.end,
        };
        let last_param = decl.params.last().map_or(open_at, |p| match p {
            Param::SelfParam(span) => span.end,
            Param::Named { ty, .. } => ty.span.end,
        });
        let params_end = self.closer_after(last_param);
        let params = decl.params.iter().map(|p| match p {
            Param::SelfParam(span) => (span.start, span.end, p),
            Param::Named { name, ty } => (name.span.start, ty.span.end, p),
        });
        head.push(
            self.list("(", ")", open_at, params.collect(), |f, p| match p {
                Param::SelfParam(_) => Doc::text("self"),
                Param::Named { name, ty } => {
                    let ty = f.ty(ty);
                    Doc::Concat(vec![Doc::text(format!("{}: ", name.name)), ty])
                }
            }),
        );

        // `-> Type` may go on its own line.
        let mut split_before_arrow = false;
        if let Some(ret) = &decl.ret {
            let before = self.slice(0, ret.span.start).trim_end();
            let arrow = before.trim_end_matches("->").len() as u32;
            split_before_arrow = self.newline_before(arrow);
            let ty = self.ty(ret);
            let arrow = Doc::Concat(vec![Doc::Line, Doc::text("-> "), ty]);
            head.push(Doc::indent(arrow));
        }
        let signature = Doc::group(split_before_arrow, Doc::Concat(head));

        let mut starts = decl.clauses.iter().map(|c| c.span.start).chain(body_start);
        let split = split_before_arrow
            || !has_simple_clauses(decl)
            || starts.any(|start| self.newline_before(start))
            || decl
                .clauses
                .iter()
                .any(|c| self.has_comments(params_end, c.span.start));

        let mut clauses = Vec::new();
        for clause in &decl.clauses {
            let before = self.take(params_end, clause.span.start);
            clauses.push(Doc::Line);
            clauses.push(self.comments_above(before));
            clauses.push(match &clause.kind {
                ClauseKind::Needs(caps) => Doc::text(format!("needs {}", names(caps, ", "))),
                ClauseKind::Requires(e) => Doc::Concat(vec![Doc::text("requires "), self.expr(e)]),
                ClauseKind::Ensures(e) => Doc::Concat(vec![Doc::text("ensures "), self.expr(e)]),
            });
            clauses.push(self.take_trailing(clause.span.end).0);
        }
        let mut header = vec![signature, Doc::indent(Doc::Concat(clauses))];
        if decl.body.is_some() {
            header.push(Doc::Line);
        }
        let header = Doc::group(split, Doc::Concat(header));
        match &decl.body {
            Some(body) => {
                let body = self.block(body);
                Doc::Concat(vec![header, body])
            }
            None => header,
        }
    }

    fn generics(&mut self, generics: &[Generic], open_at: u32) -> Doc {
        if generics.is_empty() {
            return Doc::Nil;
        }
        let elements = generics.iter().map(|g| {
            let end = g.bounds.last().unwrap_or(&g.name).span.end;
            (g.name.span.start, end, g)
        });
        let generic = |_: &mut Self, g: &Generic| match g.bounds.as_slice() {
            [] => Doc::text(g.name.name.as_str()),
            bounds => Doc::text(format!("{}: {}", g.name.name, names(bounds, " + "))),
        };
        self.list("[", "]", open_at, elements.collect(), generic)
    }

    fn type_decl(&mut self, decl: &TypeDecl) -> Doc {
        let opaque = if decl.is_opaque { "opaque " } else { "" };
        let mut docs = vec![
            Doc::text(format!("{opaque}type {}", decl.name.name)),
            self.generics(&decl.generics, decl.name.span.end),
        ];
        match &decl.body {
            TypeBody::Record(fields) => {
                docs.push(Doc::text(" = "));
                docs.push(self.record_type(fields, decl.name.span.end));
            }
            TypeBody::Alias(ty) => {
                docs.push(Doc::text(" = "));
                docs.push(self.ty(ty));
            }
            TypeBody::Variants(variants) => {
                docs.push(Doc::text(" ="));
                docs.push(self.variants(variants, decl.name.span.end));
            }
        }
        Doc::Concat(docs)
    }

    /// ` A | B`, or each on its own line after a `|`.
    fn variants(&mut self, variants: &[Variant], start: u32) -> Doc {
        // One variant without fields needs its `|`, or it would be an alias.
        let needs_bar = matches!(variants, [v] if v.fields.is_empty());
        let end = variants.last().map_or(start, |v| v.span.end);
        let mut force = self.has_comments(start, end);
        let mut inner = Vec::new();
        for (i, v) in variants.iter().enumerate() {
            let bar = self
                .slice(0, v.span.start)
                .trim_end()
                .trim_end_matches('|')
                .len() as u32;
            force |= self.newline_before(bar) || self.newline_before(v.span.start);
            let before = self.take(start, v.span.start);
            inner.push(Doc::Line);
            inner.push(self.comments_above(before));
            let bar = Doc::text("| ");
            inner.push(match i {
                0 if !needs_bar => Doc::if_break(bar, Doc::Nil),
                _ => bar,
            });
            inner.push(Doc::text(v.name.name.as_str()));
            if !v.fields.is_empty() {
                inner.push(self.variant_fields(&v.fields, v.name.span.end));
            }
            if i + 1 < variants.len() {
                inner.push(self.take_trailing(v.span.end).0);
            }
        }
        Doc::group(force, Doc::indent(Doc::Concat(inner)))
    }

    fn variant_fields(&mut self, fields: &[VariantField], open_at: u32) -> Doc {
        let elements = fields.iter().map(|v| {
            let start = v.name.as_ref().map_or(v.ty.span.start, |n| n.span.start);
            (start, v.ty.span.end, v)
        });
        let elements = elements.collect();
        self.list("(", ")", open_at, elements, |f, v| {
            let ty = f.ty(&v.ty);
            match &v.name {
                Some(name) => Doc::Concat(vec![Doc::text(format!("{}: ", name.name)), ty]),
                None => ty,
            }
        })
    }

    fn record_type(&mut self, fields: &[FieldDecl], open_at: u32) -> Doc {
        let elements = fields.iter().map(|v| (v.name.span.start, v.ty.span.end, v));
        let elements = elements.collect();
        self.list("{", "}", open_at, elements, |f, v| {
            let ty = f.ty(&v.ty);
            Doc::Concat(vec![Doc::text(format!("{}: ", v.name.name)), ty])
        })
    }

    fn implementation(&mut self, i: &ImplDecl, span: Span) -> Doc {
        let mut head = vec![Doc::text("impl"), self.generics(&i.generics, span.start)];
        head.push(Doc::text(" "));
        if let Some(target) = &i.target {
            head.push(Doc::text(target.name.name.as_str()));
            if !target.args.is_empty() {
                head.push(self.type_args(&target.args, target.name.span.end));
            }
            head.push(Doc::text(" for "));
        }
        head.push(self.ty(&i.for_type));
        self.members(head, &i.methods, span)
    }

    /// The body of a `trait`, `impl`, or `cap`.
    fn members(&mut self, mut head: Vec<Doc>, methods: &[Method], span: Span) -> Doc {
        let first = methods.first().map_or(span.end, |m| m.decl.span.start);
        let end = span.end.saturating_sub(1);
        // The `{`: the last one before the first member, or the only one.
        let mut open = self
            .tokens
            .iter()
            .rev()
            .filter(|t| t.kind == TokenKind::LBrace);
        let open = open.find(|t| t.span.start < first && t.span.start >= span.start);
        let open = open.map_or(span.start, |t| t.span.start);
        head.push(Doc::text(" "));
        if methods.is_empty() && !self.has_comments(open, end) {
            head.push(Doc::text("{}"));
            return Doc::Concat(head);
        }
        let mut lines = Lines {
            docs: Vec::new(),
            last_end: None,
        };
        for m in methods {
            let docs = m.docs.iter().map(|d| d.start);
            let attributes = m.attributes.iter().map(|a| a.span.start);
            let start = docs.chain(attributes).min().unwrap_or(m.decl.span.start);
            for doc in &m.docs {
                self.skip_comments(*doc);
            }
            self.anchor(&mut lines, open, (start, m.decl.span.end), |f| {
                let mut docs = vec![f.docs_and_attributes(&m.docs, &m.attributes)];
                if m.is_pub {
                    docs.push(Doc::text("pub "));
                }
                docs.push(f.function(&m.decl));
                Doc::Concat(docs)
            });
        }
        let rest = self.take(open, end);
        self.comment_lines(&mut lines, rest);

        let spans_lines = |m: &Method| {
            !m.docs.is_empty() || !m.attributes.is_empty() || !has_simple_clauses(&m.decl)
        };
        let force = methods.len() > 1
            || methods.iter().any(spans_lines)
            || self.has_newline(open, span.end)
            || self.has_comments(open, end);
        let inner = Doc::Concat(vec![Doc::Line, Doc::Concat(lines.docs)]);
        let body = vec![
            Doc::text("{"),
            Doc::indent(inner),
            Doc::Line,
            Doc::text("}"),
        ];
        head.push(Doc::group(force, Doc::Concat(body)));
        Doc::Concat(head)
    }

    // --- Lists -----------------------------------------------------------

    /// `open a, b close`, or one element per line with a comma after each.
    /// Braces have spaces inside when on one line.
    fn list<T>(
        &mut self,
        open: &str,
        close: &str,
        open_at: u32,
        elements: Vec<(u32, u32, &T)>,
        mut build: impl FnMut(&mut Self, &T) -> Doc,
    ) -> Doc {
        if elements.is_empty() {
            return Doc::text(format!("{open}{close}"));
        }
        let elements: Vec<Element<'_, T>> = elements
            .into_iter()
            .map(|(start, end, value)| Element { start, end, value })
            .collect();
        let last_end = elements.last().map_or(open_at, |e| e.end);
        let closer = self.closer_after(last_end);
        let force = self.has_comments_between(open_at, closer, &elements)
            || elements.iter().any(|e| self.newline_before(e.start));

        let edge = if open == "{" {
            Doc::Line
        } else {
            Doc::SoftLine
        };
        let mut inner = vec![edge.clone()];
        let count = elements.len();
        for (i, e) in elements.into_iter().enumerate() {
            if i > 0 {
                inner.push(Doc::Line);
            }
            let before = self.take(open_at, e.start);
            let doc = build(self, e.value);
            let inside = self.take(e.start, e.end);
            inner.push(self.comments_above(before));
            inner.push(self.comments_above(inside));
            inner.push(doc);
            inner.push(if i + 1 < count {
                Doc::text(",")
            } else {
                Doc::if_break(Doc::text(","), Doc::Nil)
            });
            inner.push(self.take_trailing(e.end).0);
        }
        for span in self.take(last_end, closer) {
            inner.extend([Doc::HardLine, self.comment(span)]);
        }
        let parts = vec![
            Doc::text(open),
            Doc::indent(Doc::Concat(inner)),
            edge,
            Doc::text(close),
        ];
        Doc::group(force, Doc::Concat(parts))
    }

    /// Comments that belong to the list itself, or to the middle of an element.
    /// Those inside an element's own braces are its business.
    fn has_comments_between<T>(&self, open: u32, close: u32, list: &[Element<'_, T>]) -> bool {
        let mut comments = self.comments.iter().filter(|c| !c.used);
        comments.any(|c| {
            let at = c.span.start;
            let inside = list.iter().find(|e| e.start <= at && at < e.end);
            let nested = inside.is_some_and(|e| self.in_braces(e.start, at));
            open <= at && at < close && !nested
        })
    }

    /// Is `pos` inside braces that were opened after `start`?
    fn in_braces(&self, start: u32, pos: u32) -> bool {
        let mut depth = 0usize;
        for t in self.tokens_from(start) {
            if t.span.start >= pos {
                break;
            }
            match t.kind {
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        depth > 0
    }

    // --- Types -----------------------------------------------------------

    fn ty(&mut self, ty: &Type) -> Doc {
        match &ty.kind {
            TypeKind::Named { name, args } if args.is_empty() => Doc::text(name.name.as_str()),
            TypeKind::Named { name, args } => {
                let args = self.type_args(args, name.span.end);
                Doc::Concat(vec![Doc::text(name.name.as_str()), args])
            }
            TypeKind::Tag { name, fields } => {
                let fields = self.variant_fields(fields, name.span.end);
                Doc::Concat(vec![Doc::text(name.name.as_str()), fields])
            }
            TypeKind::Unit => Doc::text("()"),
            TypeKind::Tuple(types) => self.types("(", ")", types, ty.span.start),
            TypeKind::Record(fields) => self.record_type(fields, ty.span.start),
            TypeKind::Fn { params, ret, needs } => {
                let params = self.types("(", ")", params, ty.span.start);
                let ret = self.ty(ret);
                let mut docs = vec![Doc::text("fn"), params, Doc::text(" -> "), ret];
                if !needs.is_empty() {
                    docs.push(Doc::text(format!(" needs {}", names(needs, ", "))));
                }
                Doc::Concat(docs)
            }
            TypeKind::Block { params, ret } => {
                let params = self.types("(", ")", params, ty.span.start);
                let ret = self.ty(ret);
                Doc::Concat(vec![Doc::text("block"), params, Doc::text(" -> "), ret])
            }
            TypeKind::Union(types) => {
                let types = types.iter().map(|t| self.ty(t)).collect();
                join(types, " | ")
            }
            TypeKind::Refined { base, predicate } => {
                let (base, predicate) = (self.ty(base), self.expr(predicate));
                Doc::Concat(vec![base, Doc::text(" where "), predicate])
            }
            TypeKind::Error => Doc::Nil,
        }
    }

    fn type_args(&mut self, args: &[Type], open_at: u32) -> Doc {
        self.types("[", "]", args, open_at)
    }

    fn types(&mut self, open: &str, close: &str, types: &[Type], open_at: u32) -> Doc {
        let elements = types.iter().map(|t| (t.span.start, t.span.end, t));
        self.list(open, close, open_at, elements.collect(), Self::ty)
    }

    // --- Blocks and statements ---------------------------------------------

    fn block(&mut self, block: &Block) -> Doc {
        let force = self.is_split(block.span);
        let inner = self.block_in_group(Doc::Nil, block);
        Doc::group(force, inner)
    }

    fn is_split(&self, span: Span) -> bool {
        // Invariants always go on lines of their own.
        let mut tokens = self.tokens_from(span.start).iter();
        let tokens = tokens.by_ref().take_while(|t| t.span.start < span.end);
        let mut kinds = tokens.map(|t| t.kind);
        self.has_newline(span.start, span.end)
            || self.has_comments(span.start, span.end)
            || kinds.any(|k| k == TokenKind::Kw(Keyword::Invariant))
    }

    /// A block whose enclosing group decides whether it is split. `params` are
    /// those of a trailing block.
    fn block_in_group(&mut self, params: Doc, block: &Block) -> Doc {
        let mut entries: Vec<(u32, u32, Option<&Stmt>)> = block
            .stmts
            .iter()
            .map(|s| (s.span.start, s.span.end, Some(s)))
            .collect();
        if let Some(tail) = &block.tail {
            entries.push((tail.span.start, tail.span.end, None));
        }

        let mut lines: Vec<Doc> = Vec::new();
        let mut last_end: Option<u32> = None;
        let count = entries.len();
        for (i, (start, end, stmt)) in entries.iter().copied().enumerate() {
            let above = self.take(block.span.start, start);
            if let Some(last) = last_end {
                let first = above.first().map_or(start, |c| c.start);
                if self.blank_between(last, first) {
                    lines.push(Doc::if_break(Doc::HardLine, Doc::Nil));
                }
                lines.push(Doc::Line);
            }
            for (n, span) in above.iter().enumerate() {
                lines.extend([self.comment(*span), Doc::HardLine]);
                let next = above.get(n + 1).map_or(start, |c| c.start);
                if self.blank_between(span.end, next) {
                    lines.push(Doc::HardLine);
                }
            }
            let doc = match (stmt, &block.tail) {
                (Some(stmt), _) => self.stmt(stmt),
                (None, Some(tail)) => self.expr(tail),
                (None, None) => Doc::Nil,
            };
            let inside = self.take(start, end);
            lines.push(self.comments_above(inside));
            lines.push(doc);
            if let Some(next) = entries.get(i + 1) {
                // A line that starts with `|` would continue this statement,
                // unless it ends in `;`. (`-1` does not, see D-37.)
                let continues = self.slice(next.0, next.1).starts_with('|');
                let keep = if continues { Doc::text(";") } else { Doc::Nil };
                lines.push(Doc::if_break(keep, Doc::text(";")));
            }
            let (trailing, trailing_end) = self.take_trailing(end);
            lines.push(trailing);
            last_end = Some(trailing_end);
        }
        let end = block.span.end.saturating_sub(1);
        for span in self.take(block.span.start, end) {
            if let Some(last) = last_end {
                lines.push(Doc::HardLine);
                if self.blank_between(last, span.start) {
                    lines.push(Doc::HardLine);
                }
            }
            lines.push(self.comment(span));
            last_end = Some(span.end);
        }

        if count == 0 && last_end.is_none() {
            return match params {
                Doc::Nil => Doc::text("{}"),
                params => Doc::Concat(vec![Doc::text("{"), params, Doc::text(" }")]),
            };
        }
        let inner = Doc::Concat(vec![Doc::Line, Doc::Concat(lines)]);
        Doc::Concat(vec![
            Doc::text("{"),
            params,
            Doc::indent(inner),
            Doc::Line,
            Doc::text("}"),
        ])
    }

    fn stmt(&mut self, stmt: &Stmt) -> Doc {
        match &stmt.kind {
            StmtKind::Let { pattern, ty, value } => {
                let head = format!("let {}", self.pattern(pattern));
                self.binding(head, ty.as_ref(), value)
            }
            StmtKind::Var { name, ty, value } => {
                self.binding(format!("var {}", name.name), ty.as_ref(), value)
            }
            StmtKind::Assign { place, op, value } => {
                let mut docs = vec![Doc::text(place.root.name.as_str())];
                for step in &place.path {
                    match step {
                        PlaceStep::Field(name) => docs.push(Doc::text(format!(".{}", name.name))),
                        PlaceStep::Index(index) => {
                            let index = self.expr(index);
                            docs.extend([Doc::text("["), index, Doc::text("]")]);
                        }
                    }
                }
                docs.push(Doc::text(match op {
                    AssignOp::Set => " = ",
                    AssignOp::Add => " += ",
                    AssignOp::Sub => " -= ",
                    AssignOp::Mul => " *= ",
                    AssignOp::Div => " /= ",
                }));
                docs.push(self.expr(value));
                Doc::Concat(docs)
            }
            StmtKind::While {
                cond,
                invariants,
                body,
            } => {
                let head = vec![Doc::text("while "), self.expr(cond)];
                self.loop_with(head, cond.span.end, invariants, body)
            }
            StmtKind::For {
                pattern,
                iter,
                invariants,
                body,
            } => {
                let pattern = self.pattern(pattern);
                let head = vec![Doc::text(format!("for {pattern} in ")), self.expr(iter)];
                self.loop_with(head, iter.span.end, invariants, body)
            }
            StmtKind::Assert { cond, message } => {
                let mut docs = vec![Doc::text("assert "), self.expr(cond)];
                if message.is_some() {
                    let message = self.string_in(cond.span.end, stmt.span.end);
                    docs.push(Doc::text(", "));
                    docs.push(Doc::Verbatim(message.to_string()));
                }
                Doc::Concat(docs)
            }
            StmtKind::Expr(e) => self.expr(e),
            StmtKind::Error => Doc::Nil,
        }
    }

    fn binding(&mut self, head: String, ty: Option<&Type>, value: &Expr) -> Doc {
        let mut docs = vec![Doc::text(head)];
        if let Some(ty) = ty {
            docs.extend([Doc::text(": "), self.ty(ty)]);
        }
        docs.extend([Doc::text(" = "), self.expr(value)]);
        Doc::Concat(docs)
    }

    /// Each invariant goes on its own line, and then so does the `{`.
    fn loop_with(
        &mut self,
        mut head: Vec<Doc>,
        after: u32,
        invariants: &[Expr],
        body: &Block,
    ) -> Doc {
        let mut lines = Vec::new();
        for inv in invariants {
            let before = self.take(after, inv.span.start);
            lines.push(Doc::HardLine);
            lines.push(self.comments_above(before));
            lines.push(Doc::text("invariant "));
            lines.push(self.expr(inv));
            lines.push(self.take_trailing(inv.span.end).0);
        }
        head.push(if invariants.is_empty() {
            Doc::text(" ")
        } else {
            Doc::Concat(vec![Doc::indent(Doc::Concat(lines)), Doc::HardLine])
        });
        head.push(self.block(body));
        Doc::Concat(head)
    }

    // --- Expressions -------------------------------------------------------

    /// Source text copied as it is.
    fn verbatim(&mut self, span: Span) -> Doc {
        self.skip_comments(span);
        Doc::Verbatim(self.text(span).to_string())
    }

    fn expr(&mut self, e: &Expr) -> Doc {
        match &e.kind {
            ExprKind::Literal(Literal::Unit) => Doc::text("()"),
            ExprKind::Literal(_) | ExprKind::Interpolated(_) => self.verbatim(e.span),
            ExprKind::Name(name) | ExprKind::UpperName(name) => Doc::text(name.as_str()),
            ExprKind::SelfValue => Doc::text("self"),
            ExprKind::ResultValue => Doc::text("result"),
            ExprKind::Unary { op, operand } => {
                let operand = self.expr(operand);
                Doc::Concat(vec![Doc::text(op.symbol()), operand])
            }
            ExprKind::Binary { op, .. } => self.binary(*op, e),
            ExprKind::Paren(inner) => {
                let inner = self.expr(inner);
                Doc::Concat(vec![Doc::text("("), inner, Doc::text(")")])
            }
            ExprKind::Try(_)
            | ExprKind::Field { .. }
            | ExprKind::TupleField { .. }
            | ExprKind::Index { .. }
            | ExprKind::Call { .. }
            | ExprKind::MethodCall { .. } => self.chain(e),
            ExprKind::List(items) => self.exprs("[", "]", items, e.span.start),
            ExprKind::Tuple(items) => self.exprs("(", ")", items, e.span.start),
            ExprKind::Record {
                name,
                update,
                fields,
            } => self.record(name, update.as_deref(), fields),
            ExprKind::Lambda(lambda) => self.lambda(lambda, e.span),
            ExprKind::Block(block) => self.block(block),
            ExprKind::If {
                branches,
                otherwise,
            } => self.if_expr(branches, otherwise.as_ref(), e.span),
            ExprKind::Match { scrutinee, arms } => self.match_expr(scrutinee, arms, e.span),
            ExprKind::Return(None) => Doc::text("return"),
            ExprKind::Return(Some(value)) => {
                let value = self.expr(value);
                Doc::Concat(vec![Doc::text("return "), value])
            }
            ExprKind::Break => Doc::text("break"),
            ExprKind::Continue => Doc::text("continue"),
            ExprKind::Handle { cap, handler, body } => {
                let head = Doc::text(format!("handle {} with ", cap.name));
                let (handler, body) = (self.expr(handler), self.block(body));
                Doc::Concat(vec![head, handler, Doc::text(" "), body])
            }
            ExprKind::Scope(block) => {
                let block = self.block(block);
                Doc::Concat(vec![Doc::text("scope "), block])
            }
            ExprKind::Spawn(inner) => {
                let inner = self.expr(inner);
                Doc::Concat(vec![Doc::text("spawn "), inner])
            }
            ExprKind::Error => Doc::Nil,
        }
    }

    fn exprs(&mut self, open: &str, close: &str, items: &[Expr], open_at: u32) -> Doc {
        let elements = items.iter().map(|e| (e.span.start, e.span.end, e));
        self.list(open, close, open_at, elements.collect(), Self::expr)
    }

    /// `a + b - c` is one chain: either on one line, or split before each
    /// operator, where a line break is always allowed.
    fn binary(&mut self, op: BinaryOp, e: &Expr) -> Doc {
        if let ExprKind::Binary {
            op: BinaryOp::Range | BinaryOp::RangeInclusive,
            lhs,
            rhs,
        } = &e.kind
        {
            let (lhs, rhs) = (self.expr(lhs), self.expr(rhs));
            return Doc::Concat(vec![lhs, Doc::text(op.symbol()), rhs]);
        }
        let mut operands: Vec<(BinaryOp, &Expr)> = Vec::new();
        let mut force = false;
        let mut first = e;
        while let ExprKind::Binary { op: next, lhs, rhs } = &first.kind {
            if !same_level(op, *next) {
                break;
            }
            force |= self.has_newline(lhs.span.end, rhs.span.start);
            operands.push((*next, rhs));
            first = lhs;
        }
        let first = self.expr(first);
        let mut rest = Vec::new();
        for (op, operand) in operands.into_iter().rev() {
            let operand = self.expr(operand);
            rest.extend([Doc::Line, Doc::text(format!("{} ", op.symbol())), operand]);
        }
        let doc = Doc::Concat(vec![first, Doc::indent(Doc::Concat(rest))]);
        Doc::group(force, doc)
    }

    /// `base.a(x).b[i]?`. When split, every `.` starts a line.
    fn chain(&mut self, e: &Expr) -> Doc {
        let mut links: Vec<&Expr> = Vec::new();
        let mut base = e;
        loop {
            base = match &base.kind {
                ExprKind::Try(inner) => {
                    links.push(base);
                    inner
                }
                ExprKind::Field { base: inner, .. }
                | ExprKind::TupleField { base: inner, .. }
                | ExprKind::Index { base: inner, .. }
                | ExprKind::Call { callee: inner, .. }
                | ExprKind::MethodCall {
                    receiver: inner, ..
                } => {
                    links.push(base);
                    inner
                }
                _ => break,
            };
        }
        links.reverse();

        // A `?` right after a plain name would become part of the name.
        let mut after_name = match &base.kind {
            ExprKind::Name(name) => absorbs(name),
            _ => false,
        };
        let mut force = false;
        let mut calls = 0;
        let first = self.expr(base);
        let mut rest = Vec::new();
        let mut inner_end = base.span.end;
        for link in links {
            let mut name_end = false;
            match &link.kind {
                ExprKind::Try(_) => rest.push(Doc::text(if after_name { " ?" } else { "?" })),
                ExprKind::Field { name, .. } => {
                    force |= self.has_newline(inner_end, name.span.start);
                    rest.extend([Doc::SoftLine, Doc::text(format!(".{}", name.name))]);
                    name_end = absorbs(&name.name);
                }
                ExprKind::TupleField { index, .. } => {
                    force |= self.has_newline(inner_end, link.span.end);
                    rest.extend([Doc::SoftLine, Doc::text(format!(".{index}"))]);
                }
                ExprKind::Index { index, .. } => {
                    let index = self.expr(index);
                    rest.extend([Doc::text("["), index, Doc::text("]")]);
                }
                ExprKind::Call { args, block, .. } => {
                    rest.push(self.call(args, block.as_deref(), inner_end));
                }
                ExprKind::MethodCall {
                    name, args, block, ..
                } => {
                    calls += 1;
                    force |= self.has_newline(inner_end, name.span.start);
                    rest.extend([Doc::SoftLine, Doc::text(format!(".{}", name.name))]);
                    rest.push(self.call(args, block.as_deref(), name.span.end));
                }
                _ => {}
            }
            after_name = name_end;
            inner_end = link.span.end;
        }
        // A single call is better split inside its parentheses.
        if !force && calls < 2 {
            rest.retain(|d| !matches!(d, Doc::SoftLine));
            rest.insert(0, first);
            return Doc::Concat(rest);
        }
        let doc = Doc::Concat(vec![first, Doc::indent(Doc::Concat(rest))]);
        Doc::group(force, doc)
    }

    fn call(&mut self, args: &[Arg], block: Option<&BlockArg>, open_at: u32) -> Doc {
        let mut docs = Vec::new();
        if !args.is_empty() || block.is_none() {
            let elements = args.iter().map(|a| {
                let start = a.name.as_ref().map_or(a.value.span.start, |n| n.span.start);
                (start, a.value.span.end, a)
            });
            let elements = elements.collect();
            docs.push(self.list("(", ")", open_at, elements, |f, a| {
                let value = f.expr(&a.value);
                match &a.name {
                    Some(name) => Doc::Concat(vec![Doc::text(format!("{}: ", name.name)), value]),
                    None => value,
                }
            }));
        }
        if let Some(block) = block {
            docs.push(Doc::text(" "));
            docs.push(self.block_arg(block));
        }
        Doc::Concat(docs)
    }

    fn block_arg(&mut self, block: &BlockArg) -> Doc {
        let force = self.is_split(block.span);
        let first = match (block.body.stmts.first(), &block.body.tail) {
            (Some(stmt), _) => Some(stmt.span),
            (None, Some(tail)) => Some(tail.span),
            (None, None) => None,
        };
        let params = if !block.params.is_empty() {
            Doc::Concat(vec![Doc::text(" "), self.bar_params(&block.params)])
        } else if first.is_some_and(|span| self.text(span).starts_with('|')) {
            // Otherwise a lambda in the body would look like parameters.
            Doc::text(" ||")
        } else {
            Doc::Nil
        };
        let inner = self.block_in_group(params, &block.body);
        Doc::group(force, inner)
    }

    fn bar_params(&mut self, params: &[LambdaParam]) -> Doc {
        let params = params.iter().map(|p| self.lambda_param(p)).collect();
        Doc::Concat(vec![Doc::text("|"), join(params, ", "), Doc::text("|")])
    }

    fn lambda_param(&mut self, p: &LambdaParam) -> Doc {
        match &p.ty {
            Some(ty) => {
                let ty = self.ty(ty);
                Doc::Concat(vec![Doc::text(format!("{}: ", p.name.name)), ty])
            }
            None => Doc::text(p.name.name.as_str()),
        }
    }

    fn lambda(&mut self, lambda: &Lambda, span: Span) -> Doc {
        if !self.text(span).starts_with("fn") {
            let params = self.bar_params(&lambda.params);
            let body = self.expr(&lambda.body);
            return Doc::Concat(vec![params, Doc::text(" "), body]);
        }
        let elements = lambda.params.iter().map(|p| {
            let end = p.ty.as_ref().map_or(p.name.span.end, |t| t.span.end);
            (p.name.span.start, end, p)
        });
        let params = self.list("(", ")", span.start, elements.collect(), Self::lambda_param);
        let mut docs = vec![Doc::text("fn"), params];
        if let Some(ret) = &lambda.ret {
            docs.extend([Doc::text(" -> "), self.ty(ret)]);
        }
        docs.extend([Doc::text(" "), self.expr(&lambda.body)]);
        Doc::Concat(docs)
    }

    fn record(&mut self, name: &Ident, update: Option<&Expr>, fields: &[FieldInit]) -> Doc {
        enum Part<'a> {
            Update(&'a Expr),
            Field(&'a FieldInit),
        }
        let mut parts = Vec::new();
        if let Some(update) = update {
            parts.push(Part::Update(update));
        }
        parts.extend(fields.iter().map(Part::Field));
        let elements = parts.iter().map(|p| match p {
            Part::Update(e) => {
                let before = self.slice(0, e.span.start).trim_end();
                (before.trim_end_matches("..").len() as u32, e.span.end, p)
            }
            Part::Field(f) => {
                let end = f.value.as_ref().map_or(f.name.span.end, |v| v.span.end);
                (f.name.span.start, end, p)
            }
        });
        let elements = elements.collect();
        let list = self.list("{", "}", name.span.end, elements, |f, p| match p {
            Part::Update(e) => {
                let e = f.expr(e);
                Doc::Concat(vec![Doc::text(".."), e])
            }
            Part::Field(FieldInit { name, value: None }) => Doc::text(name.name.as_str()),
            Part::Field(FieldInit {
                name,
                value: Some(value),
            }) => {
                let value = f.expr(value);
                Doc::Concat(vec![Doc::text(format!("{}: ", name.name)), value])
            }
        });
        Doc::Concat(vec![Doc::text(format!("{} ", name.name)), list])
    }

    /// All branches are split, or none is.
    fn if_expr(&mut self, branches: &[IfBranch], otherwise: Option<&Block>, span: Span) -> Doc {
        let bodies = branches.iter().map(|b| b.body.span);
        let mut bodies = bodies.chain(otherwise.map(|b| b.span));
        let first = branches.first().map_or(span.start, |b| b.body.span.start);
        let force = bodies.any(|s| self.is_split(s)) || self.has_newline(first, span.end);
        let mut docs = Vec::new();
        for (i, branch) in branches.iter().enumerate() {
            docs.push(Doc::text(if i == 0 { "if " } else { " else if " }));
            docs.push(self.expr(&branch.cond));
            docs.push(Doc::text(" "));
            docs.push(self.block_in_group(Doc::Nil, &branch.body));
        }
        if let Some(block) = otherwise {
            docs.push(Doc::text(" else "));
            docs.push(self.block_in_group(Doc::Nil, block));
        }
        Doc::group(force, Doc::Concat(docs))
    }

    fn match_expr(&mut self, scrutinee: &Expr, arms: &[Arm], span: Span) -> Doc {
        let mut docs = vec![Doc::text("match "), self.expr(scrutinee), Doc::text(" ")];
        let start = scrutinee.span.end;
        let end = span.end.saturating_sub(1);
        if arms.is_empty() && !self.has_comments(start, end) {
            docs.push(Doc::text("{}"));
            return Doc::Concat(docs);
        }
        let force = self.has_newline(start, span.end) || self.has_comments(start, end);
        let mut lines = Vec::new();
        for (i, arm) in arms.iter().enumerate() {
            let before = self.take(start, arm.span.start);
            let first = before.first().map_or(arm.span.start, |c| c.start);
            if i > 0 && self.blank_between(arms[i - 1].span.end, first) {
                lines.push(Doc::if_break(Doc::HardLine, Doc::Nil));
            }
            lines.push(Doc::Line);
            let doc = self.arm(arm);
            let inside = self.take(arm.span.start, arm.span.end);
            lines.push(self.comments_above(before));
            lines.push(self.comments_above(inside));
            lines.push(doc);
            lines.push(if i + 1 < arms.len() {
                Doc::text(",")
            } else {
                Doc::if_break(Doc::text(","), Doc::Nil)
            });
            lines.push(self.take_trailing(arm.span.end).0);
        }
        for span in self.take(start, end) {
            lines.extend([Doc::HardLine, self.comment(span)]);
        }
        let body = vec![
            Doc::text("{"),
            Doc::indent(Doc::Concat(lines)),
            Doc::Line,
            Doc::text("}"),
        ];
        docs.push(Doc::group(force, Doc::Concat(body)));
        Doc::Concat(docs)
    }

    fn arm(&mut self, arm: &Arm) -> Doc {
        let mut docs = vec![Doc::text(self.pattern(&arm.pattern))];
        if let Some(guard) = &arm.guard {
            docs.extend([Doc::text(" if "), self.expr(guard)]);
        }
        docs.extend([Doc::text(" => "), self.expr(&arm.body)]);
        Doc::Concat(docs)
    }

    // --- Patterns ----------------------------------------------------------

    /// Patterns are short, so they are never split.
    fn pattern(&self, p: &Pattern) -> String {
        let list = |items: &[Pattern]| {
            let items: Vec<String> = items.iter().map(|p| self.pattern(p)).collect();
            items.join(", ")
        };
        match &p.kind {
            PatternKind::Wildcard => "_".into(),
            PatternKind::Binding(name) => name.name.to_string(),
            PatternKind::Literal(Literal::Unit) => "()".into(),
            // `-1` and `1..2` are several tokens, without spaces between.
            PatternKind::Literal(_) | PatternKind::Range { .. } => {
                let tokens = self.tokens_from(p.span.start).iter();
                let tokens = tokens.take_while(|t| t.span.start < p.span.end);
                tokens.map(|t| self.text(t.span)).collect()
            }
            PatternKind::Constructor { name, args } if args.is_empty() => name.name.to_string(),
            PatternKind::Constructor { name, args } => format!("{}({})", name.name, list(args)),
            PatternKind::Record {
                name,
                fields,
                ignore_rest,
            } => {
                let fields = fields.iter().map(|f| match &f.pattern {
                    Some(p) => format!("{}: {}", f.name.name, self.pattern(p)),
                    None => f.name.name.to_string(),
                });
                let mut fields: Vec<String> = fields.collect();
                if *ignore_rest {
                    fields.push("..".into());
                }
                format!("{} {{ {} }}", name.name, fields.join(", "))
            }
            PatternKind::Tuple(items) => format!("({})", list(items)),
            PatternKind::List { items, rest } => {
                let mut parts: Vec<String> = items.iter().map(|p| self.pattern(p)).collect();
                parts.extend(rest.as_ref().map(|r| format!("..{}", r.name)));
                format!("[{}]", parts.join(", "))
            }
            PatternKind::Or(options) => {
                let options: Vec<String> = options.iter().map(|p| self.pattern(p)).collect();
                options.join(" | ")
            }
            PatternKind::Error => String::new(),
        }
    }
}

/// Would the lexer make a following `?` part of this name?
fn absorbs(name: &str) -> bool {
    !name.ends_with(['?', '!']) && Keyword::lookup(name).is_none()
}

#[cfg(test)]
mod tests;
