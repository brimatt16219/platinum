# M1 plan: Parser and tree-walking interpreter (untyped)

Status: approved (2026-11-30). Choices A to D resolved with option 1 in each case (DECISIONS D-24 to D-27). The other grammar gaps (problems 4, 5, 6, 8) were accepted as D-28.

## Goal (from ROADMAP.md)

A full recursive-descent parser with Pratt expressions and error recovery, an AST pretty printer, a minimal `plat fmt`, an interpreter, `plat run`, and `plat repl`. Effects are not checked yet: built-in capability operations simply work.

**Done when:**
- `examples/hello.plat` and `examples/shapes.plat` run.
- The parser reports multiple errors in one file.
- `fmt` is idempotent on all examples.

## Concepts this milestone teaches

1. **Grammars and recursive descent:** one function per grammar rule.
2. **Pratt parsing:** one loop plus a binding-power table replaces ten precedence-level functions.
3. **ASTs:** modelling syntax with enums, and why every node has a span.
4. **Error recovery:** skip to a safe point, leave an error node, continue.
5. **Environments and closures:** how names find values, and what a closure captures.
6. **Evaluation and control flow:** how `return`, `break`, and `?` unwind a recursive evaluator.

## Problems found while checking the grammar against the examples

Each was checked against `spec/` and `examples/`. They need a spec fix, so they become proposed DECISIONS entries with the step that implements them.

1. **Clauses swallow the function body.** The grammar says `"ensures" expr`. With newlines skipped in headers (D-21), `ensures result.balance == acct.balance + amt` followed by `{` parses as the trailing-block call `amt { ... }`. Clauses, loop invariants, and a `where` in a return type all need `expr_nb`. (Choice A.)
2. **`handle` heads are ambiguous.** `handle Gateway with StripeGateway.new(key) { run_app() }` parses the body as a block argument. But `expr_nb` alone would reject `FakeGateway { up?: true } { ... }`. (Choice A.)
3. **`expr_nb` does not exclude record literals.** `if c == USD { ... }` would parse `USD { ... }` as record construction. (Choice A.)
4. **Functional update is missing.** `Account { ..acct, balance: x }` is used in `spec/03-types.md` and `bank.plat`; the grammar's `field_init` has no `..expr`. Add it as an optional first element.
5. **Keywords block module names.** `std.test` and `std.result` (`spec/10-stdlib.md`) lex as keywords. Proposed: after a `.`, the parser accepts a keyword as a name.
6. **`else` on its own line.** `}` NL `else` gets a `Newline`. Proposed: the parser looks past a `Newline` for `else`. No meaning can change, since a statement cannot start with `else`.
7. **Comments are discarded by the lexer**, so `plat fmt` would delete them. (Choice C.)
8. **How a `Float` is displayed** is unspecified, and `shapes.plat` prints floats. Proposed: the shortest text that reads back as the same value, always with a decimal point (`1.0`, not `1`).

## Steps, each reviewable on its own

0. **Fix the M0 defects** (see `notes/M0-retro.md`): validate exponent underscores; make a closer pop to its matching opener. Add a test that expected newlines *survive* a mistake on an earlier line.
1. **AST** (`plat-syntax/src/ast.rs`): items, types, statements, expressions, patterns, all with spans and an `Error` variant.
2. **Parser core** (`parser.rs`): token cursor, `expect`, PT0100 range codes, recovery, nesting-depth limit (deep nesting must be a diagnostic, not a stack overflow).
3. **Types and patterns.**
4. **Pratt expressions:** operators, calls, fields, indexing, `?`, pipes, lambdas, literals with computed values.
5. **Blocks, `if`, `match`, loops, trailing blocks, statements.**
6. **Items:** functions with clauses, types, traits, impls, caps, consts, imports, tests. All examples parse.
7. **AST printer and parser golden tests** (`tests/ui/parse/`): one test per PT01xx code, plus several errors in one file. `plat check` now parses, on a thread with at least 16 MB of stack (D-31).
8. **`plat fmt`**, minimal and idempotent on all examples (settles Q-05: proposed 100 columns, two-space indent, trailing commas in multi-line lists).
9. **Interpreter values and environments** (`plat-interp`): `Rc`-based values per `spec/07-memory.md`.
10. **Evaluate expressions, statements, and functions**, with PT4xxx panics that carry spans, and a call-depth limit so infinite recursion panics cleanly.
11. **Closures, trailing blocks, records, variants, `match`, methods, `?`.** Blocks can assign the caller's `var`s; closures capture by value.
12. **Built-ins:** `puts` and the list and string methods the examples use.
13. **`plat run` and `plat repl`**, with `foo.stdout` golden tests.
14. **Docs and `notes/M1-retro.md`.**

Contracts, `needs`, `requires`, and refinements are parsed and kept in the AST but not enforced until M3 and M4. `handle`, `scope`, and `spawn` parse in M1; `handle` runs in M3 and concurrency in M7.

## Key design choices

The options as presented (option 1 was chosen for each):

**A. What does `{` mean after an expression in a head position?** Heads are `if`, `while`, `for`, `match`, `handle`, clauses, `invariant`, and a return-type `where`.
- *Option 1 (recommended):* in a head, `{` always starts the body: no trailing blocks and no record literals unless parenthesized (Rust's rule). One exception: in a `handle` head, `UpperIdent {` is a record literal when `..`, `name:`, or `name,` follows the brace (a `}` case was dropped, see D-24). This keeps every existing example valid.
- *Option 2:* the same with no exception. `handle` would need `with (FakeGateway { up?: true })`, and the examples and spec 04 change. Simpler rule, noisier code.

**B. How is the AST stored?**
- *Option 1 (recommended): a `Box` tree.* `Binary { lhs: Box<Expr>, rhs: Box<Expr> }`. Most direct to read and pattern-match, and good ownership practice. M2's HIR can use ids.
- *Option 2: an arena with `ExprId(u32)`.* Faster, and later phases can attach data by id, but every access goes through the arena.

**C. How do comments survive `plat fmt`?**
- *Option 1 (recommended): a side list.* `Lexed` gains `comments: Vec<Comment>` with spans. The parser never sees them; the formatter reinserts them by position. May move unusual comments slightly, but must never lose one (a test counts them).
- *Option 2: a lossless syntax tree* (as in rust-analyzer). Perfect fidelity and useful for an LSP, but a much larger design.

**D. How does the untyped interpreter resolve `x.f` and `name?`?** The spec's rules need types (field, inherent method, trait method, then function; and `name?` falls back to `(name)?` only for `Result`/`Option`). M1 has none.
- *Option 1 (recommended): decide at run time from the value.* Same order as the spec, and `name?` falls back when `name` holds a `Result` or `Option`. M2 replaces this with static resolution, and tests keep the two in agreement. A function that only M2 could reject, such as a fourth-rule call whose argument has the wrong type, fails later inside the function instead.
- *Option 2: leave method-call sugar and the fallback out of M1.* Simpler, but `shapes.plat` uses `s.area`, so the acceptance criteria could not be met.
