//! # Diagnostic codes and the registry behind `plat explain`
//!
//! Every diagnostic has a stable code such as `PT0001`. The code, not the
//! message text, is the diagnostic's identity: messages may be reworded, but a
//! code's meaning is fixed forever and codes are never reused
//! (`spec/09-tooling.md`). Agents, tests, and `plat explain` all key on it.
//!
//! Ranges (DECISIONS D-20 and `spec/09-tooling.md`):
//!
//! | Range           | Area                                      |
//! |-----------------|-------------------------------------------|
//! | PT0001-PT0099   | lexing                                    |
//! | PT0100-PT0999   | parsing                                   |
//! | PT1000-PT1999   | names, types, traits, patterns, mutation  |
//! | PT2000-PT2999   | effects, capabilities, concurrency        |
//! | PT3000-PT3999   | verification                              |
//! | PT4000-PT4999   | runtime (panic reports)                   |
//! | PT9000-PT9999   | internal compiler errors                  |
//!
//! ## How the registry works
//!
//! Each code has two parts here:
//!
//! 1. A named constant (`UNTERMINATED_STRING`) that compiler code uses when it
//!    reports the problem. Using a name instead of `Code(2)` at call sites
//!    means a typo is a compile error, and searching for the name finds every
//!    place the diagnostic is produced.
//! 2. A `CodeInfo` entry in `REGISTRY` with a short title and a long
//!    explanation. `plat explain PT0002` prints that explanation.
//!
//! The tests at the bottom keep the two in sync: every code is unique, sits in
//! a known range, appears in ascending order, and has a non-empty title and
//! explanation.
//!
//! **Adding a code:** add the constant, add the `CodeInfo` entry in numeric
//! order, and never renumber or delete an existing one. A retired code stays
//! in the registry with its explanation saying it is no longer emitted.

use std::fmt;
use std::str::FromStr;

/// A diagnostic code. `Code(1)` displays as `PT0001`.
///
/// Stored as a number rather than a string so it is cheap to copy and compare,
/// and so formatting is always consistent (four digits, `PT` prefix).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Code(pub u16);

impl Code {
    /// The compiler area this code belongs to, from the range table above.
    /// `None` for numbers outside every range (such as `PT5000`).
    pub fn area(self) -> Option<&'static str> {
        match self.0 {
            1..=99 => Some("lexing"),
            100..=999 => Some("parsing"),
            1000..=1999 => Some("names, types, traits, patterns, mutation"),
            2000..=2999 => Some("effects, capabilities, concurrency"),
            3000..=3999 => Some("verification"),
            4000..=4999 => Some("runtime"),
            9000..=9999 => Some("internal compiler error"),
            _ => None,
        }
    }

    /// The registry entry for this code, if it has one.
    pub fn info(self) -> Option<&'static CodeInfo> {
        lookup(self)
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PT{:04}", self.0)
    }
}

/// Why a string could not be read as a `Code`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseCodeError {
    pub input: String,
}

impl fmt::Display for ParseCodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "`{}` is not a diagnostic code; expected the form PT0001",
            self.input
        )
    }
}

impl std::error::Error for ParseCodeError {}

/// Parses `PT0001` (case-insensitive: `pt0001` works too). Exactly four
/// digits are required so that `PT1` and `PT0001` cannot both mean the same
/// code in different places.
impl FromStr for Code {
    type Err = ParseCodeError;

    fn from_str(s: &str) -> Result<Code, ParseCodeError> {
        let error = || ParseCodeError {
            input: s.to_string(),
        };
        let trimmed = s.trim();
        let prefix = trimmed.get(..2).ok_or_else(error)?;
        let digits = trimmed.get(2..).ok_or_else(error)?;
        if !prefix.eq_ignore_ascii_case("PT")
            || digits.len() != 4
            || !digits.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(error());
        }
        digits.parse::<u16>().map(Code).map_err(|_| error())
    }
}

/// Everything `plat explain` knows about one code.
#[derive(Debug)]
pub struct CodeInfo {
    pub code: Code,
    /// A short phrase, such as "unterminated string literal".
    pub title: &'static str,
    /// One or more paragraphs: what the problem is, why Platinum treats it
    /// this way, and an example of wrong and corrected code.
    pub explanation: &'static str,
}

/// Finds the registry entry for `code`. The registry is sorted (a test
/// enforces it), so this is a binary search.
pub fn lookup(code: Code) -> Option<&'static CodeInfo> {
    REGISTRY
        .binary_search_by_key(&code, |info| info.code)
        .ok()
        .map(|index| &REGISTRY[index])
}

// ---------------------------------------------------------------------------
// Lexing: PT0001-PT0099
// ---------------------------------------------------------------------------

pub const UNEXPECTED_CHARACTER: Code = Code(1);
pub const UNTERMINATED_STRING: Code = Code(2);
pub const UNTERMINATED_BLOCK_COMMENT: Code = Code(3);
pub const INVALID_ESCAPE: Code = Code(4);
pub const MALFORMED_NUMBER: Code = Code(5);
pub const UNKNOWN_NUMBER_SUFFIX: Code = Code(6);
pub const UNTERMINATED_INTERPOLATION: Code = Code(7);
pub const RESERVED_KEYWORD: Code = Code(8);

// ---------------------------------------------------------------------------
// Parsing: PT0100-PT0999
// ---------------------------------------------------------------------------

pub const UNEXPECTED_TOKEN: Code = Code(100);
pub const UNCLOSED_DELIMITER: Code = Code(101);
pub const UNMATCHED_DELIMITER: Code = Code(102);
pub const NESTING_TOO_DEEP: Code = Code(103);
pub const EXPECTED_ITEM: Code = Code(104);
pub const NUMBER_OUT_OF_RANGE: Code = Code(105);
pub const INTERPOLATION_NOT_ALLOWED: Code = Code(106);
pub const CHAINED_OPERATOR: Code = Code(107);
pub const INVALID_ASSIGNMENT_TARGET: Code = Code(108);
pub const IMPLICATION_OUTSIDE_CONTRACT: Code = Code(110);

// ---------------------------------------------------------------------------
// Names, types, traits, patterns, numbers, mutation: PT1000-PT1999
//
// Until M2 these are found while running. The codes stay the same.
// ---------------------------------------------------------------------------

pub const UNKNOWN_NAME: Code = Code(1001);
pub const WRONG_ARGUMENTS: Code = Code(1002);
pub const TYPE_MISMATCH: Code = Code(1003);
pub const CYCLIC_CONSTANT: Code = Code(1004);
pub const JUMP_OUTSIDE_LOOP: Code = Code(1005);
pub const WRONG_FIELDS: Code = Code(1006);
pub const UNKNOWN_MEMBER: Code = Code(1007);
pub const NOT_EXHAUSTIVE: Code = Code(1101);
pub const INEXACT_DIVISION: Code = Code(1210);
pub const BANG_NEEDS_VAR: Code = Code(1502);
pub const ASSIGN_TO_LET: Code = Code(1503);

// ---------------------------------------------------------------------------
// Effects, capabilities, concurrency: PT2000-PT2999
// ---------------------------------------------------------------------------

pub const BLOCK_ESCAPES: Code = Code(2011);

// ---------------------------------------------------------------------------
// Runtime: PT4000-PT4999
// ---------------------------------------------------------------------------

pub const NOT_SUPPORTED_YET: Code = Code(4000);
pub const ASSERTION_FAILED: Code = Code(4002);
pub const DIVISION_BY_ZERO: Code = Code(4003);
pub const NUMBER_OVERFLOW: Code = Code(4004);
pub const INDEX_OUT_OF_BOUNDS: Code = Code(4005);
pub const RECURSION_TOO_DEEP: Code = Code(4006);

/// All known codes, in ascending order.
pub static REGISTRY: &[CodeInfo] = &[
    CodeInfo {
        code: UNEXPECTED_CHARACTER,
        title: "unexpected character",
        explanation: r#"The lexer found a character that cannot start any Platinum token.

Platinum source is UTF-8, and non-ASCII characters are allowed inside string
literals and comments. Outside of those, only the characters used by
identifiers, numbers, operators, and punctuation are valid. Common causes are a
stray symbol such as `$` or `@`, or "smart quotes" pasted from a word
processor instead of plain `"`.

Example:

    let price = $5        // error: `$` cannot start a token

Fix:

    let price = 5

The lexer reports the character and continues with the next one, so one
mistake does not hide later ones."#,
    },
    CodeInfo {
        code: UNTERMINATED_STRING,
        title: "unterminated string literal",
        // Two hashes (`r##"..."##`) because the text contains `"#`, which would
        // end an `r#"..."#` raw string early. Platinum raw strings work the same way.
        explanation: r##"A string literal was opened with `"` but never closed.

Ordinary string literals must end on the same line they start on. For text
that spans several lines, use a triple-quoted string (`"""` ... `"""`), which
also strips the common leading indentation.

Example:

    puts("hello)          // error: the string runs to the end of the line

Fix:

    puts("hello")

If the string really should contain a `"`, escape it as `\"`, or use a raw
string with hashes: r#"she said "hi""#"##,
    },
    CodeInfo {
        code: UNTERMINATED_BLOCK_COMMENT,
        title: "unterminated block comment",
        explanation: r#"A block comment opened with `/*` was never closed with `*/`.

Block comments in Platinum nest, so every `/*` inside a comment needs its own
matching `*/`. This makes it safe to comment out code that already contains
block comments, but it also means a stray `/*` inside a comment must be
closed.

Example:

    /* outer /* inner */      // error: the outer comment is still open

Fix:

    /* outer /* inner */ */

The diagnostic points at the `/*` that was never closed."#,
    },
    CodeInfo {
        code: INVALID_ESCAPE,
        title: "invalid escape sequence",
        explanation: r#"A backslash in a string literal is followed by a character that does not form
a valid escape.

The valid escapes are:

    \n  newline           \t  tab              \r  carriage return
    \\  backslash         \"  double quote     \#  literal `#` (no interpolation)
    \u{1F600}  a Unicode scalar value, 1 to 6 hex digits

Example:

    let path = "C:\new\folder"   // error: `\f` is not an escape

Fix, either escape the backslashes or use a raw string, which has no escapes:

    let path = "C:\\new\\folder"
    let path = r"C:\new\folder""#,
    },
    CodeInfo {
        code: MALFORMED_NUMBER,
        title: "malformed number literal",
        explanation: r#"A number literal is not well formed.

Platinum accepts decimal integers (`42`, `1_000_000`), hexadecimal (`0xFF`),
binary (`0b1010`), decimals (`1.50`, an exact `Decimal`), and floats with an
`f` suffix (`1.5f`, `2.0e-3f`). Underscores may separate digits for
readability.

Examples:

    0x        // error: no digits after the base prefix
    0b102       // error: `2` is not a binary digit

Fix:

    0xFF
    0b101"#,
    },
    CodeInfo {
        code: UNKNOWN_NUMBER_SUFFIX,
        title: "unknown numeric suffix",
        explanation: r#"A number literal ends with a suffix Platinum does not recognize.

Unsuffixed integers are arbitrary-precision `Int`, and unsuffixed numbers with
a decimal point are exact `Decimal`. A suffix selects a different type:

    i8  i16  i32  i64     fixed-width signed integers
    u8  u16  u32  u64     fixed-width unsigned integers
    f                     Float (IEEE 754 double precision)

Example:

    let small = 42i7      // error: there is no 7-bit integer type

Fix:

    let small = 42i8

There is no `f32` or `f64` suffix: `Float` is always 64-bit, written `1.5f`."#,
    },
    CodeInfo {
        code: UNTERMINATED_INTERPOLATION,
        title: "unterminated string interpolation",
        explanation: r#"An interpolation `#{` inside a string was never closed with `}`.

String interpolation embeds an expression in a string: `"total: #{n}"`. The
expression runs from `#{` to the matching `}`, and the string must continue
after it until its closing `"`.

Example:

    puts("total: #{n")    // error: `#{` is never closed

Fix:

    puts("total: #{n}")

To write a literal `#{` in a string without interpolating, escape the hash:
"\#{not interpolated}"."#,
    },
    CodeInfo {
        code: RESERVED_KEYWORD,
        title: "use of reserved keyword",
        explanation: r#"A word that Platinum reserves for future use appears as an identifier.

These words are not keywords yet, but are reserved so that adding them later
does not break existing programs:

    async  decreases  macro  unsafe  yield

Example:

    let yield = 3         // error: `yield` is reserved

Fix, choose another name:

    let output = 3"#,
    },
    CodeInfo {
        code: UNEXPECTED_TOKEN,
        title: "unexpected token",
        explanation: r#"The parser needed one kind of token and found another.

The message says what was expected and what was found. When something is
missing at the end of a line, the location is just after the last token, which
is where the missing piece belongs.

Example:

    import std.list map

This reports "expected the end of the line, found identifier".

Fix, put imported names in braces:

    import std.list { map }

The parser skips to a safe point and continues, so later mistakes in the same
file are reported too."#,
    },
    CodeInfo {
        code: UNCLOSED_DELIMITER,
        title: "unclosed delimiter",
        explanation: r#"A `(`, `[`, or `{` was opened and never closed.

The main location is the opening delimiter. A second label shows where the
parser gave up looking, which is usually the start of the next declaration.

Example:

    import std.list { map, filter
    import std.string     // the `{` above is still open here: error

Fix:

    import std.list { map, filter }
    import std.string"#,
    },
    CodeInfo {
        code: UNMATCHED_DELIMITER,
        title: "unmatched closing delimiter",
        explanation: r#"A `)`, `]`, or `}` appears with nothing open for it to close.

Usually this is one closing delimiter too many, or an opening one that was
deleted by accident.

Example:

    import std.list
    }                     // error: nothing is open here

Fix, remove it:

    import std.list"#,
    },
    CodeInfo {
        code: NESTING_TOO_DEEP,
        title: "nesting too deep",
        explanation: r#"Code is nested more deeply than the compiler allows.

The parser, and every phase after it, uses a little of the call stack for each
level of nesting. Without a limit, a very deeply nested file would exhaust the
stack and crash the compiler instead of producing a diagnostic.

People almost never reach the limit by hand. It is usually generated code.

Example:

    ((((((((((((((((((((  ...hundreds of levels...

Fix, move the inner part into a function or a `let` binding."#,
    },
    CodeInfo {
        code: EXPECTED_ITEM,
        title: "expected a declaration",
        explanation: r#"Only declarations may appear at the top level of a file.

A declaration starts with one of: import, pub, fn, type, opaque, trait, impl,
cap, const, or test. Statements and expressions belong inside a function.

Example:

    puts("hello")         // error: an expression at the top level

Fix:

    fn main() needs Console {
      puts("hello")
    }"#,
    },
    CodeInfo {
        code: NUMBER_OUT_OF_RANGE,
        title: "number literal cannot be represented",
        explanation: r#"A number literal has a value its type cannot hold.

An `Int` is unbounded, so this only concerns `Decimal` and `Float`. A `Decimal`
holds about 28 digits. Rounding a longer literal would silently break the
promise that a `Decimal` is exact, so it is an error. A `Float` literal that is
too large would become infinity, and one too small would become zero.

Example:

    let rate = 0.00000000000000000000000000001   // error: 29 decimal places
    let huge = 1e999f                            // error: larger than any Float

Fix, use fewer digits, or an `Int` in a smaller unit."#,
    },
    CodeInfo {
        code: INTERPOLATION_NOT_ALLOWED,
        title: "interpolation not allowed here",
        explanation: r#"A string with `#{...}` appears where its value must be known when the program
is compiled, such as in a pattern.

Example:

    match name {
      "user #{id}" => found(),     // error: the value of `id` varies
      _ => missing(),
    }

Fix, compare in a guard:

    match name {
      n if n == "user #{id}" => found(),
      _ => missing(),
    }

To match the characters `#{` themselves, escape the hash: "\#{id}"."#,
    },
    CodeInfo {
        code: CHAINED_OPERATOR,
        title: "chained operator",
        explanation: r#"Comparison and range operators cannot be chained.

In mathematics `a < b < c` means that `b` is between the two. In many
programming languages it means `(a < b) < c`, which compares a Bool with a
number. Platinum rejects it, so neither reading is a surprise.

Example:

    0 <= n <= 100             // error: chained comparison

Fix, write both comparisons:

    0 <= n && n <= 100

The same goes for `==`, and for ranges such as `1..5..10`."#,
    },
    CodeInfo {
        code: INVALID_ASSIGNMENT_TARGET,
        title: "cannot assign to this expression",
        explanation: r#"The left side of an assignment is not something that can be assigned.

Only a variable, or a field or element of one, can be assigned: `x`,
`acct.balance`, `xs[0]`, `rows[i].total`. The result of a call or an operator
is a temporary value, so assigning to it would have no effect.

Example:

    total() = 5            // error: the result of a call

Fix, assign to a variable, or use `==` to compare:

    total = 5
    total() == 5"#,
    },
    CodeInfo {
        code: IMPLICATION_OUTSIDE_CONTRACT,
        title: "implication outside a contract",
        explanation: r#"`=>` is the implication operator only in contracts: `requires`, `ensures`,
`invariant`, `assert`, and `where`.

Elsewhere `=>` separates a match arm's pattern from its body, and allowing both
would make arms hard to read.

Example:

    let ok = paid => shipped       // error: not a contract

Fix, use `||`, which has the same meaning:

    let ok = !paid || shipped"#,
    },
    CodeInfo {
        code: UNKNOWN_NAME,
        title: "unknown name",
        explanation: r#"A name is used that has not been declared, or is not visible here.

Example:

    fn f() -> Int {
      if true { let x = 1 }
      x                    // error: `x` ended with the block
    }

Fix, declare it where it is visible:

    fn f() -> Int {
      let x = 1
      x
    }"#,
    },
    CodeInfo {
        code: WRONG_ARGUMENTS,
        title: "wrong arguments",
        explanation: r#"A call does not match the parameters of what it calls: too few or too many
arguments, an unknown name, or the same parameter twice.

Example:

    fn add(a: Int, b: Int) -> Int { a + b }
    fn f() -> Int { add(1) }        // error: `b` is missing

Fix:

    fn f() -> Int { add(1, 2) }"#,
    },
    CodeInfo {
        code: TYPE_MISMATCH,
        title: "type mismatch",
        explanation: r#"A value has a type that does not fit where it is used. Platinum never converts
between types by itself, so adding an `Int` to a `Float` is also a mismatch.

Example:

    fn f() -> Float { 1 + 2.0f }    // error: Int and Float

Fix, convert explicitly, or use literals of the right type:

    fn f() -> Float { 1.0f + 2.0f }"#,
    },
    CodeInfo {
        code: CYCLIC_CONSTANT,
        title: "constant depends on itself",
        explanation: r#"The value of a constant is needed to compute that same value.

Example:

    const A: Int = B + 1
    const B: Int = A + 1     // error: A needs B, and B needs A

Fix, give one of them a value of its own."#,
    },
    CodeInfo {
        code: JUMP_OUTSIDE_LOOP,
        title: "`break` or `continue` outside a loop",
        explanation: r#"`break` and `continue` only make sense inside a `while` or `for` loop of the same
function.

Example:

    fn f() { break }         // error: there is no loop here

Fix, use `return` to leave a function:

    fn f() { return }"#,
    },
    CodeInfo {
        code: WRONG_FIELDS,
        title: "wrong fields",
        explanation: r#"A record literal must give every field of its type exactly once, and no others.
With `..other`, the fields that are not given come from another record.

Example:

    type Point = { x: Int, y: Int }
    fn main() { Point { x: 1 } }            // error: `y` is missing

Fix:

    fn main() { Point { x: 1, y: 0 } }"#,
    },
    CodeInfo {
        code: UNKNOWN_MEMBER,
        title: "unknown field or method",
        explanation: r#"`x.name` is a field of `x`, a method of its type, or a function that takes `x` as
its first argument, in that order. Nothing of this name was found.

Example:

    type Point = { x: Int, y: Int }
    fn main() {
      let p = Point { x: 1, y: 2 }
      p.z                    // error: Point has no field or method `z`
    }"#,
    },
    CodeInfo {
        code: NOT_EXHAUSTIVE,
        title: "missing match arm",
        explanation: r#"A `match` must have an arm for every possible value, and the pattern of a `let`
must match every possible value.

Example:

    type Color = Red | Green
    fn main() {
      match Green { Red => 1 }      // error: no arm for Green
    }

Fix:

    match Green {
      Red => 1,
      Green => 2,
    }"#,
    },
    CodeInfo {
        code: INEXACT_DIVISION,
        title: "inexact Decimal division",
        explanation: r#"The result of a `Decimal` division has no exact decimal form. Rounding it
silently would break the promise that a `Decimal` is exact.

Example:

    let share = 10.00 / 3.00      // error: 3.333... never ends

Fix, say how to round:

    let share = 10.00.div(3.00, scale: 2, round: HalfEven)"#,
    },
    CodeInfo {
        code: BANG_NEEDS_VAR,
        title: "`!` method without a variable",
        explanation: r#"`x.name!` means `x = x.name`, so `x` must be a `var`, or a field or an element of
one.

Example:

    fn twice(n: Int) -> Int { n * 2 }
    fn main() {
      let n = 1
      n.twice!               // error: `n` was declared with `let`
    }

Fix, declare it with `var`:

    fn main() {
      var n = 1
      n.twice!
    }"#,
    },
    CodeInfo {
        code: ASSIGN_TO_LET,
        title: "cannot assign twice",
        explanation: r#"Only a `var` can be assigned. A `let`, a parameter, and a loop variable keep the
value they got.

Example:

    fn f() {
      let n = 1
      n = 2                  // error: `n` was declared with `let`
    }

Fix, declare it with `var`:

    fn f() {
      var n = 1
      n = 2
    }"#,
    },
    CodeInfo {
        code: BLOCK_ESCAPES,
        title: "a block is not a value",
        explanation: r#"A trailing block can use the variables and the capabilities of the function it is
written in. That is safe only while that function runs, so a block can be called,
but not stored, returned, passed on, or used inside a closure.

Example:

    fn keep(f: block() -> Int) {
      let stored = f         // error: a block can only be called
    }
    fn main() { keep { 1 } }

Fix, take a closure, which keeps copies of the variables it uses:

    fn keep(f: fn() -> Int) {
      let stored = f
    }
    fn main() { keep(|| 1) }

To pass a block on, wrap it in another block: `other { f() }`."#,
    },
    CodeInfo {
        code: NOT_SUPPORTED_YET,
        title: "not supported yet",
        explanation: r#"The program is valid, but uses something that this version of the interpreter
cannot run. ROADMAP.md says in which milestone it arrives.

Example, until M7:

    scope { spawn f() }"#,
    },
    CodeInfo {
        code: ASSERTION_FAILED,
        title: "assertion failed",
        explanation: r#"The condition of an `assert` was false while the program was running.

If the condition is a comparison, the message shows the values of both sides.

Example:

    test "adds" {
      assert 1 + 1 == 3      // error: 2 is not 3
    }

Fix the code, or the expectation."#,
    },
    CodeInfo {
        code: DIVISION_BY_ZERO,
        title: "division by zero",
        explanation: r#"A number was divided by zero, or the remainder of such a division was taken.

A `Float` is the exception: there the result is infinity or NaN, as IEEE 754
defines.

Example:

    fn average(total: Int, count: Int) -> Int { total / count }
    average(10, 0)           // error

Fix, handle the case, or require that it cannot happen:

    fn average(total: Int, count: Int where self > 0) -> Int { total / count }"#,
    },
    CodeInfo {
        code: NUMBER_OVERFLOW,
        title: "number too large for its type",
        explanation: r#"The result of a calculation does not fit its type. Platinum never wraps around
or rounds silently.

An `Int` has no limit, so this concerns sized integers such as `U8`, and
`Decimal`, which holds about 28 digits.

Example:

    let n = 255u8 + 1u8      // error: a U8 ends at 255

Fix, use a larger type or `Int`, or ask for wrapping:

    let n = 255u8.wrapping_add(1u8)"#,
    },
    CodeInfo {
        code: INDEX_OUT_OF_BOUNDS,
        title: "index out of bounds",
        explanation: r#"A list has no element at this position. The first one is at 0.

Example:

    let xs = [1, 2, 3]
    xs[3]                    // error: the last one is at 2

Fix, check first, or use `get`, which returns an `Option`:

    xs.get(3)"#,
    },
    CodeInfo {
        code: RECURSION_TOO_DEEP,
        title: "recursion too deep",
        explanation: r#"Functions called each other so deeply that the interpreter gave up. Usually a
recursive function never reaches its end.

Example:

    fn count(n: Int) -> Int { count(n + 1) }     // error: no end

Fix, add a case that does not recurse:

    fn count(n: Int) -> Int { if n > 100 { n } else { count(n + 1) } }"#,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displays_with_prefix_and_padding() {
        assert_eq!(Code(1).to_string(), "PT0001");
        assert_eq!(Code(110).to_string(), "PT0110");
        assert_eq!(Code(3001).to_string(), "PT3001");
    }

    #[test]
    fn parses_canonical_and_lowercase() {
        assert_eq!("PT0001".parse::<Code>(), Ok(Code(1)));
        assert_eq!("pt3001".parse::<Code>(), Ok(Code(3001)));
        assert_eq!(" PT0110 ".parse::<Code>(), Ok(Code(110)));
    }

    #[test]
    fn rejects_malformed_codes() {
        for bad in [
            "", "PT", "PT1", "PT00001", "XX0001", "PT00a1", "0001", "PT-001", "€T0001",
        ] {
            assert!(bad.parse::<Code>().is_err(), "{bad:?} should not parse");
        }
    }

    #[test]
    fn display_and_parse_round_trip() {
        for info in REGISTRY {
            assert_eq!(info.code.to_string().parse::<Code>(), Ok(info.code));
        }
    }

    #[test]
    fn areas_follow_the_range_table() {
        assert_eq!(Code(1).area(), Some("lexing"));
        assert_eq!(Code(99).area(), Some("lexing"));
        assert_eq!(Code(100).area(), Some("parsing"));
        assert_eq!(
            Code(2001).area(),
            Some("effects, capabilities, concurrency")
        );
        assert_eq!(Code(0).area(), None);
        assert_eq!(Code(5000).area(), None);
    }

    #[test]
    fn registry_is_strictly_ascending_so_codes_are_unique() {
        for pair in REGISTRY.windows(2) {
            assert!(
                pair[0].code < pair[1].code,
                "{} must come before {} and appear only once",
                pair[0].code,
                pair[1].code
            );
        }
    }

    #[test]
    fn every_code_is_in_a_known_range() {
        for info in REGISTRY {
            assert!(
                info.code.area().is_some(),
                "{} is outside every range",
                info.code
            );
        }
    }

    #[test]
    fn every_entry_is_documented() {
        for info in REGISTRY {
            assert!(!info.title.trim().is_empty(), "{} has no title", info.code);
            assert!(
                !info.explanation.trim().is_empty(),
                "{} has no explanation",
                info.code
            );
            assert!(
                info.explanation.contains("Example"),
                "{} explanation should include an example",
                info.code
            );
        }
    }

    #[test]
    fn explanations_follow_the_writing_style() {
        // CLAUDE.md: no em-dashes in docs. `plat explain` output is docs.
        for info in REGISTRY {
            assert!(
                !info.title.contains('\u{2014}'),
                "{} title has an em-dash",
                info.code
            );
            assert!(
                !info.explanation.contains('\u{2014}'),
                "{} explanation has an em-dash",
                info.code
            );
        }
    }

    #[test]
    fn lookup_finds_every_entry_and_nothing_else() {
        for info in REGISTRY {
            assert_eq!(lookup(info.code).map(|i| i.code), Some(info.code));
        }
        assert!(lookup(Code(98)).is_none());
        assert_eq!(
            UNTERMINATED_STRING.info().map(|i| i.title),
            Some("unterminated string literal")
        );
    }
}
