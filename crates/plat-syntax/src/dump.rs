//! # Dumping the tree
//!
//! Renders a tree as compact text in the style of Lisp S-expressions, where
//! every node is `(what child child ...)`. Grouping is explicit, so it shows
//! how the parser read something:
//!
//! ```text
//! a + b * c            (+ a (* b c))
//! (a + b) * c          (* <(+ a b)> c)      < > marks written parentheses
//! xs.map { |x| x }     (.map xs [x]{=> x})  => marks a block's value
//! ```
//!
//! This is for tests and for people looking at the compiler. It is not
//! Platinum code and cannot be parsed back. For that, see the formatter
//! (M1 step 8).

use crate::ast::*;

/// Renders a whole file, one declaration per line.
pub fn dump(program: &Program) -> String {
    let items: Vec<String> = program.items.iter().map(show_item).collect();
    items.join("\n")
}

pub(crate) fn list<T>(items: &[T], each: impl Fn(&T) -> String) -> String {
    let shown: Vec<String> = items.iter().map(each).collect();
    shown.join(" ")
}

pub(crate) fn show_fields(fields: &[VariantField]) -> String {
    list(fields, |f| match &f.name {
        Some(name) => format!("{}:{}", name.name, show_type(&f.ty)),
        None => show_type(&f.ty),
    })
}

pub(crate) fn show_type(ty: &Type) -> String {
    let needs = |caps: &[Ident]| list(caps, |c| c.name.to_string());
    match &ty.kind {
        TypeKind::Named { name, args } if args.is_empty() => name.name.to_string(),
        TypeKind::Named { name, args } => format!("{}[{}]", name.name, list(args, show_type)),
        TypeKind::Tag { name, fields } => format!("{}({})", name.name, show_fields(fields)),
        TypeKind::Unit => "()".into(),
        TypeKind::Tuple(types) => format!("(tuple {})", list(types, show_type)),
        TypeKind::Record(fields) => {
            let fields = list(fields, |f| format!("{}:{}", f.name.name, show_type(&f.ty)));
            format!("{{{fields}}}")
        }
        TypeKind::Fn {
            params,
            ret,
            needs: caps,
        } => {
            let (params, ret) = (list(params, show_type), show_type(ret));
            format!("(fn [{params}] {ret} needs[{}])", needs(caps))
        }
        TypeKind::Block { params, ret } => {
            format!("(block [{}] {})", list(params, show_type), show_type(ret))
        }
        TypeKind::Union(types) => format!("(or {})", list(types, show_type)),
        TypeKind::Refined { base, predicate } => {
            format!("({} where {})", show_type(base), show_expr(predicate))
        }
        TypeKind::Error => "ERROR".into(),
    }
}

pub(crate) fn show_literal(literal: &Literal) -> String {
    match literal {
        Literal::Int {
            value,
            suffix: None,
        } => value.to_string(),
        Literal::Int {
            value,
            suffix: Some(s),
        } => format!("{value}:{}", s.type_name()),
        Literal::Decimal(d) => format!("{d}d"),
        Literal::Float(f) => format!("{f:?}f"),
        Literal::Str(s) => format!("{s:?}"),
        Literal::Bool(b) => b.to_string(),
        Literal::Unit => "()".into(),
    }
}

pub(crate) fn show_pattern(pattern: &Pattern) -> String {
    match &pattern.kind {
        PatternKind::Wildcard => "_".into(),
        PatternKind::Binding(name) => name.name.to_string(),
        PatternKind::Literal(l) => show_literal(l),
        PatternKind::Range {
            low,
            high,
            inclusive,
        } => {
            let op = if *inclusive { "..=" } else { ".." };
            format!("({op} {} {})", show_literal(low), show_literal(high))
        }
        PatternKind::Constructor { name, args } if args.is_empty() => name.name.to_string(),
        PatternKind::Constructor { name, args } => {
            format!("({} {})", name.name, list(args, show_pattern))
        }
        PatternKind::Record {
            name,
            fields,
            ignore_rest,
        } => {
            let fields = list(fields, |f| match &f.pattern {
                Some(p) => format!("{}:{}", f.name.name, show_pattern(p)),
                None => f.name.name.to_string(),
            });
            let rest = if *ignore_rest { " .." } else { "" };
            format!("{}{{{fields}{rest}}}", name.name)
        }
        PatternKind::Tuple(items) => format!("(tuple {})", list(items, show_pattern)),
        PatternKind::List { items, rest } => {
            let rest = rest
                .as_ref()
                .map_or(String::new(), |r| format!(" ..{}", r.name));
            format!("[{}{rest}]", list(items, show_pattern))
        }
        PatternKind::Or(options) => format!("(or {})", list(options, show_pattern)),
        PatternKind::Error => "ERROR".into(),
    }
}

pub(crate) fn show_args(args: &[Arg]) -> String {
    list(args, |a| match &a.name {
        Some(name) => format!("{}:{}", name.name, show_expr(&a.value)),
        None => show_expr(&a.value),
    })
}

pub(crate) fn call(head: String, args: &[Arg], block: &Option<std::rc::Rc<BlockArg>>) -> String {
    let block = block
        .as_ref()
        .map_or(String::new(), |b| format!(" {}", show_block_arg(b)));
    match args {
        [] => format!("({head}{block})"),
        _ => format!("({head} {}{block})", show_args(args)),
    }
}

pub(crate) fn show_expr(e: &Expr) -> String {
    match &e.kind {
        ExprKind::Literal(l) => show_literal(l),
        ExprKind::Interpolated(parts) => {
            let parts = list(parts, |p| match p {
                StrPart::Text(t) => format!("{t:?}"),
                StrPart::Expr(e) => show_expr(e),
            });
            format!("(str {parts})")
        }
        ExprKind::Name(n) | ExprKind::UpperName(n) => n.to_string(),
        ExprKind::SelfValue => "self".into(),
        ExprKind::ResultValue => "result".into(),
        ExprKind::Unary { op, operand } => format!("({} {})", op.symbol(), show_expr(operand)),
        ExprKind::Binary { op, lhs, rhs } => {
            format!("({} {} {})", op.symbol(), show_expr(lhs), show_expr(rhs))
        }
        ExprKind::Try(e) => format!("(? {})", show_expr(e)),
        ExprKind::Paren(e) => format!("<{}>", show_expr(e)),
        ExprKind::Field { base, name } => format!("(. {} {})", show_expr(base), name.name),
        ExprKind::TupleField { base, index } => format!("(. {} {index})", show_expr(base)),
        ExprKind::Index { base, index } => {
            format!("(index {} {})", show_expr(base), show_expr(index))
        }
        ExprKind::Call {
            callee,
            args,
            block,
        } => call(format!("call {}", show_expr(callee)), args, block),
        ExprKind::MethodCall {
            receiver,
            name,
            args,
            block,
        } => call(
            format!(".{} {}", name.name, show_expr(receiver)),
            args,
            block,
        ),
        ExprKind::List(items) => format!("[{}]", list(items, show_expr)),
        ExprKind::Tuple(items) => format!("(tuple {})", list(items, show_expr)),
        ExprKind::Record {
            name,
            update,
            fields,
        } => {
            let update = update
                .as_ref()
                .map_or(String::new(), |u| format!("..{} ", show_expr(u)));
            let fields = list(fields, |f| match &f.value {
                Some(v) => format!("{}:{}", f.name.name, show_expr(v)),
                None => f.name.name.to_string(),
            });
            format!("{}{{{update}{fields}}}", name.name)
        }
        ExprKind::Lambda(l) => {
            let params = show_lambda_params(&l.params);
            let ret = l
                .ret
                .as_ref()
                .map_or(String::new(), |t| format!(" -> {}", show_type(t)));
            format!("(\\[{params}]{ret} {})", show_expr(&l.body))
        }
        ExprKind::Return(None) => "(return)".into(),
        ExprKind::Return(Some(e)) => format!("(return {})", show_expr(e)),
        ExprKind::Break => "break".into(),
        ExprKind::Continue => "continue".into(),
        ExprKind::Spawn(e) => format!("(spawn {})", show_expr(e)),
        ExprKind::Error => "ERROR".into(),
        ExprKind::Block(b) => show_block(b),
        ExprKind::If {
            branches,
            otherwise,
        } => {
            let branches = list(branches, |b| {
                format!("{} {}", show_expr(&b.cond), show_block(&b.body))
            });
            let otherwise = otherwise
                .as_ref()
                .map_or(String::new(), |b| format!(" else {}", show_block(b)));
            format!("(if {branches}{otherwise})")
        }
        ExprKind::Match { scrutinee, arms } => {
            format!("(match {} {})", show_expr(scrutinee), list(arms, show_arm))
        }
        ExprKind::Handle { cap, handler, body } => {
            format!(
                "(handle {} {} {})",
                cap.name,
                show_expr(handler),
                show_block(body)
            )
        }
        ExprKind::Scope(b) => format!("(scope {})", show_block(b)),
    }
}

pub(crate) fn show_block(b: &Block) -> String {
    let stmts: Vec<String> = b.stmts.iter().map(show_stmt).collect();
    let stmts = stmts.join("; ");
    match (&b.tail, stmts.as_str()) {
        (None, _) => format!("{{{stmts}}}"),
        (Some(tail), "") => format!("{{=> {}}}", show_expr(tail)),
        (Some(tail), _) => format!("{{{stmts}; => {}}}", show_expr(tail)),
    }
}

pub(crate) fn show_block_arg(b: &BlockArg) -> String {
    let params = show_lambda_params(&b.params);
    format!("[{params}]{}", show_block(&b.body))
}

pub(crate) fn show_arm(arm: &Arm) -> String {
    let guard = arm
        .guard
        .as_ref()
        .map_or(String::new(), |g| format!(" if {}", show_expr(g)));
    format!(
        "<{}{guard} -> {}>",
        show_pattern(&arm.pattern),
        show_expr(&arm.body)
    )
}

pub(crate) fn show_place(p: &Place) -> String {
    p.path
        .iter()
        .fold(p.root.name.to_string(), |shown, step| match step {
            PlaceStep::Field(f) => format!("{shown}.{}", f.name),
            PlaceStep::Index(i) => format!("{shown}[{}]", show_expr(i)),
        })
}

pub(crate) fn show_stmt(s: &Stmt) -> String {
    let ty = |ty: &Option<Type>| {
        ty.as_ref()
            .map_or(String::new(), |t| format!(":{}", show_type(t)))
    };
    let invariants = |list: &[Expr]| {
        list.iter()
            .map(|e| format!(" inv {}", show_expr(e)))
            .collect::<String>()
    };
    match &s.kind {
        StmtKind::Let {
            pattern,
            ty: t,
            value,
        } => {
            format!(
                "let {}{} {}",
                show_pattern(pattern),
                ty(t),
                show_expr(value)
            )
        }
        StmtKind::Var { name, ty: t, value } => {
            format!("var {}{} {}", name.name, ty(t), show_expr(value))
        }
        StmtKind::Assign { place, op, value } => {
            format!("{} {op:?} {}", show_place(place), show_expr(value))
        }
        StmtKind::While {
            cond,
            invariants: inv,
            body,
        } => {
            format!(
                "while {}{} {}",
                show_expr(cond),
                invariants(inv),
                show_block(body)
            )
        }
        StmtKind::For {
            pattern,
            iter,
            invariants: inv,
            body,
        } => {
            let pattern = show_pattern(pattern);
            format!(
                "for {pattern} {}{} {}",
                show_expr(iter),
                invariants(inv),
                show_block(body)
            )
        }
        StmtKind::Assert { cond, message } => match message {
            Some(m) => format!("assert {} {m:?}", show_expr(cond)),
            None => format!("assert {}", show_expr(cond)),
        },
        StmtKind::Expr(e) => show_expr(e),
        StmtKind::Error => "ERROR".into(),
    }
}

pub(crate) fn show_generics(generics: &[Generic]) -> String {
    if generics.is_empty() {
        return String::new();
    }
    let shown = list(generics, |g| {
        let bounds: Vec<&str> = g.bounds.iter().map(|b| b.name.as_str()).collect();
        match bounds.as_slice() {
            [] => g.name.name.to_string(),
            _ => format!("{}:{}", g.name.name, bounds.join("+")),
        }
    });
    format!("[{shown}]")
}

pub(crate) fn show_fn(f: &FnDecl) -> String {
    let params = list(&f.params, |p| match p {
        Param::SelfParam(_) => "self".into(),
        Param::Named { name, ty } => format!("{}:{}", name.name, show_type(ty)),
    });
    let ret = f
        .ret
        .as_ref()
        .map_or(String::new(), |t| format!(" -> {}", show_type(t)));
    let clauses: String = f
        .clauses
        .iter()
        .map(|c| match &c.kind {
            ClauseKind::Needs(caps) => format!(" needs {}", list(caps, |c| c.name.to_string())),
            ClauseKind::Requires(e) => format!(" requires {}", show_expr(e)),
            ClauseKind::Ensures(e) => format!(" ensures {}", show_expr(e)),
        })
        .collect();
    let body = f
        .body
        .as_ref()
        .map_or(String::new(), |b| format!(" {}", show_block(b)));
    let generics = show_generics(&f.generics);
    format!("fn {}{generics}({params}){ret}{clauses}{body}", f.name.name)
}

pub(crate) fn show_docs(docs: usize, attributes: &[Attribute]) -> String {
    let mut out = match docs {
        0 => String::new(),
        n => format!("({n} docs) "),
    };
    for a in attributes {
        let args = list(&a.args, |arg| match arg {
            AttrArg::Name(n) => n.name.to_string(),
            AttrArg::Literal(l, _) => show_literal(l),
        });
        out.push_str(&format!("@{}({args}) ", a.name.name));
    }
    out
}

pub(crate) fn show_method(m: &Method) -> String {
    let is_pub = if m.is_pub { "pub " } else { "" };
    format!(
        "{}{is_pub}{}",
        show_docs(m.docs.len(), &m.attributes),
        show_fn(&m.decl)
    )
}

pub(crate) fn show_item(item: &Item) -> String {
    let mut out = show_docs(item.docs.len(), &item.attributes);
    if item.is_pub {
        out.push_str("pub ");
    }
    let members = |fns: Vec<String>| fns.iter().map(|f| format!("\n    {f}")).collect::<String>();
    out.push_str(&match &item.kind {
        ItemKind::Import(i) => {
            let path: Vec<&str> = i.path.iter().map(|p| p.name.as_str()).collect();
            let alias = i
                .alias
                .as_ref()
                .map_or(String::new(), |a| format!(" as {}", a.name));
            let names = list(&i.names, |n| n.name.to_string());
            format!("import {}{alias} {{{names}}}", path.join("."))
        }
        ItemKind::Fn(f) => show_fn(f),
        ItemKind::Type(t) => {
            let body = match &t.body {
                TypeBody::Record(fields) => {
                    let fields = list(fields, |f| format!("{}:{}", f.name.name, show_type(&f.ty)));
                    format!("record {{{fields}}}")
                }
                TypeBody::Variants(variants) => {
                    let variants = list(variants, |v| match v.fields.as_slice() {
                        [] => v.name.name.to_string(),
                        fields => format!("{}({})", v.name.name, show_fields(fields)),
                    });
                    format!("variants {variants}")
                }
                TypeBody::Alias(ty) => format!("alias {}", show_type(ty)),
            };
            let opaque = if t.is_opaque { "opaque " } else { "" };
            format!(
                "{opaque}type {}{} {body}",
                t.name.name,
                show_generics(&t.generics)
            )
        }
        ItemKind::Trait(t) => {
            let methods = members(t.methods.iter().map(show_method).collect());
            format!(
                "trait {}{}{methods}",
                t.name.name,
                show_generics(&t.generics)
            )
        }
        ItemKind::Impl(i) => {
            let target = i.target.as_ref().map_or(String::new(), |t| {
                format!("{}[{}] for ", t.name.name, list(&t.args, show_type))
            });
            let methods = i.methods.iter().map(show_method);
            let (generics, ty) = (show_generics(&i.generics), show_type(&i.for_type));
            format!("impl{generics} {target}{ty}{}", members(methods.collect()))
        }
        ItemKind::Cap(c) => {
            format!(
                "cap {}{}",
                c.name.name,
                members(c.operations.iter().map(show_method).collect())
            )
        }
        ItemKind::Const(c) => {
            format!(
                "const {}:{} {}",
                c.name.name,
                show_type(&c.ty),
                show_expr(&c.value)
            )
        }
        ItemKind::Test(t) => format!("test {:?} {}", t.name, show_block(&t.body)),
        ItemKind::Error => "ERROR".into(),
    });
    out
}

fn show_lambda_params(params: &[LambdaParam]) -> String {
    list(params, |p| match &p.ty {
        Some(ty) => format!("{}:{}", p.name.name, show_type(ty)),
        None => p.name.name.to_string(),
    })
}
