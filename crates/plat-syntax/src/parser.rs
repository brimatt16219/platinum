//! # The parser: tokens in, tree out
//!
//! ## Recursive descent
//!
//! The grammar in `spec/02-grammar.md` is a set of rules that refer to each
//! other. **Recursive descent** turns each rule into one function, and each
//! reference to a rule into a call:
//!
//! ```text
//! import_decl = "import" module_path [ "as" LIDENT ] ...
//!
//! fn parse_import(&mut self) {
//!     self.expect(import);  self.parse_module_path();  if self.eat(as) { ... }
//! }
//! ```
//!
//! Reading the code is close to reading the grammar, and the call stack keeps
//! track of where we are in the tree. At each point the parser decides what to
//! do by looking at the next token, usually just one (`peek`).
//!
//! ## Reporting an error versus failing
//!
//! A function that cannot continue returns `Err(Reported)`. `Reported` holds no
//! information. It is a *proof* that the problem is already in the diagnostics:
//! only the error methods below can create one. (rustc uses the same idea,
//! named `ErrorGuaranteed`.) Callers pass it upward with `?` until some caller
//! knows how to recover. So `?` here works as `?` does in Platinum.
//!
//! ## Recovery
//!
//! After an error the parser is at an unexpected token and cannot trust its
//! position. It skips ahead to a token where it is safe to start again
//! (**panic-mode recovery**), then continues. There are two levels:
//!
//! - inside a list, skip to the next `,` or the closing delimiter,
//! - otherwise, skip to the next declaration.
//!
//! Newlines alone cannot mark safe points, because an unclosed `(` hides them.
//! So a declaration keyword in the **first column** always counts as the start
//! of a declaration, however many delimiters seem to be open. Formatted code
//! never has one there otherwise.
//!
//! Two rules keep error output short and the parser safe:
//!
//! - **One error per position.** A second error without any progress since the
//!   first is a consequence of it, so it is dropped.
//! - **Every loop makes progress.** A loop that might consume nothing must skip
//!   a token itself. Otherwise bad input could make the parser run forever.
//!
//! ## What is here so far
//!
//! M1 step 3: the core, `import`, types, and patterns. Other declarations are
//! skipped without a diagnostic until step 6 parses them, so `plat check` does
//! not call the parser yet.

use std::collections::HashSet;

use plat_diag::{Code, Diagnostic, DiagnosticBag, FileId, SourceFile, Span, codes};

use crate::ast::{Ident, Program};
use crate::lexer::{Lexed, lex};
use crate::token::{Keyword, Token, TokenKind};

mod items;
mod literals;
mod patterns;
mod types;

/// The deepest nesting allowed (`PT0103`).
const MAX_DEPTH: u32 = 128;

/// The result of parsing: always a tree, plus every problem found by the lexer
/// and the parser.
#[derive(Debug)]
pub struct Parsed {
    pub program: Program,
    pub diagnostics: DiagnosticBag,
}

/// Lexes and parses one file.
pub fn parse(file: FileId, source: &SourceFile) -> Parsed {
    let lexed = lex(file, source);
    let mut parser = Parser::new(file, source.text(), &lexed);
    let program = parser.parse_program();

    let mut diagnostics = lexed.diagnostics;
    diagnostics.append(&mut parser.diagnostics);
    diagnostics.sort();
    Parsed {
        program,
        diagnostics,
    }
}

/// Proof that a diagnostic has been reported. See the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Reported(());

type PResult<T> = Result<T, Reported>;

struct Parser<'src> {
    file: FileId,
    src: &'src str,
    /// Never empty, and the last token is always `Eof`.
    tokens: Vec<Token>,
    pos: usize,
    diagnostics: DiagnosticBag,
    /// Where the last error was reported, to allow one per position.
    last_error_pos: Option<usize>,
    /// Offsets the lexer already reported. A parser error at the same place is
    /// a consequence of it.
    lexer_errors: HashSet<u32>,
    /// Current nesting depth. See `nested`.
    depth: u32,
}

impl<'src> Parser<'src> {
    fn new(file: FileId, src: &'src str, lexed: &Lexed) -> Parser<'src> {
        let tokens = lexed.tokens.clone();
        debug_assert_eq!(tokens.last().map(|t| t.kind), Some(TokenKind::Eof));
        let lexer_errors = lexed.diagnostics.iter().map(|d| d.primary.span.start);
        Parser {
            file,
            src,
            tokens,
            pos: 0,
            diagnostics: DiagnosticBag::new(),
            last_error_pos: None,
            lexer_errors: lexer_errors.collect(),
            depth: 0,
        }
    }

    // --- The cursor ----------------------------------------------------

    /// The next token. At the end this stays on `Eof`, so peeking is safe.
    fn peek(&self) -> Token {
        self.tokens[self.pos]
    }

    fn peek_kind(&self) -> TokenKind {
        self.peek().kind
    }

    /// The token after the next one.
    fn peek_second_kind(&self) -> TokenKind {
        let next = (self.pos + 1).min(self.tokens.len() - 1);
        self.tokens[next].kind
    }

    fn at(&self, kind: TokenKind) -> bool {
        self.peek_kind() == kind
    }

    /// Consumes and returns the next token. Never moves past `Eof`.
    fn bump(&mut self) -> Token {
        let token = self.peek();
        if token.kind != TokenKind::Eof {
            self.pos += 1;
        }
        token
    }

    /// Consumes the next token if it is `kind`.
    fn eat(&mut self, kind: TokenKind) -> bool {
        let found = self.at(kind);
        if found {
            self.bump();
        }
        found
    }

    fn eat_keyword(&mut self, keyword: Keyword) -> bool {
        self.eat(TokenKind::Kw(keyword))
    }

    fn skip_newlines(&mut self) {
        while self.eat(TokenKind::Newline) {}
    }

    fn previous(&self) -> Option<Token> {
        self.pos.checked_sub(1).map(|i| self.tokens[i])
    }

    /// Where the last consumed token ended: the end of the node being built.
    /// Newlines are not part of any node.
    fn prev_end(&self) -> u32 {
        let mut consumed = self.tokens[..self.pos].iter().rev();
        let last = consumed.find(|t| t.kind != TokenKind::Newline);
        last.map_or(0, |t| t.span.end)
    }

    fn span_since(&self, start: u32) -> Span {
        Span::new(self.file, start, self.prev_end().max(start))
    }

    fn text(&self, span: Span) -> &'src str {
        // The lexer only produces spans that slice cleanly, so the fallback is
        // unreachable. It is here so a lexer bug cannot panic the parser.
        self.src
            .get(span.start as usize..span.end as usize)
            .unwrap_or("")
    }

    fn ident(&self, token: Token) -> Ident {
        Ident::new(self.text(token.span), token.span)
    }

    // --- Errors --------------------------------------------------------

    /// Adds a diagnostic, unless this place already has one: from the parser
    /// at this token, or from the lexer at the same offset.
    fn report(&mut self, diagnostic: Diagnostic) -> Reported {
        let known_to_lexer = self.lexer_errors.contains(&diagnostic.primary.span.start);
        if self.last_error_pos != Some(self.pos) && !known_to_lexer {
            self.diagnostics.push(diagnostic);
        }
        self.last_error_pos = Some(self.pos);
        Reported(())
    }

    /// Reports `message` at the next token.
    fn error_here(&mut self, code: Code, message: String, label: &str) -> Reported {
        let span = self.peek().span;
        self.report(Diagnostic::error(code, message, span).with_primary_label(label))
    }

    /// Does the next token end whatever is being parsed? Then something that
    /// was expected is missing, rather than misspelled.
    fn at_gap(&self) -> bool {
        matches!(self.peek_kind(), TokenKind::Newline | TokenKind::Eof)
            || self.at_item_in_first_column()
    }

    /// Where to point when something was expected: at the wrong token, or, if
    /// it is missing, right after the last token, which is where it belongs.
    fn expected_span(&self) -> Span {
        if self.at_gap() {
            Span::point(self.file, self.prev_end())
        } else {
            self.peek().span
        }
    }

    /// Reports that `what` was needed here.
    fn expected(&mut self, what: &str) -> Reported {
        let found = self.peek_kind().describe();
        let message = format!("expected {what}, found {found}");
        let span = self.expected_span();
        self.report(
            Diagnostic::error(codes::UNEXPECTED_TOKEN, message, span)
                .with_primary_label(format!("expected {what}")),
        )
    }

    /// Consumes a token of the given kind, or reports an error.
    fn expect(&mut self, kind: TokenKind) -> PResult<Token> {
        if self.at(kind) {
            Ok(self.bump())
        } else {
            Err(self.expected(kind.describe()))
        }
    }

    /// Consumes a lowercase name. `what` describes it in the error message.
    fn expect_lower(&mut self, what: &str) -> PResult<Ident> {
        if self.at(TokenKind::LowerIdent) {
            let token = self.bump();
            Ok(self.ident(token))
        } else {
            Err(self.expected(what))
        }
    }

    /// Consumes an uppercase name.
    fn expect_upper(&mut self, what: &str) -> PResult<Ident> {
        if self.at(TokenKind::UpperIdent) {
            let token = self.bump();
            Ok(self.ident(token))
        } else {
            Err(self.expected(what))
        }
    }

    /// Consumes a name after a `.`, where keywords are ordinary names
    /// (DECISIONS D-28): `std.test`. A declaration on the next line is not one:
    /// after an unfinished `import std.`, the next `import` is a new item.
    fn expect_name_after_dot(&mut self, what: &str) -> PResult<Ident> {
        if matches!(self.peek_kind(), TokenKind::Kw(_)) && !self.at_item_in_first_column() {
            let token = self.bump();
            return Ok(self.ident(token));
        }
        self.expect_lower(what)
    }

    // --- Nesting -------------------------------------------------------

    /// Runs `f` one level deeper, or reports `PT0103` at the limit. Every
    /// grammar rule that can contain itself must go through here.
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> PResult<T>) -> PResult<T> {
        if self.depth >= MAX_DEPTH {
            let message = format!("nesting is deeper than {MAX_DEPTH} levels");
            return Err(self.error_here(codes::NESTING_TOO_DEEP, message, "too deep"));
        }
        self.depth += 1;
        let result = f(self);
        self.depth -= 1;
        result
    }

    // --- Lists ---------------------------------------------------------

    /// Parses `open element, element, ... close`, with an optional trailing
    /// comma. Newlines between elements are ignored (DECISIONS D-21).
    ///
    /// After a bad element the list continues, so several mistakes in one list
    /// are all reported. `placeholder` makes a stand-in for a bad element, or
    /// `None` to leave it out. A stand-in keeps the number of elements right,
    /// so that `Map[1, Int]` is not later reported as missing an argument.
    fn comma_list<T>(
        &mut self,
        open: TokenKind,
        close: TokenKind,
        mut element: impl FnMut(&mut Self) -> PResult<T>,
        placeholder: impl Fn(Span) -> Option<T>,
    ) -> PResult<Vec<T>> {
        let opener = self.expect(open)?;
        let mut elements = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat(close) {
                return Ok(elements);
            }
            if self.at(TokenKind::Eof) || self.at_item_in_first_column() {
                return Err(self.unclosed(opener));
            }

            let before = self.pos;
            let start = self.peek().span;
            if let Ok(parsed) = element(self) {
                elements.push(parsed);
                self.skip_newlines();
                if self.eat(TokenKind::Comma) || self.at(close) {
                    continue;
                }
                if self.at(TokenKind::Eof) || self.at_item_in_first_column() {
                    return Err(self.unclosed(opener));
                }
                self.expected(&format!("`,` or {}", close.describe()));
            } else {
                elements.extend(placeholder(start));
            }
            self.recover_in_list(close);
            // Progress: recovery may have stopped right where it started.
            if self.pos == before && !self.at(close) {
                self.bump();
            }
        }
    }

    /// Like `comma_list`, but an empty list is an error.
    fn non_empty_list<T>(
        &mut self,
        open: TokenKind,
        close: TokenKind,
        what: &str,
        element: impl FnMut(&mut Self) -> PResult<T>,
        placeholder: impl Fn(Span) -> Option<T>,
    ) -> PResult<Vec<T>> {
        let start = self.peek().span.start;
        let errors_before = self.last_error_pos;
        let elements = self.comma_list(open, close, element, placeholder)?;
        // If an element was bad, the list only looks empty.
        if elements.is_empty() && self.last_error_pos == errors_before {
            let span = self.span_since(start);
            self.report(
                Diagnostic::error(
                    codes::UNEXPECTED_TOKEN,
                    format!(
                        "expected {what} between {} and {}",
                        open.describe(),
                        close.describe()
                    ),
                    span,
                )
                .with_primary_label("this is empty"),
            );
        }
        Ok(elements)
    }

    fn unclosed(&mut self, opener: Token) -> Reported {
        let gave_up = self.expected_span();
        self.report(
            Diagnostic::error(
                codes::UNCLOSED_DELIMITER,
                format!("unclosed {}", opener.kind.describe()),
                opener.span,
            )
            .with_primary_label("this is never closed")
            .with_label(gave_up, "expected it to be closed before here"),
        )
    }

    // --- Recovery ------------------------------------------------------

    /// Skips to just past the next `,`, or to `close`, or to the start of a
    /// declaration. Nested delimiters are skipped as a whole.
    fn recover_in_list(&mut self, close: TokenKind) {
        let mut open = 0usize;
        while !self.at(TokenKind::Eof) && !self.at_item_in_first_column() {
            let kind = self.peek_kind();
            if open == 0 {
                if kind == close {
                    return;
                }
                if kind == TokenKind::Comma {
                    self.bump();
                    return;
                }
            }
            if opens(kind) {
                open += 1;
            } else if closes(kind) {
                open = open.saturating_sub(1);
            }
            self.bump();
        }
    }

    /// Skips to the start of the next declaration, or the end of the file.
    fn recover_to_item(&mut self) {
        let mut open = 0usize;
        while !self.at(TokenKind::Eof) {
            let kind = self.peek_kind();
            if starts_item(kind) && (self.in_first_column() || (open == 0 && self.after_break())) {
                return;
            }
            if opens(kind) {
                open += 1;
            } else if closes(kind) {
                open = open.saturating_sub(1);
            }
            self.bump();
        }
    }

    /// Is the next token a declaration keyword in the first column? This ends
    /// any unfinished construct (see the module docs).
    fn at_item_in_first_column(&self) -> bool {
        starts_item(self.peek_kind()) && self.in_first_column()
    }

    fn in_first_column(&self) -> bool {
        let before = self.src.get(..self.peek().span.start as usize);
        before.is_some_and(|s| s.is_empty() || s == "\u{FEFF}" || s.ends_with('\n'))
    }

    /// Did the previous token end a statement or a block?
    fn after_break(&self) -> bool {
        matches!(
            self.previous().map(|t| t.kind),
            None | Some(TokenKind::Newline | TokenKind::Semicolon | TokenKind::RBrace)
        )
    }
}

/// Can this token start a top-level declaration?
fn starts_item(kind: TokenKind) -> bool {
    use Keyword::*;
    match kind {
        TokenKind::DocComment | TokenKind::HashBracket => true,
        TokenKind::Kw(kw) => matches!(
            kw,
            Import | Pub | Fn | Type | Opaque | Trait | Impl | Cap | Const | Test
        ),
        _ => false,
    }
}

fn opens(kind: TokenKind) -> bool {
    use TokenKind::*;
    matches!(kind, LParen | LBracket | HashBracket | LBrace)
}

fn closes(kind: TokenKind) -> bool {
    use TokenKind::*;
    matches!(kind, RParen | RBracket | RBrace)
}

#[cfg(test)]
mod tests;
