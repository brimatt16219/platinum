//! # The AST: a program as a tree
//!
//! The lexer produces a flat list of tokens. The parser turns that list into
//! an **abstract syntax tree**, where nesting shows structure: in
//! `a + b * c`, the `*` node sits inside the `+` node, so nothing later needs
//! to know about precedence.
//!
//! ```text
//!        Binary(+)
//!        /       \
//!    Name(a)   Binary(*)
//!              /       \
//!          Name(b)   Name(c)
//! ```
//!
//! ## Reading the types
//!
//! Most syntax comes as a pair: a struct with a `span` (`Expr`) and an enum
//! saying which form it is (`ExprKind`). Rust enums can carry data, so each
//! variant holds exactly the parts that form has, and `match` makes the
//! compiler check that every form is handled. In C# or Java this would be a
//! sealed class hierarchy with a visitor.
//!
//! **Why `Box`?** An `Expr` can contain an `Expr`. Stored inline, its size
//! would be infinite. A `Box` is an owning pointer, which has a fixed size, so
//! it breaks the cycle (DECISIONS D-25). `Vec` breaks it for the same reason.
//!
//! ## Principles
//!
//! - **Record what was written, not what it means.** `x.f` is a `Field`
//!   whether it turns out to be a field or a zero-argument call, and `name?`
//!   is a `Name`. Deciding needs scopes and types (DECISIONS D-27).
//! - **Errors have a place in the tree.** Each kind has an `Error` variant, so
//!   one mistake does not discard the code around it. A diagnostic has always
//!   been reported already; later phases skip these nodes silently.
//! - **Literals hold values; spans hold spelling.** `0xFF` is stored as 255.
//!   The formatter copies the original text through the span.
//! - **Contracts are parsed but not checked** until M3 and M4.
//! - **Code that becomes a value is shared.** Functions, lambdas, and trailing
//!   blocks are behind an `Rc`, so that a closure can keep its own code alive
//!   (DECISIONS D-35).
//!
//! ## Depth
//!
//! Dropping, printing, or evaluating a tree recurses once per level. A long
//! chain such as `1 + 1 + 1 + ...` is *deep* even though a Pratt parser builds
//! it in a loop, so the parser must limit tree depth, not only its own
//! recursion. Otherwise a generated file could overflow the stack.

use std::borrow::Borrow;
use std::fmt;
use std::ops::Deref;
use std::rc::Rc;

use num_bigint::BigInt;
use plat_diag::Span;
use rust_decimal::Decimal;

use crate::token::IntSuffix;

/// The text of a name. Copying it only increments a counter, which matters
/// because the interpreter copies names all the time.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Name(Rc<str>);

impl Name {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for Name {
    fn from(text: &str) -> Name {
        Name(text.into())
    }
}

/// Lets a `Name` be used wherever a `&str` is expected.
impl Deref for Name {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

/// Lets a map with `Name` keys be searched with a `&str`.
impl Borrow<str> for Name {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

/// A name as written, including any `?` or `!` suffix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ident {
    pub name: Name,
    pub span: Span,
}

impl Ident {
    pub fn new(name: impl Into<Name>, span: Span) -> Ident {
        Ident {
            name: name.into(),
            span,
        }
    }
}

/// One source file.
#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub items: Vec<Item>,
    pub span: Span,
}

// --- Items -----------------------------------------------------------------

/// A top-level declaration.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Spans of the `///` lines directly above the item.
    pub docs: Vec<Span>,
    pub attributes: Vec<Attribute>,
    pub is_pub: bool,
    pub kind: ItemKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ItemKind {
    Import(Import),
    Fn(Rc<FnDecl>),
    Type(TypeDecl),
    Trait(TraitDecl),
    Impl(ImplDecl),
    Cap(CapDecl),
    Const(ConstDecl),
    Test(TestDecl),
    Error,
}

/// `#[derive(Eq, Show)]`
#[derive(Debug, Clone, PartialEq)]
pub struct Attribute {
    pub name: Ident,
    pub args: Vec<AttrArg>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AttrArg {
    Name(Ident),
    Literal(Literal, Span),
}

/// `import std.list as l { map, filter }`
#[derive(Debug, Clone, PartialEq)]
pub struct Import {
    pub path: Vec<Ident>,
    pub alias: Option<Ident>,
    pub names: Vec<Ident>,
}

/// A function. Also used for trait and capability operations, where `body` is
/// `None` unless there is a default.
#[derive(Debug, Clone, PartialEq)]
pub struct FnDecl {
    pub name: Ident,
    pub generics: Vec<Generic>,
    pub params: Vec<Param>,
    pub ret: Option<Type>,
    /// In source order, so the formatter never has to move them.
    pub clauses: Vec<Clause>,
    pub body: Option<Block>,
    pub span: Span,
}

/// `T` or `T: Ord + Show`
#[derive(Debug, Clone, PartialEq)]
pub struct Generic {
    pub name: Ident,
    pub bounds: Vec<Ident>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Param {
    SelfParam(Span),
    Named { name: Ident, ty: Type },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Clause {
    pub kind: ClauseKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClauseKind {
    Needs(Vec<Ident>),
    Requires(Expr),
    Ensures(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypeDecl {
    pub is_opaque: bool,
    pub name: Ident,
    pub generics: Vec<Generic>,
    pub body: TypeBody,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypeBody {
    /// `{ cents: Int, ccy: Currency }`
    Record(Vec<FieldDecl>),
    /// `Circle(radius: Float) | Rect(w: Float, h: Float)`
    Variants(Vec<Variant>),
    /// `Int where self >= 0`
    Alias(Type),
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldDecl {
    pub name: Ident,
    pub ty: Type,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    pub name: Ident,
    pub fields: Vec<VariantField>,
    pub span: Span,
}

/// `radius: Float`, or just `Float`.
#[derive(Debug, Clone, PartialEq)]
pub struct VariantField {
    pub name: Option<Ident>,
    pub ty: Type,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TraitDecl {
    pub name: Ident,
    pub generics: Vec<Generic>,
    pub methods: Vec<Method>,
}

/// `impl Show for Money { ... }`, or inherent methods when `target` is `None`.
#[derive(Debug, Clone, PartialEq)]
pub struct ImplDecl {
    pub generics: Vec<Generic>,
    /// The trait or capability being implemented.
    pub target: Option<TraitRef>,
    pub for_type: Type,
    pub methods: Vec<Method>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TraitRef {
    pub name: Ident,
    pub args: Vec<Type>,
}

/// A function inside a `trait`, `impl`, or `cap`. Like an item, it can have
/// docs and attributes (DECISIONS D-33).
#[derive(Debug, Clone, PartialEq)]
pub struct Method {
    pub docs: Vec<Span>,
    pub attributes: Vec<Attribute>,
    /// Only inside an `impl`.
    pub is_pub: bool,
    pub decl: Rc<FnDecl>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CapDecl {
    pub name: Ident,
    pub operations: Vec<Method>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConstDecl {
    pub name: Ident,
    pub ty: Type,
    pub value: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TestDecl {
    pub name: String,
    pub body: Block,
}

// --- Types -----------------------------------------------------------------

/// A type as written in source. (The type checker's own representation, in
/// M2, is separate.)
#[derive(Debug, Clone, PartialEq)]
pub struct Type {
    pub kind: TypeKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypeKind {
    /// `Int`, `List[T]`, or a tag without a payload such as `NotFound`.
    Named {
        name: Ident,
        args: Vec<Type>,
    },
    /// An inline tag with a payload: `Timeout(after: Int)`
    Tag {
        name: Ident,
        fields: Vec<VariantField>,
    },
    /// `()`
    Unit,
    Tuple(Vec<Type>),
    Record(Vec<FieldDecl>),
    /// `fn(A, B) -> C needs Net`
    Fn {
        params: Vec<Type>,
        ret: Box<Type>,
        needs: Vec<Ident>,
    },
    /// `block(A) -> B`, a second-class block parameter.
    Block {
        params: Vec<Type>,
        ret: Box<Type>,
    },
    /// `NotFound | Timeout(after: Int)`
    Union(Vec<Type>),
    /// `Int where self > 0`
    Refined {
        base: Box<Type>,
        predicate: Box<Expr>,
    },
    Error,
}

// --- Blocks and statements ---------------------------------------------------

/// `{ stmts; tail }`. The block's value is `tail`, or `()` without one.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub tail: Option<Box<Expr>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StmtKind {
    Let {
        pattern: Pattern,
        ty: Option<Type>,
        value: Expr,
    },
    Var {
        name: Ident,
        ty: Option<Type>,
        value: Expr,
    },
    Assign {
        place: Place,
        op: AssignOp,
        value: Expr,
    },
    While {
        cond: Expr,
        invariants: Vec<Expr>,
        body: Block,
    },
    For {
        pattern: Pattern,
        iter: Expr,
        invariants: Vec<Expr>,
        body: Block,
    },
    Assert {
        cond: Expr,
        message: Option<String>,
    },
    Expr(Expr),
    Error,
}

/// Something assignable: a `var` followed by fields and indexes, such as
/// `accts[i].balance`.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub root: Ident,
    pub path: Vec<PlaceStep>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlaceStep {
    Field(Ident),
    Index(Expr),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Set,
    Add,
    Sub,
    Mul,
    Div,
}

// --- Expressions -------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

impl Expr {
    pub fn new(kind: ExprKind, span: Span) -> Expr {
        Expr { kind, span }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    // Leaves.
    Literal(Literal),
    /// A string with interpolations.
    Interpolated(Vec<StrPart>),
    /// `total`, `empty?`
    Name(Name),
    /// `USD`, `Some`, `Gateway`: a constructor, tag, type, or capability.
    UpperName(Name),
    SelfValue,
    /// `result`, inside `ensures`.
    ResultValue,

    // Operators.
    Unary {
        op: UnaryOp,
        operand: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    /// Postfix `?`.
    Try(Box<Expr>),
    /// Kept because parentheses matter to the formatter and in heads (D-24).
    Paren(Box<Expr>),

    // Access and calls.
    /// `x.f` with no arguments: a field or a zero-argument call.
    Field {
        base: Box<Expr>,
        name: Ident,
    },
    /// `pair.0`
    TupleField {
        base: Box<Expr>,
        index: u32,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    /// `f(a) { |x| ... }`
    Call {
        callee: Box<Expr>,
        args: Vec<Arg>,
        block: Option<Rc<BlockArg>>,
    },
    /// `x.f(a) { |x| ... }`
    MethodCall {
        receiver: Box<Expr>,
        name: Ident,
        args: Vec<Arg>,
        block: Option<Rc<BlockArg>>,
    },

    // Construction.
    List(Vec<Expr>),
    Tuple(Vec<Expr>),
    /// `Account { ..acct, balance: 0 }`
    Record {
        name: Ident,
        update: Option<Box<Expr>>,
        fields: Vec<FieldInit>,
    },
    Lambda(Rc<Lambda>),

    // Control flow.
    Block(Block),
    /// One branch for the `if` and one for each `else if`, in order.
    If {
        branches: Vec<IfBranch>,
        otherwise: Option<Block>,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<Arm>,
    },
    /// `return`, `break`, and `continue` have type `Never` (spec 06), so they
    /// are expressions: `Ok(v) => return v` (DECISIONS D-29).
    Return(Option<Box<Expr>>),
    Break,
    Continue,

    // Effects and concurrency.
    Handle {
        cap: Ident,
        handler: Box<Expr>,
        body: Block,
    },
    Scope(Block),
    Spawn(Box<Expr>),

    Error,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    Int {
        value: BigInt,
        suffix: Option<IntSuffix>,
    },
    Decimal(Decimal),
    Float(f64),
    /// Escapes decoded and triple-quote indentation stripped.
    Str(String),
    Bool(bool),
    Unit,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StrPart {
    Text(String),
    Expr(Expr),
}

/// A call argument, optionally named: `cents: 5000`.
#[derive(Debug, Clone, PartialEq)]
pub struct Arg {
    pub name: Option<Ident>,
    pub value: Expr,
}

/// A trailing block. It is second-class: it can only be passed to a call,
/// never stored (DECISIONS D-15), so it is not an `Expr`.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockArg {
    pub params: Vec<LambdaParam>,
    pub body: Block,
    pub span: Span,
}

/// A first-class closure.
#[derive(Debug, Clone, PartialEq)]
pub struct Lambda {
    pub params: Vec<LambdaParam>,
    /// Only the `fn(x: Int) -> Int { ... }` form can have one.
    pub ret: Option<Type>,
    pub body: Box<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LambdaParam {
    pub name: Ident,
    pub ty: Option<Type>,
}

/// `cents: 0`, or `cents` alone, meaning `cents: cents`.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldInit {
    pub name: Ident,
    pub value: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IfBranch {
    pub cond: Expr,
    pub body: Block,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Arm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

impl UnaryOp {
    pub fn symbol(self) -> &'static str {
        match self {
            UnaryOp::Neg => "-",
            UnaryOp::Not => "!",
        }
    }
}

/// Binary operators, loosest first (precedence table in `spec/02-grammar.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    /// `=>`, contracts only.
    Implies,
    Or,
    And,
    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Range,
    RangeInclusive,
    Pipe,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

impl BinaryOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinaryOp::Implies => "=>",
            BinaryOp::Or => "||",
            BinaryOp::And => "&&",
            BinaryOp::Eq => "==",
            BinaryOp::NotEq => "!=",
            BinaryOp::Lt => "<",
            BinaryOp::LtEq => "<=",
            BinaryOp::Gt => ">",
            BinaryOp::GtEq => ">=",
            BinaryOp::Range => "..",
            BinaryOp::RangeInclusive => "..=",
            BinaryOp::Pipe => "|>",
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Rem => "%",
        }
    }
}

// --- Patterns ----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Pattern {
    pub kind: PatternKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PatternKind {
    /// `_`
    Wildcard,
    Binding(Ident),
    /// The sign is part of the value: `-1` is stored as -1 (DECISIONS D-29).
    Literal(Literal),
    /// `1..10` or `1..=10`
    Range {
        low: Literal,
        high: Literal,
        inclusive: bool,
    },
    /// `None`, `Circle(r)`
    Constructor {
        name: Ident,
        args: Vec<Pattern>,
    },
    /// `Money { cents, ccy: USD, .. }`
    Record {
        name: Ident,
        fields: Vec<FieldPattern>,
        /// True if the pattern ends in `..`.
        ignore_rest: bool,
    },
    Tuple(Vec<Pattern>),
    /// `[first, ..rest]`
    List {
        items: Vec<Pattern>,
        rest: Option<Ident>,
    },
    Or(Vec<Pattern>),
    Error,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldPattern {
    pub name: Ident,
    /// `None` for the shorthand `cents`, which binds a variable `cents`.
    pub pattern: Option<Pattern>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use plat_diag::FileId;

    fn name(text: &str, start: u32) -> Expr {
        let span = Span::new(FileId(0), start, start + text.len() as u32);
        Expr::new(ExprKind::Name(text.into()), span)
    }

    fn binary(op: BinaryOp, lhs: Expr, rhs: Expr) -> Expr {
        let span = lhs.span.to(rhs.span);
        let (lhs, rhs) = (Box::new(lhs), Box::new(rhs));
        Expr::new(ExprKind::Binary { op, lhs, rhs }, span)
    }

    /// The tree from the module docs, built by hand. From M1 step 4 the parser
    /// must produce exactly this for `a + b * c`.
    #[test]
    fn nesting_shows_precedence() {
        let product = binary(BinaryOp::Mul, name("b", 4), name("c", 8));
        let sum = binary(BinaryOp::Add, name("a", 0), product.clone());

        assert_eq!(sum.span, Span::new(FileId(0), 0, 9));
        let ExprKind::Binary { op, rhs, .. } = sum.kind else {
            panic!("expected a binary expression");
        };
        assert_eq!(op, BinaryOp::Add);
        assert_eq!(*rhs, product);
        assert_eq!(product.span, Span::new(FileId(0), 4, 9));
    }

    /// The same names grouped differently are a different tree.
    #[test]
    fn grouping_changes_the_tree() {
        let (a, b, c) = (name("a", 0), name("b", 4), name("c", 8));
        let left = binary(
            BinaryOp::Sub,
            binary(BinaryOp::Sub, a.clone(), b.clone()),
            c.clone(),
        );
        let right = binary(BinaryOp::Sub, a, binary(BinaryOp::Sub, b, c));
        assert_ne!(left, right);
        assert_eq!(left.span, right.span);
    }
}
