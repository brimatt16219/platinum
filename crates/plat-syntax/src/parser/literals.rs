//! # From spelling to value
//!
//! The lexer checks that a literal is well formed but keeps only its text. This
//! module computes the value: `0xFF` becomes 255, `"a\n"` becomes two
//! characters.
//!
//! The functions here are pure: text in, value out, with no parser state, so
//! they are easy to test on their own. If the lexer already reported the
//! literal (`0b102`), they return some harmless value, because the program
//! will not run anyway.
//!
//! ## Precision
//!
//! An `Int` is unbounded, so every integer literal has an exact value. A
//! `Decimal` currently holds about 28 digits (open question Q-04). A literal
//! that does not fit must be an error: rounding it silently would break the
//! promise that a `Decimal` is exact. Likewise `1e999f` would silently become
//! infinity, and `1e-999f` zero.
//!
//! ## Triple-quoted strings (DECISIONS D-30)
//!
//! Indentation that only lines the text up with the code is removed:
//!
//! ```text
//!   let s = """
//!     first
//!       second
//!     """            value: "first\n  second"
//! ```
//!
//! 1. If nothing but spaces follows the opening quotes, that line is dropped.
//! 2. If only spaces precede the closing quotes, that line is dropped too, with
//!    the newline before it. So the value does not end in a newline.
//! 3. The whitespace that every non-blank line starts with is removed.
//! 4. Blank lines become empty, and `\r\n` becomes `\n`, so the value does not
//!    depend on the editor or operating system.
//!
//! This happens *before* escapes are decoded, so a written `\n` or `\t` is never
//! mistaken for layout. An interpolated string is several pieces of text with
//! expressions between them; the rules apply to the string as a whole.

use num_bigint::BigInt;
use rust_decimal::Decimal;

use crate::token::IntSuffix;

/// The value of an `Int` literal, with any base prefix and size suffix.
pub(super) fn int_value(text: &str, suffix: Option<IntSuffix>) -> BigInt {
    let body = match suffix {
        // All suffixes are spelled like their type, in lowercase.
        Some(s) => &text[..text.len().saturating_sub(s.type_name().len())],
        None => text,
    };
    let (digits, radix) = if let Some(hex) = body.strip_prefix("0x") {
        (hex, 16)
    } else if let Some(binary) = body.strip_prefix("0b") {
        (binary, 2)
    } else {
        (body, 10)
    };
    let digits = digits.replace('_', "");
    BigInt::parse_bytes(digits.as_bytes(), radix).unwrap_or_default()
}

/// The value of a `Decimal` literal, or `None` if it cannot be held exactly.
pub(super) fn decimal_value(text: &str) -> Option<Decimal> {
    Decimal::from_str_exact(&text.replace('_', "")).ok()
}

/// The value of a `Float` literal, or `None` if it is too large, or so small
/// that it would become zero. Other digits are rounded as IEEE 754 defines.
pub(super) fn float_value(text: &str) -> Option<f64> {
    let text = text.replace('_', "");
    let number = text.strip_suffix('f').unwrap_or(&text);
    let value: f64 = number.parse().ok()?;
    let mantissa = number.split(['e', 'E']).next().unwrap_or("");
    let written_as_zero = !mantissa.contains(|c| matches!(c, '1'..='9'));
    (value.is_finite() && (value != 0.0 || written_as_zero)).then_some(value)
}

/// The contents of a raw string token, which has no escapes.
pub(super) fn raw_string_value(text: &str) -> String {
    let body = text.strip_prefix('r').unwrap_or(text);
    let hashes = body.len() - body.trim_start_matches('#').len();
    let body = &body[hashes..];
    let body = body.strip_prefix('"').unwrap_or(body);
    let closer = format!("\"{}", "#".repeat(hashes));
    body.strip_suffix(closer.as_str())
        .unwrap_or(body)
        .to_string()
}

/// Replaces escape sequences with the characters they stand for.
pub(super) fn decode_escapes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(c @ ('\\' | '"' | '#')) => out.push(c),
            Some('u') => {
                let rest = chars.as_str();
                let escape = rest.strip_prefix('{').and_then(|r| r.split_once('}'));
                if let Some((digits, after)) = escape
                    && let Ok(value) = u32::from_str_radix(digits, 16)
                    && let Some(c) = char::from_u32(value)
                {
                    out.push(c);
                    chars = after.chars();
                }
            }
            // Invalid, and already reported by the lexer.
            Some(c) => out.push(c),
            None => {}
        }
    }
    out
}

/// Applies the indentation rules to the text pieces of one triple-quoted
/// string. `pieces` has one entry more than the string has interpolations.
pub(super) fn strip_indentation(pieces: &[&str]) -> Vec<String> {
    let mut texts: Vec<String> = pieces.iter().map(|p| p.replace("\r\n", "\n")).collect();

    // Rule 1. Afterwards the first piece begins at the start of a line.
    let mut starts_at_line = false;
    if let Some(first) = texts.first_mut()
        && let Some(end) = first.find('\n')
        && is_blank(&first[..end])
    {
        first.drain(..=end);
        starts_at_line = true;
    }

    // Rule 2.
    let only_piece = texts.len() == 1;
    if let Some(last) = texts.last_mut() {
        match last.rfind('\n') {
            Some(newline) if is_blank(&last[newline..]) => last.truncate(newline),
            // Nothing is left but the line of the closing quotes.
            None if only_piece && starts_at_line && is_blank(last) => last.clear(),
            _ => {}
        }
    }

    // Rule 3: the longest whitespace prefix shared by all non-blank lines.
    let mut common: Option<String> = None;
    for_each_line(&texts, starts_at_line, |indent, blank| {
        if !blank {
            common = Some(match common.take() {
                None => indent.to_string(),
                Some(so_far) => shared_prefix(&so_far, indent).to_string(),
            });
        }
    });
    let common = common.unwrap_or_default();

    let last_index = texts.len().saturating_sub(1);
    texts
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let mut out = String::with_capacity(text.len());
            for (n, line) in text.split('\n').enumerate() {
                if n > 0 {
                    out.push('\n');
                }
                let at_line_start = n > 0 || (i == 0 && starts_at_line);
                if !at_line_start {
                    out.push_str(line);
                } else if is_blank(line) && line_ends(text, n, i == last_index) {
                    // Rule 4: a blank line becomes empty.
                } else {
                    out.push_str(line.strip_prefix(common.as_str()).unwrap_or(line));
                }
            }
            out
        })
        .collect()
}

/// Calls `f(indentation, is_blank)` for every line that starts in the text.
fn for_each_line(texts: &[String], starts_at_line: bool, mut f: impl FnMut(&str, bool)) {
    for (i, text) in texts.iter().enumerate() {
        for (n, line) in text.split('\n').enumerate() {
            if n > 0 || (i == 0 && starts_at_line) {
                let indent = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
                let blank = is_blank(line) && line_ends(text, n, i + 1 == texts.len());
                f(indent, blank);
            }
        }
    }
}

/// Does line `n` of `text` end within it? The last line of a piece that is
/// followed by an interpolation does not: the expression is on the same line.
fn line_ends(text: &str, n: usize, is_last_piece: bool) -> bool {
    is_last_piece || n < text.matches('\n').count()
}

fn is_blank(text: &str) -> bool {
    text.chars().all(|c| matches!(c, ' ' | '\t' | '\n'))
}

fn shared_prefix<'a>(a: &'a str, b: &str) -> &'a str {
    // Indentation is ASCII, so bytes and characters agree here.
    let len = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    &a[..len]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers() {
        for (text, value) in [
            ("0", 0i64),
            ("007", 7),
            ("1_000_000", 1_000_000),
            ("0xFF", 255),
            ("0xdead_beef", 0xdead_beef),
            ("0b1010", 10),
        ] {
            assert_eq!(int_value(text, None), BigInt::from(value), "{text}");
        }
        assert_eq!(int_value("42i64", Some(IntSuffix::I64)), BigInt::from(42));
        assert_eq!(int_value("0xFFu8", Some(IntSuffix::U8)), BigInt::from(255));
        // Malformed literals, already reported by the lexer, do not panic.
        for bad in ["0x", "0b", "0b102", "1_"] {
            int_value(bad, None);
        }
    }

    #[test]
    fn integers_are_unbounded() {
        let text = "123456789012345678901234567890123456789012345678901234567890";
        assert_eq!(int_value(text, None).to_string(), text);
    }

    #[test]
    fn decimals_are_exact_or_rejected() {
        let third = decimal_value("0.1").unwrap() * Decimal::from(3);
        assert_eq!(third.to_string(), "0.3", "not 0.30000000000000004");
        assert_eq!(decimal_value("1_000.50").unwrap().to_string(), "1000.50");
        assert!(decimal_value("1.23456789012345678901234567").is_some());
        assert_eq!(decimal_value("0.00000000000000000000000000001"), None);
        assert_eq!(decimal_value("99999999999999999999999999999.0"), None);
    }

    #[test]
    fn floats() {
        assert_eq!(float_value("1.5f"), Some(1.5));
        assert_eq!(float_value("2.0e-3f"), Some(0.002));
        assert_eq!(float_value("1f"), Some(1.0));
        assert_eq!(float_value("0.0e5f"), Some(0.0));
        assert_eq!(float_value("1e999f"), None);
        assert_eq!(float_value("1e-999f"), None);
    }

    #[test]
    fn escapes() {
        assert_eq!(decode_escapes(r#"a\n\t\r\\\"\#{x}"#), "a\n\t\r\\\"#{x}");
        assert_eq!(decode_escapes(r"\u{1F600}\u{e9}"), "\u{1F600}é");
        // Invalid escapes, already reported, do not panic.
        for bad in [r"\q", r"\u", r"\u{", r"\u{}", r"\u{D800}", r"\u{€}", r"\"] {
            decode_escapes(bad);
        }
    }

    #[test]
    fn raw_strings() {
        assert_eq!(raw_string_value(r#"r"C:\n""#), r"C:\n");
        assert_eq!(raw_string_value(r##"r#"say "hi""#"##), r#"say "hi""#);
        assert_eq!(raw_string_value(r#"r"""#), "");
    }

    #[test]
    fn indentation() {
        for (source, value) in [
            ("one line", "one line"),
            ("", ""),
            ("\n  a\n  b\n  ", "a\nb"),
            ("\n    a\n      b\n  ", "a\n  b"),
            // The closing quotes' own indentation does not matter.
            ("\n  a\n", "a"),
            ("\n  a", "a"),
            // Blank lines neither count nor keep their spaces.
            ("\n  a\n\n \n  b\n  ", "a\n\n\nb"),
            // Text after the opening quotes is not indentation.
            ("first\n    second\n    ", "first\nsecond"),
            ("\r\n  a\r\n  b\r\n  ", "a\nb"),
            // Mixed tabs and spaces: only an identical prefix is removed.
            ("\n\ta\n  b\n", "\ta\n  b"),
            ("\n  ", ""),
            ("\n", ""),
            // An escaped newline is text, not layout.
            ("\n  a\\n  b\n  ", "a\\n  b"),
        ] {
            assert_eq!(strip_indentation(&[source]), [value], "{source:?}");
        }
    }

    #[test]
    fn indentation_around_interpolations() {
        // """
        //   a #{x} b
        //   #{y}
        //     c
        //   """
        let pieces = ["\n  a ", " b\n  ", "\n    c\n  "];
        assert_eq!(strip_indentation(&pieces), ["a ", " b\n", "\n  c"]);
        // Spaces between two interpolations on one line are text.
        assert_eq!(strip_indentation(&["\n  ", "  ", "\n  "]), ["", "  ", ""]);
    }
}
