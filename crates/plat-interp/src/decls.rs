//! # Declarations: what a program defines
//!
//! Tables that answer questions while a program runs: which fields does this
//! record have, what does `Circle` construct, which method does `x.show` call?
//!
//! ## Uppercase names
//!
//! `Circle` could be a variant of a declared type, the constructor of an opaque
//! type, or a tag, which needs no declaration (`spec/06-errors.md`). So an
//! uppercase name that nothing declares is a tag.
//!
//! ## Methods
//!
//! A method is found by the name of its value's type. Methods from `impl Type`
//! come before those from `impl Trait for Type`, and a trait's default methods
//! fill in what an `impl` leaves out (`spec/02-grammar.md`).

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use plat_syntax::ast::{
    FnDecl, ImplDecl, ItemKind, Method, Name, Program, Type, TypeBody, TypeDecl, TypeKind,
};

use crate::value::Constructor;

type Methods = HashMap<Name, Rc<FnDecl>>;

#[derive(Default)]
pub(crate) struct Decls {
    pub functions: Methods,
    /// The fields of each record type, in order.
    records: HashMap<Name, Rc<[Name]>>,
    constructors: HashMap<Name, Rc<Constructor>>,
    /// Transparent aliases of a named type.
    aliases: HashMap<Name, Name>,
    inherent: HashMap<Name, Methods>,
    /// For each type, the traits it implements and their methods.
    implemented: HashMap<Name, Vec<(Name, Methods)>>,
    traits: HashMap<Name, Methods>,
    capabilities: HashSet<Name>,
    /// All declared types.
    types: HashSet<Name>,
}

impl Decls {
    pub fn new() -> Decls {
        let mut decls = Decls::default();
        for (type_name, name, arity) in [
            ("Option", "Some", 1),
            ("Option", "None", 0),
            ("Result", "Ok", 1),
            ("Result", "Err", 1),
        ] {
            decls.add_constructor(Some(type_name.into()), name.into(), vec![None; arity]);
        }
        decls
    }

    pub fn load(&mut self, program: &Program) {
        // Types come first, because `impl` may name one by an alias.
        for item in &program.items {
            if let ItemKind::Type(decl) = &item.kind {
                self.load_type(decl);
            }
        }
        for item in &program.items {
            match &item.kind {
                ItemKind::Fn(decl) => {
                    self.functions.insert(decl.name.name.clone(), decl.clone());
                }
                ItemKind::Trait(decl) => {
                    let methods = methods(&decl.methods);
                    self.traits.insert(decl.name.name.clone(), methods);
                }
                ItemKind::Impl(decl) => self.load_impl(decl),
                ItemKind::Cap(decl) => {
                    self.capabilities.insert(decl.name.name.clone());
                }
                _ => {}
            }
        }
    }

    fn load_type(&mut self, decl: &TypeDecl) {
        let name = &decl.name.name;
        self.types.insert(name.clone());
        match &decl.body {
            TypeBody::Record(fields) => {
                let fields = fields.iter().map(|f| f.name.name.clone()).collect();
                self.records.insert(name.clone(), fields);
            }
            TypeBody::Variants(variants) => {
                for v in variants {
                    let fields = v.fields.iter();
                    let fields = fields.map(|f| f.name.as_ref().map(|n| n.name.clone()));
                    let fields = fields.collect();
                    self.add_constructor(Some(name.clone()), v.name.name.clone(), fields);
                }
            }
            // `UserId(5)` wraps a value.
            TypeBody::Alias(_) if decl.is_opaque => {
                self.add_constructor(Some(name.clone()), name.clone(), vec![None]);
            }
            TypeBody::Alias(ty) => {
                if let Some(target) = type_name(ty) {
                    self.aliases.insert(name.clone(), target);
                }
            }
        }
    }

    fn add_constructor(&mut self, type_name: Option<Name>, name: Name, fields: Vec<Option<Name>>) {
        let constructor = Constructor {
            type_name,
            name: name.clone(),
            fields,
        };
        self.constructors.insert(name, Rc::new(constructor));
    }

    fn load_impl(&mut self, decl: &ImplDecl) {
        let Some(ty) = type_name(&decl.for_type) else {
            return;
        };
        let ty = self.resolve(&ty).clone();
        let methods = methods(&decl.methods);
        match &decl.target {
            None => self.inherent.entry(ty).or_default().extend(methods),
            Some(target) => {
                let implemented = self.implemented.entry(ty).or_default();
                implemented.retain(|(name, _)| *name != target.name.name);
                implemented.push((target.name.name.clone(), methods));
            }
        }
    }

    // --- Questions -------------------------------------------------------

    /// Follows aliases. They cannot go in circles for longer than there are
    /// aliases.
    fn resolve<'a>(&'a self, name: &'a Name) -> &'a Name {
        let mut name = name;
        for _ in 0..=self.aliases.len() {
            match self.aliases.get(name) {
                Some(target) => name = target,
                None => break,
            }
        }
        name
    }

    /// The real name and the fields of a record type.
    pub fn record(&self, name: &Name) -> Option<(Name, Rc<[Name]>)> {
        let name = self.resolve(name);
        let fields = self.records.get(name)?;
        Some((name.clone(), fields.clone()))
    }

    pub fn constructor(&self, name: &Name) -> Option<Rc<Constructor>> {
        self.constructors.get(name).cloned()
    }

    pub fn is_capability(&self, name: &Name) -> bool {
        self.capabilities.contains(name)
    }

    pub fn is_type(&self, name: &Name) -> bool {
        self.types.contains(name)
    }

    /// A function called through its type, such as `Money.zero()`.
    pub fn associated(&self, ty: &Name, function: &str) -> Option<Rc<FnDecl>> {
        self.method(self.resolve(ty).as_str(), function)
    }

    pub fn method(&self, ty: &str, method: &str) -> Option<Rc<FnDecl>> {
        let inherent = self.inherent.get(ty).and_then(|m| m.get(method));
        if let Some(found) = inherent {
            return Some(found.clone());
        }
        let implemented = self.implemented.get(ty)?;
        let mut own = implemented.iter().filter_map(|(_, m)| m.get(method));
        if let Some(found) = own.next() {
            return Some(found.clone());
        }
        let mut defaults = implemented.iter().filter_map(|(name, _)| {
            let method = self.traits.get(name)?.get(method)?;
            method.body.is_some().then_some(method)
        });
        defaults.next().cloned()
    }

    /// A method that a type gets from a certain trait.
    pub fn trait_method(&self, ty: &str, trait_name: &str, method: &str) -> Option<Rc<FnDecl>> {
        let mut implemented = self.implemented.get(ty)?.iter();
        let (_, own) = implemented.find(|(name, _)| name.as_str() == trait_name)?;
        let default = || self.traits.get(trait_name)?.get(method);
        own.get(method).or_else(default).cloned()
    }
}

fn methods(methods: &[Method]) -> Methods {
    let methods = methods.iter();
    let methods = methods.map(|m| (m.decl.name.name.clone(), m.decl.clone()));
    methods.collect()
}

/// `List` for `List[T]`, and for `List[T] where P`.
fn type_name(ty: &Type) -> Option<Name> {
    match &ty.kind {
        TypeKind::Named { name, .. } => Some(name.name.clone()),
        TypeKind::Refined { base, .. } => type_name(base),
        _ => None,
    }
}
