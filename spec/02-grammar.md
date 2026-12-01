# 02. Grammar

Notation: EBNF. `{ x }` zero or more, `[ x ]` optional, `( a | b )` choice, `"x"` terminal. `LIDENT` and `UIDENT` are lower and upper identifiers (see `01-lexical.md`). `NL` is a statement-terminating newline or `;`.

## Items

```ebnf
program       = { item } ;

item          = { attribute } ( import_decl
              | [ "pub" ] ( fn_decl | type_decl | trait_decl | impl_decl | cap_decl | const_decl )
              | test_decl ) ;

attribute     = "#[" LIDENT [ "(" attr_arg { "," attr_arg } ")" ] "]" ;   (* #[derive(Eq, Show)], #[runtime_check], #[measure] *)
attr_arg      = LIDENT | UIDENT | literal ;

import_decl   = "import" module_path [ "as" LIDENT ] [ "{" import_list "}" ] NL ;
module_path   = LIDENT { "." name } ;
name          = LIDENT | keyword ;                      (* after a `.`, a keyword is an ordinary name: `std.test` (D-28) *)
import_list   = ( LIDENT | UIDENT ) { "," ( LIDENT | UIDENT ) } [ "," ] ;

const_decl    = "const" UIDENT ":" type "=" expr NL ;

fn_decl       = "fn" LIDENT [ generics ] "(" [ params ] ")" [ "->" type ]
                { clause } block ;
generics      = "[" generic { "," generic } [ "," ] "]" ;
generic       = UIDENT [ ":" UIDENT { "+" UIDENT } ] ;
params        = param { "," param } [ "," ] ;
param         = ( "self" | LIDENT ":" type ) ;
clause        = "needs" cap_list
              | "requires" expr_nb
              | "ensures" expr_nb ;
cap_list      = UIDENT { "," UIDENT } ;

type_decl     = [ "opaque" ] "type" UIDENT [ generics ] "=" type_body NL ;
type_body     = record_body
              | [ "|" ] variant { "|" variant }                 (* only with a "|", or one variant with a payload (D-29) *)
              | type ;                                          (* anything else is an alias *)
record_body   = "{" field { "," field } [ "," ] "}" ;
field         = LIDENT ":" type ;
variant       = UIDENT [ "(" variant_fields ")" ] ;
variant_fields= ( field | type ) { "," ( field | type ) } [ "," ] ;

trait_decl    = "trait" UIDENT [ generics ] "{" { { attribute } fn_sig NL } "}" ;   (* members also take doc comments (D-33) *)
fn_sig        = "fn" LIDENT [ generics ] "(" [ params ] ")" [ "->" type ] { clause } [ block ] ;
impl_decl     = "impl" [ generics ] UIDENT [ type_args ] "for" type "{" { { attribute } fn_decl } "}"
              | "impl" [ generics ] type "{" { { attribute } [ "pub" ] fn_decl } "}" ;   (* inherent methods *)

cap_decl      = "cap" UIDENT "{" { { attribute } fn_sig NL } "}" ;

test_decl     = "test" STRING block ;
```

## Types

```ebnf
type          = union_type [ "where" expr ] ;
union_type    = base_type { "|" base_type } ;          (* only valid where a tag union is allowed, see 06-errors.md *)
base_type     = UIDENT [ type_args ]                    (* Int, List[T], Result[T, E] *)
              | UIDENT "(" variant_fields ")"           (* inline tag with payload: Timeout(after: Int) *)
              | "(" ")"                                 (* Unit *)
              | "(" type "," type { "," type } ")"      (* tuple *)
              | record_body                             (* anonymous record type *)
              | "fn" "(" [ type { "," type } ] ")" "->" type [ "needs" cap_list ]   (* "needs" on the same line (D-30) *)
              | "block" "(" [ type { "," type } ] ")" "->" type ;   (* parameter position only *)
type_args     = "[" type { "," type } [ "," ] "]" ;
```

A `needs` on the same line as a function type belongs to that type; on a new line it is a clause of the function being declared. A capability list ends at a comma that is not followed by an uppercase name, so `f: fn() -> A needs Net, b: Int` is two parameters. In `(fn() -> A needs Net, Int)`, `Int` is read as a capability, so put a function type with `needs` last (DECISIONS D-30).

## Statements and blocks

```ebnf
block         = "{" { stmt } [ expr ] "}" ;           (* value of a block is its final expression, else Unit *)
stmt          = "let" pattern [ ":" type ] "=" expr NL
              | "var" LIDENT [ ":" type ] "=" expr NL
              | place assign_op expr NL
              | "while" expr_nb { "invariant" expr_nb } block
              | "for" pattern "in" expr_nb { "invariant" expr_nb } block
              | "assert" expr [ "," STRING ] NL
              | expr NL ;
assign_op     = "=" | "+=" | "-=" | "*=" | "/=" ;
place         = LIDENT { "." LIDENT | "[" expr "]" } ;
```

`expr_nb` ("no block") is an expression in which a trailing block is not allowed at the top level. An unparenthesized record literal is not allowed there either, so `if c == USD { ... }` reads `{` as the body. It is used in `if`, `while`, `for`, `match`, and `handle` heads, in contract clauses and loop invariants, and for a `where` predicate in a return type (DECISIONS D-24), so that `if ready { ... }` parses the `{` as the body, not as a block argument to `ready`. Parenthesize to pass a block in a head: `if (xs.any? { |x| x > 3 }) { ... }`. One exception: in a `handle` head, `UIDENT {` followed by `..`, `name:`, or `name,` is a record literal, so `handle Gateway with FakeGateway { up?: true } { ... }` works without parentheses.

## Expressions

```ebnf
expr          = pratt_expr ;                           (* see precedence table *)

primary       = literal
              | LIDENT | UIDENT
              | "self" | "result"
              | "(" expr ")"
              | "(" expr "," expr { "," expr } ")"      (* tuple *)
              | "[" [ expr { "," expr } [ "," ] ] "]"   (* list literal *)
              | UIDENT "{" [ ".." expr "," ] field_init { "," field_init } [ "," ] "}"   (* record construction; `..expr` copies the remaining fields *)
              | block
              | if_expr | match_expr
              | lambda
              | handle_expr | scope_expr
              | "spawn" expr
              | "return" [ expr ] | "break" | "continue" ;   (* type Never, D-29 *)

field_init    = LIDENT [ ":" expr ] ;                  (* `{ cents }` shorthand for `{ cents: cents }` *)

if_expr       = "if" expr_nb block [ "else" ( if_expr | block ) ] ;   (* a newline may precede "else" (D-28) *)
match_expr    = "match" expr_nb "{" { arm } "}" ;
arm           = pattern [ "if" expr ] "=>" ( expr | block ) [ "," ] ;   (* arms are separated by "," or NL; after a block body neither is needed (D-32) *)

lambda        = "|" [ lparams ] "|" expr               (* first-class closure *)
              | "fn" "(" [ params ] ")" [ "->" type ] block ;
block_arg     = "{" "|" [ lparams ] "|" { stmt } [ expr ] "}"   (* trailing block (second-class) *)
              | "{" { stmt } [ expr ] "}" ;            (* zero-param trailing block *)
lparams       = LIDENT [ ":" base_type ] { "," LIDENT [ ":" base_type ] } ;   (* no union or "where": the closing "|" would be ambiguous (D-31) *)

handle_expr   = "handle" UIDENT "with" expr_nb block ;
scope_expr    = "scope" block ;

postfix       = primary { call_suffix | "." name [ call_suffix ] | "." INT | "[" expr "]" | "?" } ;
call_suffix   = "(" [ args ] ")" [ block_arg ]
              | block_arg ;                            (* `xs.each { |x| ... }` with no parens; only after a name, field, or call (D-32) *)
args          = arg { "," arg } [ "," ] ;
arg           = [ LIDENT ":" ] expr ;                  (* named arguments allowed *)
```

### Precedence (lowest to highest)

| Level | Operators | Associativity |
|---|---|---|
| 1 | `=>` (implication, contracts only) | right |
| 2 | `\|\|` | left |
| 3 | `&&` | left |
| 4 | `==` `!=` `<` `<=` `>` `>=` | non-associative |
| 5 | `..` `..=` | non-associative |
| 6 | `\|>` | left |
| 7 | `+` `-` | left |
| 8 | `*` `/` `%` | left |
| 9 | prefix `-` `!` | prefix |
| 10 | postfix: call, `.field`, `.method`, `[i]`, `?` | left |

`=>` as an operator is only legal inside `requires`, `ensures`, `invariant`, `assert`, and `where` predicates (diagnostic `PT0110` elsewhere). In match arms `=>` is punctuation.

Chaining a non-associative operator (`a < b < c`, `1..5..10`) is an error (`PT0107`). A lambda body, and the operand of `return` or `spawn`, extend as far to the right as possible: `|x| x + 1` is a lambda whose body is `x + 1`. `(a,)` is an error, since a tuple has at least two values, and a tuple index is plain digits (DECISIONS D-31).

Limits (`PT0103`, DECISIONS D-31): 128 levels of nesting, and a tree depth of 1000, which bounds chains such as `a + a + ...`.

### Evaluation

(DECISIONS D-36.) Operands, arguments, and elements are evaluated from left to right. `&&`, `||`, and `=>` evaluate the right side only if it matters. In an assignment, the indexes in the place come first, then the value, and only then is the variable read and changed. An `if` without `else` has the value `()`. A `for` loop visits its list as it was when the loop began, and a range is of `Int`. A constant is computed when it is first needed. The reference interpreter allows 40,000 nested evaluations (`PT4006`).

## Patterns

```ebnf
pattern       = "_"
              | LIDENT                                  (* binding *)
              | pat_literal
              | UIDENT [ "(" pattern { "," pattern } ")" ]          (* constructor / tag *)
              | UIDENT "{" ( field_pat { "," field_pat } [ "," ".." ] | ".." ) "}"
              | "(" ")"                                 (* unit *)
              | "(" pattern "," pattern { "," pattern } ")"
              | "[" [ pattern { "," pattern } [ "," ".." LIDENT ] | ".." LIDENT ] "]"
              | pattern "|" pattern                     (* or-pattern *)
              | pat_literal ( ".." | "..=" ) pat_literal ;   (* range *)
pat_literal   = literal | "-" number ;                  (* number: an integer, decimal, or float literal (D-29) *)
field_pat     = LIDENT [ ":" pattern ] ;
```

## Method call sugar (uniform function call syntax)

`x.f(a, b)` resolves to, in order:
1. a field `f` of `x` (then called if it is a function value),
2. a method `f` in an inherent `impl` for the type of `x`,
3. a trait method `f` implemented for the type of `x`,
4. a function `f` in scope whose first parameter accepts the type of `x` (so `x.f(a)` is `f(x, a)`).

A zero-argument call may omit parentheses: `invoices.sum` is `sum(invoices)`. If a field and a method share a name, the field wins and lint `PT1042` warns.
