//! # Parsing declarations
//!
//! One function per declaration form in `spec/02-grammar.md`, "Items".
//!
//! `parse_program` is the top of the recovery hierarchy: whatever goes wrong
//! inside a declaration, parsing starts again at the next one. A broken
//! declaration becomes an `ItemKind::Error` node covering the skipped text.

use plat_diag::{Span, codes};

use super::{PResult, Parser, closes, starts_item};
use crate::ast::{Import, Item, ItemKind, Program};
use crate::token::{Keyword, TokenKind};

impl Parser<'_> {
    pub(super) fn parse_program(&mut self) -> Program {
        let mut items = Vec::new();
        loop {
            while self.eat(TokenKind::Newline) || self.eat(TokenKind::Semicolon) {}
            if self.at(TokenKind::Eof) {
                break;
            }
            let start = self.peek().span.start;
            let before = self.pos;
            self.reported_too_deep = false;
            let kind = match self.parse_item() {
                Ok(kind) => kind,
                Err(_) => {
                    // Skip at least one token, so the loop makes progress.
                    if self.pos == before {
                        self.bump();
                    }
                    self.recover_to_item();
                    ItemKind::Error
                }
            };
            items.push(Item {
                docs: Vec::new(),
                attributes: Vec::new(),
                is_pub: false,
                kind,
                span: self.span_since(start),
            });
        }
        Program {
            items,
            span: Span::new(self.file, 0, self.src.len() as u32),
        }
    }

    fn parse_item(&mut self) -> PResult<ItemKind> {
        match self.peek_kind() {
            TokenKind::Kw(Keyword::Import) => {
                let import = self.parse_import()?;
                self.expect_item_end()?;
                Ok(ItemKind::Import(import))
            }
            // Temporary: skipped silently until step 6 parses these.
            kind if starts_item(kind) => {
                self.bump();
                self.recover_to_item();
                Ok(ItemKind::Error)
            }
            kind if closes(kind) => {
                let message = format!("unmatched {}", kind.describe());
                let label = "nothing is open here";
                Err(self.error_here(codes::UNMATCHED_DELIMITER, message, label))
            }
            kind => {
                let message = format!("expected a declaration, found {}", kind.describe());
                let label = "only declarations may appear at the top level";
                Err(self.error_here(codes::EXPECTED_ITEM, message, label))
            }
        }
    }

    /// `import std.list as l { map, filter }`
    fn parse_import(&mut self) -> PResult<Import> {
        self.expect(TokenKind::Kw(Keyword::Import))?;

        let mut path = vec![self.expect_lower("a module name")?];
        while self.eat(TokenKind::Dot) {
            path.push(self.expect_name_after_dot("a module name")?);
        }

        let alias = if self.eat_keyword(Keyword::As) {
            Some(self.expect_lower("a name for the module")?)
        } else {
            None
        };

        let names = if self.at(TokenKind::LBrace) {
            self.comma_list(
                TokenKind::LBrace,
                TokenKind::RBrace,
                |p| match p.peek_kind() {
                    TokenKind::LowerIdent | TokenKind::UpperIdent => {
                        let token = p.bump();
                        Ok(p.ident(token))
                    }
                    _ => Err(p.expected("a name to import")),
                },
                |_| None,
            )?
        } else {
            Vec::new()
        };

        Ok(Import { path, alias, names })
    }

    /// A declaration without a body ends at a newline, `;`, the end of the
    /// file, or the next declaration. The last matters after an unclosed `(`
    /// on an earlier line, which hides every newline that follows.
    ///
    /// The terminator is left for `parse_program` to skip.
    fn expect_item_end(&mut self) -> PResult<()> {
        if self.at_gap() || self.at(TokenKind::Semicolon) {
            Ok(())
        } else {
            Err(self.expected("the end of the line"))
        }
    }
}
