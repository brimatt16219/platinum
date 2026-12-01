# Design decisions

Format: each decision lists the choice, the alternatives considered, and why. Status is `accepted` unless marked otherwise. Add new entries at the bottom; never delete, supersede instead.

## D-01: Niche: an agent-era verified language
**Choice:** small, strictly typed language where contracts and refinements are proven at compile time and effects are capabilities, designed for humans and agents.
**Alternatives:** finance/business DSL; simple-but-safe systems language (Hylo/Vale style); content-addressed distributed language (Unison style).
**Why:** a real, timely gap. Research in 2026 shows LLMs with verifier feedback can produce correct Dafny annotations at very high rates, which means a language built around the generate, check, repair loop has a strong story. Systems and distributed niches are crowded or owned.

## D-02: Staged implementation (interpreter, then VM, then native)
**Alternatives:** spec plus interpreter only; native compiler from day one; transpile to C#, JS, or C.
**Why:** each stage is shippable and teaches one layer. The interpreter doubles as the reference semantics for testing later backends.

## D-03: Compiler written in Rust
**Alternatives:** C#/.NET, OCaml, Zig.
**Why:** strongest compiler ecosystem today (parsers, Z3 bindings, Cranelift, LSP, MCP SDK). Learning Rust's ownership model also informs Platinum's own memory design.

## D-04: Functional-first, pragmatic
**Alternatives:** pure functional; multi-paradigm with OOP; data-oriented procedural.
**Why:** immutable data and ADTs make verification and effect tracking tractable; local `var` and loops keep it approachable.

## D-05: Perceus reference counting
**Alternatives:** tracing GC; mutable value semantics (Hylo); ownership and borrowing (Rust).
**Why:** deterministic, no pauses, no lifetimes for users, and reuse analysis gives in-place performance for functional code. Value semantics means no cycles.

## D-06: Tiered verification (contracts plus refinements, proven by Z3, runtime fallback by explicit opt-in)
**Alternatives:** refinements only; full dependent types; runtime contracts only.
**Why:** expressive enough for real business rules, decidable fragment keeps the solver predictable, gradual so unannotated code still compiles.

## D-07: Effects as capabilities, tail-resumptive only in v1
**Alternatives:** full algebraic effects with resumable handlers; Roc-style platform-provided effects; untracked effects.
**Why:** signatures become honest and testable, supply-chain auditing falls out for free, and without resumptions the implementation is plain dictionary passing. Full algebraic effects remain a possible v2.

## D-08: Errors as values with `?` and structural tag unions
**Alternatives:** errors as an effect; exceptions; Go-style multiple returns.
**Why:** explicit control flow (good for verification and agents), and tag unions remove wrapper-enum boilerplate (borrowed from Roc).
**Note:** the early sketch wrote errors as `Err[OverLimit | Closed]`; the spec simplifies this to `Result[T, OverLimit | Closed]`.

## D-09: Brace syntax with Ruby flavor
**Alternatives:** Python-like indentation; ML/Haskell style; S-expressions; full Ruby `def ... end`.
**Why:** braces are unambiguous, robust to agent patching, and heavily represented in training data. Ruby touches (trailing blocks, `?`/`!` names, interpolation, chaining, paren-free zero-arg calls) keep it joyful. See D-14 for how the name reflects the Rust plus Ruby blend.

## D-10: Bidirectional type checking with traits; signatures required at top level
**Alternatives:** full HM with no traits; structural typing; explicit everywhere.
**Why:** local inference keeps bodies terse; required signatures give good errors, document intent for agents, and anchor refinement checking.

## D-11: Structured concurrency via the `Async` capability
**Alternatives:** actors; async/await; none in v1.
**Why:** no function coloring, no leaked tasks, errors always propagate. Deterministic scheduling in tests.

## D-12: Agent-native tooling from day one
**Choice:** JSON diagnostics with stable codes and fix plans; built-in MCP server; counterexamples on proof failure; content-addressed definition hashes.
**Why:** after Vercel's Zero (2026), JSON diagnostics are table stakes. Counterexamples and MCP are differentiators. Hashing starts as a cache key and grows into semantic diffs and dependency resolution.

## D-13: Numbers: arbitrary-precision `Int`, exact `Decimal` literals, explicit `Float`, opt-in sized ints
**Alternatives:** 64-bit `Int` by default; float-only numbers.
**Why:** no silent overflow, simple SMT encoding, and money is never a float by accident. `1.50` is a `Decimal`; floats need `f`.

## D-14: Name: Platinum, files `.plat`, CLI `plat`
**Why:** Platinum sits between its two parents: Rust is a metal (well, a metal's corrosion) and Ruby is a precious material, and platinum is a precious metal. The language takes from both: Rust's strictness, braces, `Result`/`?`, traits, and its implementation ecosystem; Ruby's blocks, `?`/`!` names, interpolation, chaining, and focus on developer happiness. `.pt` (the chemical symbol) was rejected as a file extension because PyTorch model files use it widely.

## D-15: Blocks are second-class; closures are first-class and carry their capabilities
**Why:** solves effect polymorphism without effect variables (the Effekt approach) and maps directly onto Ruby's block idiom. `each`, `map`, `retry` just work with effectful blocks.

## D-16: Lexer absorbs trailing `?`/`!` into identifiers; resolver fallback for `name?` propagation
**Alternatives:** Zig-style `try` prefix for propagation; disallow `?` in names.
**Why:** keeps both Ruby predicates and Rust-style propagation. The fallback rule is deterministic and documented in `01-lexical.md`. Revisit if it confuses agents in practice (track how often `PT1041` fires on agent-written code).

## D-17: Newline termination is decided in the lexer (Go style)
**Choice:** the lexer emits a `Newline` token only when the previous token can end a statement (identifier, literal, `)`, `]`, `}`, `?`, `return`, `break`, `continue`, `self`, `result`, `true`, `false`) and the next non-blank token is not a binary operator, `.`, `|>`, or `?`. Newlines inside `( )` and `[ ]` are never significant.
**Alternatives:** parser skips newlines wherever an expression is incomplete.
**Why:** keeps the parser's view simple (`Newline` is just a terminator), puts the whole rule in one testable place, and is a proven design (Go, Kotlin, Swift). Clarifies `spec/01-lexical.md`, which did not say which phase owns the rule or how brackets behave.

## D-18: String interpolation lexed as a token stream with a mode stack
**Choice:** `"a #{x} b"` lexes as `StrStart`, `InterpStart`, the tokens of `x`, `InterpEnd`, `StrEnd`. A mode stack handles nested braces and strings inside interpolations.
**Alternatives:** one string token, re-lexed by the parser.
**Why:** exact spans for errors inside interpolations, and the parser parses interpolated expressions with its ordinary expression code.

## D-19: Diagnostic columns count Unicode characters
**Choice:** `line` and `col` are 1-based; `col` counts Unicode scalar values; `offset` is a 0-based UTF-8 byte offset. The LSP converts to UTF-16 at its boundary.
**Alternatives:** byte columns; UTF-16 columns everywhere.
**Why:** columns match what a human sees in an editor, while byte offsets stay exact for edits and fix plans.

## D-20: Sub-ranges within PT0xxx
**Choice:** `PT0001`-`PT0099` lexing, `PT0100`-`PT0999` parsing.
**Why:** lets a code's number say which phase produced it; consistent with the existing `PT0110`.

## D-21: Newline rule amendments: `|` and `->` continue a line; newlines are insignificant in item headers
**Status:** accepted (2026-11-26, proposed in M0 step 6). Amends D-17.
**Problem:** D-17 as written breaks the spec's own examples.
1. Multi-line variant declarations (`spec/03-types.md`, `examples/shapes.plat`) start continuation lines with `|`: after `| Circle(radius: Float)` the line ends in `)`, so D-17 would end the statement before `| Rect(...)`.
2. `examples/bank.plat` (`transfer`) puts `-> Result[...]` on its own line after `)`.
3. Every function with contracts puts clauses and the body brace on their own lines (`examples/bank.plat`, `examples/refund.plat`): `-> Account` NL `ensures ...` NL `{`. After `Account` or after the `ensures` expression, D-17 emits a `Newline`, so the parser sees a terminator inside a function header.
**Choice:**
- (a) Lexer: add `|` and `->` to the continuation tokens (a line starting with either continues the previous line).
- (b) Parser (M1): `Newline` tokens are skipped inside item headers (between `fn` and the body's `{`, between `while`/`for` and the loop body, and before `=` / after `=` in `type` declarations), where a statement cannot end anyway.
**Alternatives:** make `needs`/`requires`/`ensures`/`invariant`/`{` continuation tokens in the lexer. Rejected for `{`: `foo()` NL `{ ... }` would silently become a trailing-block call, changing meaning. Rejected for the clause keywords as unnecessary once (b) exists, since (b) is needed for `{` anyway.
**Why:** (a) is a pure lexer fix that the examples require. (b) keeps the lexer rule simple (Go style) while allowing the brace-on-its-own-line layout the examples use, and limits newline tolerance to places where it cannot change meaning.
**Note (M0 step 10, implementing the lexer side):** two more places follow from (b) and are recorded in `spec/01-lexical.md`: the newline between an attribute line and its item, and newlines inside brace-delimited lists (record literals and types, match arms, field patterns, `trait`/`impl`/`cap` bodies), which the lexer cannot distinguish from blocks. The parser skips `Newline` there too. Seen in `examples/refund.plat` (attributes) and `examples/shapes.plat` (match arms).

## D-22: Number literal details
**Status:** accepted (2026-11-26, proposed in M0 step 7). Clarifies `spec/01-lexical.md`, which lists literal forms by example but leaves edge cases open.
**Choice:**
1. `_` must sit between two digits: `1_000` is valid; `1_`, `1__0`, `0x_FF`, `1.5_` are `PT0005`.
2. An exponent (`e3`, `e-3`, `E+3`) is only allowed on a `Float`, so it needs the `f` suffix: `2.0e-3f`, `1e5f`. `1e5` is `PT0005` (Decimal literals are written out in full).
3. Digits followed directly by `f` are a `Float` even with no decimal point: `1f`.
4. Size suffixes (`i8` to `u64`) apply to decimal, hex, and binary integers (`0xFFu8`, `0b1i8`), but not to decimals (`1.5i32` is `PT0006`). `f` applies only to base-10 numbers (`0b1f` is `PT0006`; in hex, `f` is a digit).
5. Base prefixes are lowercase only (`0x`, `0b`); hex digits may be either case. There is no octal. Leading zeros are allowed (`007` is 7).
6. A `.` starts a fractional part only when a digit follows, so `1..5` and `1.max(2)` keep their `.`. After a `.` token the lexer never reads a fraction, so tuple access `pair.0.1` is `pair . 0 . 1`, not `pair . 0.1`.
**Alternatives:** Rust's rules (trailing `_` allowed, exponent on any float, `0o` octal). Rejected where they add forms without adding clarity; Platinum wants one way to write each number.
**Why:** each rule removes an ambiguity the spec left open, keeps literals readable, and matches what a reader would guess. Rule 6 avoids a known Rust papercut (`t.0.1` needing a space or parentheses).

## D-23: String literal details
**Status:** accepted (2026-11-26, proposed in M0 step 9). Clarifies `spec/01-lexical.md`, which lists the string forms but not their edge cases.
**Choice:**
1. Only triple-quoted strings span lines. An ordinary `"..."` or raw `r"..."` string that reaches the end of its line is `PT0002`, reported at the opening quote.
2. A `#{` inside an ordinary (one-line) string must be closed on the same line (`PT0007`). Inside a triple-quoted string an interpolation may span lines.
3. A triple-quoted string ends at the first `"""`. Inside it, `"` and `""` are ordinary text; a `"` directly before the closing `"""` must be escaped (`\"`).
4. Raw strings are `r`, zero or more `#`, then `"`, and end at `"` followed by the same number of `#`. They have no escapes and no interpolation. There is no raw triple-quoted form in v1.
5. `\u{...}` takes 1 to 6 hex digits naming a Unicode scalar value (no surrogates `D800`-`DFFF`, nothing above `10FFFF`).
6. The lexer validates escapes; the parser decodes them and strips the indentation of triple-quoted strings. String tokens keep their raw source spans.
7. Recovery for the common typo `puts("total: #{n")`: inside a one-line interpolation, a `"` with no `}` later on the line is taken as the end of the string (one `PT0007`, not a cascade).
**Alternatives:** Rust-style multi-line ordinary strings; raw strings spanning lines. Rejected because keeping ordinary and raw strings on one line means a missing quote is reported on the line where it happened, instead of swallowing the rest of the file.
**Why:** one rule for "which strings span lines" (only `"""`), precise error locations, and a token stream the parser can trust even after errors.

## D-24: In a head position, `{` starts the body
**Status:** accepted (2026-11-30, M1 plan choice A; amended the same day). Corrects `spec/02-grammar.md`.
**Problem:** the grammar used `expr` for contract clauses and `handle`. With header newlines skipped (D-21), `ensures result.balance == acct.balance + amt` NL `{` parses as the trailing-block call `amt { ... }`, swallowing the function body. `expr_nb` also did not exclude record literals, so `if c == USD { ... }` was ambiguous.
**Choice:** in `if`, `while`, `for`, `match`, `handle`, `needs`/`requires`/`ensures`/`invariant` clauses, and a return-type `where`, an unparenthesized `{` starts the body: no trailing block and no record literal. Inside `( )`, `[ ]`, or a nested `{ }` the restriction is lifted. One exception: in a `handle` head, `UIDENT {` is a record literal when the brace is followed by `..`, `name:`, or `name,`.
**Alternatives:** no `handle` exception (parenthesize the record). Rejected because it makes the most common test setup noisy.
**Amendment:** the first version also treated `UIDENT {}` as a record. The grammar requires at least one field, so no empty record exists; `{}` there is an empty body.

## D-25: The AST is a `Box` tree
**Status:** accepted (2026-11-30, M1 plan choice B).
**Alternatives:** an arena with `ExprId(u32)`.
**Why:** the most direct form to read and pattern-match, and the AST is short-lived. M2's HIR may use ids, where attaching types to nodes makes them worthwhile.

## D-26: Comments are kept in a side list
**Status:** accepted (2026-11-30, M1 plan choice C).
**Choice:** `Lexed` gains `comments` with spans. The parser ignores them; `plat fmt` reinserts them by position. A comment may move slightly but must never be lost, which a test enforces.
**Alternatives:** a lossless syntax tree. Better fidelity, much larger design; may be revisited for the LSP (M5).

## D-27: The M1 interpreter resolves methods and `name?` at run time
**Status:** accepted (2026-11-30, M1 plan choice D). Temporary: M2 replaces it with static resolution.
**Choice:** `x.f` uses the order in `spec/02-grammar.md`, decided from the runtime value. `name?` means `(name)?` when no `name?` exists and `name` holds a `Result` or `Option`.
**Alternatives:** leave both out of M1. Rejected: `examples/shapes.plat` uses `s.area`.

## D-28: Smaller grammar gaps
**Status:** accepted (2026-11-30, proposed in the M1 plan).
**Choice:**
1. Record construction accepts a leading functional update: `Account { ..acct, balance: x }`. Used in `spec/03-types.md` and `examples/bank.plat`, but missing from the grammar.
2. After a `.`, a keyword is accepted as a name, so `import std.test` and `import std.result` parse.
3. `else` may start a line after the `}` of an `if`; the parser looks past the `Newline`.
4. A `Float` is shown as the shortest text that reads back as the same value, always with a decimal point or exponent: `1.0`, not `1`.
**Alternatives:** rename the modules; require `else` on the same line as `}`, as Go does.
**Why:** 1 and 2 make the spec's own code parse. 3 cannot change meaning, since no statement starts with `else`. 4 is needed for reproducible `foo.stdout` golden tests.

## D-29: Grammar gaps found while writing the AST
**Status:** accepted (2026-11-30, proposed in M1 step 1).
**Choice:**
1. `return`, `break`, and `continue` are expressions of type `Never`, not statements. `spec/06-errors.md` already gives them that type, and `spec/04-effects.md` writes `Ok(v) => return Ok(v)`, which the grammar rejects because a match arm takes an expression.
2. In `type X = ...`, a body with a `|`, or a single constructor with a payload (`type Id = Id(Int)`), declares nominal variants. Anything else is an alias, so `type Money = Decimal` is an alias. The grammar allows both readings.
3. Consequence of 2: `type LoadError = NotFound | Timeout` declares a new nominal type, so a tag union cannot be given a name in v1. `spec/03-types.md` says tag unions are allowed in aliases; that phrase is removed.
4. Number patterns may be negative: `-1 => ...`. The grammar allows only a literal, which has no sign.
**Alternatives:** for 1, require braces (`Ok(v) => { return Ok(v) }`). For 3, a separate keyword for union aliases, which can be added later without breaking code.
**Why:** 1 and 4 match how the spec already writes code. 2 makes one text mean one thing, choosing the reading every example uses.

## D-30: Literal values, triple-quoted strings, and small type and pattern rules
**Status:** accepted (2026-11-30, proposed in M1 step 3).
**Choice:**
1. Triple-quoted strings: (a) if only spaces follow the opening quotes, that line is dropped; (b) if only spaces precede the closing quotes, that line and the newline before it are dropped, so the value does not end in a newline; (c) the whitespace shared by the start of every non-blank line is removed, where the closing quotes' own indentation does not count; (d) blank lines become empty and `
` becomes `
`. This happens before escapes are decoded. The spec says only "leading indentation stripped".
2. A `Decimal` or `Float` literal its type cannot hold is an error (`PT0105`), never rounded to fit, made infinite, or made zero. Ordinary IEEE rounding of a `Float` is fine. Whether a sized integer fits (`300u8`) is a type question, left to M2.
3. `needs` directly after a function type, on the same line, belongs to that type. On a new line it is a clause of the function being declared. Its list ends at a comma not followed by an uppercase name.
4. The patterns `()` and `[..rest]` are allowed. The grammar omitted both by accident.
**Alternatives:** for 1, count the closing quotes' indentation (Java, Swift), which allows a value whose every line is indented. For 1(b), keep the final newline (Java).
**Why:** 1 gives the value most people expect from the layout, the same on every operating system. 2 keeps the promise that a `Decimal` is exact.
**Consequence of 3:** in `(fn() -> A needs Net, Int)`, `Int` is read as a capability, so put a function type with `needs` last.

## D-31: Expression details
**Status:** accepted (2026-11-30, proposed in M1 step 4).
**Choice:**
1. A type on a bar parameter (`|x: Int| ...`) is a single base type: no union and no `where`. Otherwise the closing `|` would read as a union. Use a named type, or the `fn(x: T) -> U { ... }` form, for anything else.
2. A lambda body, and the operands of `return` and `spawn`, extend as far to the right as possible: `|x| x + 1` is a lambda whose body is `x + 1`.
3. `(a,)` is an error, since a tuple has at least two values. A tuple index is plain digits: `pair.0`, not `pair.0x0`.
4. Limits (`PT0103`): 128 levels of parser recursion, and 1000 levels of tree depth, which bounds chains such as `a + a + ...`. The compiler runs on a thread with at least 16 MB of stack; measured use at the limits is up to 4 MB in a debug build.
**Alternatives:** for 1, require parentheses around union types in lambdas, which needs a grouping syntax for types. For 4, grow the stack on demand (the `stacker` crate), an extra dependency.
**Why:** 1 and 2 remove ambiguities in the grammar. 4 turns a possible crash into a diagnostic.

## D-32: Block and statement details
**Status:** accepted (2026-11-30, proposed in M1 step 5).
**Choice:**
1. Newlines and `;` separate statements. Neither discards a value: `{ x; }` has the value `x`, like `{ x }`.
2. A `///` comment that is not directly above a declaration is an ordinary comment.
3. Match arms are separated by `,` or a new line. After a `{ ... }` body neither is needed, and nothing may be attached to that body, so `A => { x } -1 => y` is two arms.
4. A trailing block may follow a name, a field, or a call that has none yet: `f { }`, `x.f { }`, `f(a) { }`. The grammar allowed it after any operand, such as `5 { }`.
5. A `{` may start a line after any head, not only those listed in D-21: also `if`, `match`, and `handle`.
6. A declaration keyword in the first column always starts a declaration, even inside an unfinished one. So neither an `fn` lambda nor a `///` comment inside a body can start in the first column.
**Alternatives:** for 1, Rust's rule that `;` discards the value. Rejected because the grammar treats `;` and a newline as the same token, and a tail expression is always followed by a newline in formatted code.
**Why:** 1 to 5 resolve cases the grammar leaves open or ambiguous. 6 is what makes error recovery reliable, and formatted code is never affected.

## D-33: Doc comments and attributes on methods and operations
**Status:** accepted (2026-11-30, proposed in M1 step 6).
**Problem:** the grammar allows attributes and doc comments only on top-level declarations. So a `///` above a method or a capability operation is an ordinary comment (D-32), which `plat doc` could never show, and `#[runtime_check]` (`spec/05-verification.md`, "on a function") cannot be written on a method.
**Choice:** members of `trait`, `impl`, and `cap` bodies accept doc comments and attributes, like top-level declarations.
**Alternatives:** keep them top-level only, which is simpler but leaves methods undocumented.

## D-34: Formatter rules
**Status:** accepted (2026-11-30, M1 step 8). Resolves Q-05.
**Choice:**
1. Lists, arguments, records, chains, operators, variants, `if`, `match`, and blocks stay on one line if the author wrote them on one line and they fit. Otherwise every element gets its own line. So there is one way to write something on one line and one way to split it, and the author may choose to split.
2. 100 columns, two-space indent, a trailing comma in every multi-line list and after every match arm, at most one blank line in a row. Comments do not count towards the width.
3. A single `needs` may stay on the header's line. Any `requires` or `ensures`, or a header that was split or does not fit, puts each clause and the `{` on its own line. A return type that does not fit goes on its own line before the parameters are split.
4. Split expressions break before operators and before each `.`. An `invariant` always has its own line, and then so does the `{`.
5. Literals and interpolated strings are copied as written. Attributes go on lines of their own. Statements in a split block are not joined with `;`, except where the next line would otherwise continue the statement (`a;` before a lambda `|x| x`).
6. Line endings become `\n`. Comments inside an expression move above the statement.
7. The result is parsed and compared with the original, comments included. If anything differs, the file is left alone and the problem is reported as a bug.
**Alternatives:** let the width alone decide (joins what the author split); always split clauses.
**Why:** 1 keeps the author's sense of what belongs together, and still leaves one style for agents to produce. 7 means a formatter bug can be annoying but not harmful.

## D-35: Runtime values in the interpreter
**Status:** accepted (2026-11-30, proposed in M1 step 9).
**Choice:**
1. Names in the AST are shared strings, and functions, lambdas, and trailing blocks are behind an `Rc`, so that values can hold their own code. Amends D-25 in those places only.
2. Comparing values of different types is an error while running (there are no implicit conversions), and so is comparing functions. The type checker takes this over in M2. Lists and tuples are ordered by their first difference. Records and variants have no order until `derive(Ord)` exists.
3. `"#{x}"` and `puts` show a string as its text, and a number without its suffix. Anything inside a list, tuple, record, or variant appears in Platinum syntax: `["a", "b"]`, `[1.0f]`. Until traits are checked (M2), every value can be shown.
4. A name may be declared again in the same scope (`let x = f(x)`), and the new variable hides the old one.
5. Dropping, comparing, and showing a value never recurse, so a linked list of a million cells is fine.
**Alternatives:** for 3, show nested strings without quotes, which makes `["a, b"]` and `["a", "b"]` look the same. For 4, forbid it, as Java and C# do.
**Why:** 3 is unambiguous. 4 suits a language of immutable values, where naming each step is common.

## D-36: Evaluation details
**Status:** accepted (2026-11-30, proposed in M1 step 10).
**Choice:**
1. Mistakes that M2 will find before running have PT1xxx codes already when M1 finds them while running.
2. Operands, arguments, and elements are evaluated from left to right. In an assignment: the indexes in the place, then the value, and only then the variable is read and changed.
3. An `if` without `else` has the value `()`.
4. `Decimal` arithmetic is exact or fails: too many digits are `PT4004`, and a quotient without an exact form is `PT1210`. Sums and products keep their digits (`1.50 + 1.50` is `3.00`), and a quotient has as few as possible (`10.00 / 4` is `2.5`).
5. A constant is computed when it is first needed, so declarations can be in any order.
6. A range is of `Int`. A `for` loop visits its list as it was when the loop began.
7. At most 40,000 evaluations may be nested (`PT4006`), which allows several thousand ordinary calls. The interpreter runs on a thread that reserves 1 GB of stack, since an evaluation takes up to 11 KB in a debug build.
**Alternatives:** for 4, round to 28 digits as the library does, which is silent damage. For 7, an evaluator with its own stack, which is what the VM (M6) will be.

## D-37: A line that starts with `-` and no space
**Status:** accepted (2026-11-30, proposed in M1 step 10). Amends D-17.
**Problem:** D-17 lets a line that starts with a binary operator continue the previous one, and `-` is one. So this is a subtraction, and fails with a confusing message:

```platinum
if n > 0 { return n }
-1
```

It happened in this project's own tests.
**Choice:** at the start of a line, `-` directly followed by its operand starts a new statement (`-1`, `-x`), and `-` followed by a space continues the previous one (`- tax`). The formatter already writes them that way.
**Alternatives:** keep D-17, which is simpler but surprising here. Swift uses spacing in the same way, for all operators.
**Consequence:** code that continues a line with `-x` would change meaning silently. The formatter never writes that.

## D-38: Closures, blocks, and methods at run time
**Status:** proposed (M1 step 11).
**Choice:**
1. `return` and `?` inside a trailing block leave the function that the block is written in, and with it the function that calls the block. Inside a closure they leave the closure.
2. `break` and `continue` inside a trailing block need a loop in the same block (`PT1005`).
3. A trailing block goes to the first `block(...)` parameter that has no argument (`PT1002` if there is none). A closure or a function may be given as an ordinary argument instead. A block gets exactly as many arguments as it has parameters.
4. A block parameter can only be called (`PT2011`). Not stored, returned, passed on, or used in a closure. To pass it on, wrap it: `other { f() }`.
5. An uppercase name that nothing declares is a tag, with any payload. So a misspelled constructor is not found until M2.
6. Constructors are functions: `xs.map(Some)`. Their fields can be given by name.
7. `x |> y.f(a)` means `y.f(x, a)`, like `x |> f(a)`.
8. `place.f!` has the value `()`. Its indexes are evaluated once, and the variable is read after the arguments, as in D-36. Without a block, the method is the only owner of the old value, so it can change it in place. The price: if such a method panics, the place holds `()` afterwards, which only the REPL can show.
9. A value that fits no arm of a `match`, or not the pattern of a `let`, is `PT1101`, the code that M2 reports before running. Wrong fields in a record literal are `PT1006`, and an unknown field or method is `PT1007`.
10. Operators (`Add`, `Sub`, `Mul`, `Div`, `Neg`, `Index`) and interpolation (`Show`) use a program's own `impl` for records and variants. `==` compares by structure, and a tag is never equal to a variant of a declared type. User-defined `Eq` and `Ord` wait for M2, and capabilities for M3.

**Alternatives:** for 1, `return` could leave only the block, as in Rust closures, but then a block would not be the plain piece of its function that `total += x` suggests. Ruby blocks and Kotlin's inline lambdas choose as here. For 2, `break` could end the call that the block was passed to, as in Ruby. It can be added later. For 4, passing a block on directly is also safe, and can be added later too. For 8, keeping a copy would make every in-place change a copy.

## Open questions (to decide during implementation)

- **Q-01 (M6):** stack vs register bytecode.
- **Q-02 (M6/M7):** thread-safe refcounts (atomic everywhere vs per-task heaps with copy on send).
- **Q-03 (M2):** module system details: one module per file? visibility beyond `pub`? package manifest `plat.toml` format.
- **Q-04 (M4):** arbitrary-precision `Decimal` (replace `rust_decimal`) and how scale appears in refinements.
- **Q-05:** resolved by D-34.
- **Q-06:** generic capabilities (e.g. `cap Store[K, V]`), useful but adds complexity.
