use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use proc_macro2::{TokenStream, TokenTree};
use syn::ext::IdentExt;
use syn::{
    ItemUse, Path as RustPath, UseTree,
    visit::{self, Visit},
};

type Graph = BTreeMap<String, BTreeSet<String>>;

fn sources(dir: &Path, files: &mut BTreeMap<String, syn::File>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();

        if path.is_dir() {
            sources(&path, files);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let relative = path.strip_prefix("src").unwrap().with_extension("");
            let name = relative
                .to_str()
                .unwrap()
                .trim_end_matches("/mod")
                .replace('/', "::");
            let file = syn::parse_file(&fs::read_to_string(&path).unwrap()).unwrap();

            assert!(files.insert(name, file).is_none(), "duplicate module file");
        }
    }
}

struct Imports<'a> {
    module: &'a str,
    modules: &'a BTreeSet<String>,
    edges: BTreeSet<String>,
}

impl Imports<'_> {
    fn path(&mut self, parts: &[String], import: bool) {
        if !import && parts.len() < 2 {
            return;
        }
        let Some(first) = parts.first().map(String::as_str) else {
            return;
        };
        let owner = self.module.split("::").next().unwrap();

        if import {
            assert!(
                !parts
                    .iter()
                    .all(|s| matches!(s.as_str(), "super" | "crate" | "self")),
                "{}: import a named module instead of the root or parent",
                self.module
            );
        }

        if owner == "app" {
            assert!(
                !matches!(first, "clap" | "signal_hook" | "rusqlite"),
                "{}: use application contracts instead of {first}",
                self.module
            );
        }

        if matches!(owner, "core" | "development" | "contract") {
            if first == "std" {
                assert!(
                    matches!(
                        parts.get(1).map(String::as_str),
                        Some(
                            "collections"
                                | "fmt"
                                | "cmp"
                                | "str"
                                | "iter"
                                | "convert"
                                | "mem"
                                | "ops"
                                | "borrow"
                                | "num"
                                | "slice"
                        )
                    ),
                    "{}: infrastructure in Core: {parts:?}",
                    self.module
                );
            } else if import
                || parts.len() > 1 && first.chars().next().is_some_and(char::is_lowercase)
            {
                assert!(
                    matches!(
                        first,
                        "crate"
                            | "str"
                            | "usize"
                            | "super"
                            | "self"
                            | "serde"
                            | "serde_json"
                            | "toml"
                            | "serde_path_to_error"
                            | "schemars"
                            | "jsonschema"
                    ) || self.modules.contains(&format!("{}::{first}", self.module)),
                    "{}: foreign dependency in Core: {parts:?}",
                    self.module
                );
            }
        }

        let mut base: Vec<_> = self.module.split("::").collect();
        let mut rest = parts;

        match first {
            "crate" => {
                base.clear();
                rest = &parts[1..];
            }
            "super" => {
                while rest.first().is_some_and(|p| p == "super") {
                    base.pop();
                    rest = &rest[1..];
                }
            }
            "self" => rest = &parts[1..],
            _ if self.modules.contains(first) => base.clear(),
            _ => {}
        }

        base.extend(rest.iter().map(String::as_str));

        // Keep the item name until after the contract check. The graph
        // below reduces each path to the module that defines the item.
        if matches!(
            self.module,
            "core::scheduler" | "development" | "core::compiler"
        ) {
            assert!(
                !matches!(base.as_slice(), ["core", "engine" | "State" | "decide", ..]),
                "{}: rules take immutable plan data and facts, not the engine",
                self.module
            );
        }

        if base.last() == Some(&"transition") && matches!(base.first(), Some(&"app" | &"core")) {
            assert!(
                matches!(self.module, "main" | "app" | "core") && (self.module == "main" || import),
                "{}: connect the process rule at assembly and enter through Engine",
                self.module
            );
        }

        if owner == "git" {
            assert!(
                !matches!(base.as_slice(), ["app", "specs", ..]),
                "Git must only supply document facts"
            );
        }
        if owner == "process" {
            assert!(
                !matches!(base.as_slice(), ["app", "steps", "Attempt", ..]),
                "{}: read output by attempt ID and source",
                self.module
            );
            assert!(
                !matches!(
                    base.as_slice(),
                    [
                        "app",
                        "Plan"
                            | "Queue"
                            | "Session"
                            | "Runtime"
                            | "Recovery"
                            | "Storage"
                            | "Intent",
                        ..
                    ]
                ),
                "{}: process adapters take one assigned action, got {parts:?}",
                self.module
            );
        }

        if owner == "cli" {
            assert!(
                !matches!(
                    base.as_slice(),
                    [
                        "app",
                        "Storage" | "Journal" | "Runtime" | "Recovery" | "Intent",
                        ..
                    ] | ["app", "work", "Environment" | "Workspace" | "Programs", ..]
                ),
                "{}: use application operations, not {parts:?}",
                self.module
            );
        }

        while !base.is_empty() {
            let target = base.join("::");

            if self.modules.contains(&target) {
                if target != self.module {
                    let layer = base[0];
                    if self.module == "app::cleanup" || self.module == "app::history" {
                        assert_eq!(
                            layer, "app",
                            "{}: use the owner summary and index, not engine internals",
                            self.module
                        );
                    }
                    assert!(
                        owner == "main"
                            || owner == layer
                            || owner == "app" && layer == "core"
                            || owner == "core" && layer == "contract"
                            || owner == "development" && matches!(layer, "core" | "contract")
                            || matches!(
                                owner,
                                "git"
                                    | "cli"
                                    | "process"
                                    | "project"
                                    | "simulation"
                                    | "storage"
                                    | "installation"
                            ) && layer == "app",
                        "forbidden import {} -> {target}",
                        self.module
                    );
                    self.edges.insert(target);
                }
                break;
            }

            base.pop();
        }
    }

    fn macro_name(&self, name: &str) {
        if self.module.starts_with("core") || self.module == "contract" {
            assert!(
                !matches!(
                    name,
                    "print"
                        | "println"
                        | "eprint"
                        | "eprintln"
                        | "dbg"
                        | "env"
                        | "option_env"
                        | "include"
                        | "include_bytes"
                        | "include_str"
                ),
                "{}: infrastructure macro {name}",
                self.module
            );
        }
    }

    // syn leaves macro bodies unparsed. Inspect qualified names in nested
    // groups, keeping string literals out of the dependency graph.
    fn tokens(&mut self, stream: TokenStream) {
        let mut tokens = stream.into_iter().peekable();

        while let Some(token) = tokens.next() {
            match token {
                TokenTree::Group(group) => self.tokens(group.stream()),
                TokenTree::Ident(ident) => {
                    let mut path = vec![ident.unraw().to_string()];

                    while matches!(tokens.peek(),Some(TokenTree::Punct(p)) if p.as_char()==':') {
                        tokens.next();

                        if !matches!(tokens.peek(),Some(TokenTree::Punct(p)) if p.as_char()==':') {
                            break;
                        }
                        tokens.next();

                        if !matches!(tokens.peek(), Some(TokenTree::Ident(_))) {
                            break;
                        }
                        if let Some(TokenTree::Ident(segment)) = tokens.next() {
                            path.push(segment.unraw().to_string());
                        }
                    }

                    if matches!(tokens.peek(),Some(TokenTree::Punct(p)) if p.as_char()=='!') {
                        self.macro_name(path.last().unwrap());
                    }

                    self.path(&path, false);
                }
                _ => {}
            }
        }
    }

    fn tree(&mut self, prefix: &mut Vec<String>, tree: &UseTree) {
        match tree {
            UseTree::Group(group) => {
                for item in &group.items {
                    self.tree(prefix, item);
                }
            }
            UseTree::Path(path) => {
                prefix.push(path.ident.unraw().to_string());
                self.tree(prefix, &path.tree);
                prefix.pop();
            }
            UseTree::Glob(_) => self.path(prefix, true),
            _ => {
                prefix.push(match tree {
                    UseTree::Name(n) => n.ident.unraw().to_string(),
                    UseTree::Rename(r) => r.ident.unraw().to_string(),
                    _ => unreachable!(),
                });
                self.path(prefix, true);
                prefix.pop();
            }
        }
    }
}

impl<'ast> Visit<'ast> for Imports<'_> {
    fn visit_item_struct(&mut self, node: &'ast syn::ItemStruct) {
        if self.module == "core::engine" && node.ident == "State" {
            for field in &node.fields {
                assert!(
                    matches!(field.vis, syn::Visibility::Inherited),
                    "Engine owns state, expose read operations only"
                );
            }
        }

        visit::visit_item_struct(self, node);
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        if self.module == "core::engine"
            && !matches!(node.vis, syn::Visibility::Inherited)
            && let Some(receiver) = node.sig.receiver()
        {
            assert!(
                receiver.mutability.is_none(),
                "Engine::{}: public mutation outside decide",
                node.sig.ident
            );
        }

        visit::visit_impl_item_fn(self, node);
    }

    fn visit_item_extern_crate(&mut self, node: &'ast syn::ItemExternCrate) {
        assert!(
            node.rename.is_none(),
            "{}: extern crate alias obscures the dependency",
            self.module
        );
        self.path(&[node.ident.unraw().to_string()], true);
    }

    fn visit_item_use(&mut self, node: &'ast ItemUse) {
        self.tree(&mut Vec::new(), &node.tree);
    }

    fn visit_path(&mut self, path: &'ast RustPath) {
        let parts: Vec<_> = path
            .segments
            .iter()
            .map(|s| s.ident.unraw().to_string())
            .collect();
        self.path(&parts, false);
        visit::visit_path(self, path);
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        self.macro_name(&m.path.segments.last().unwrap().ident.unraw().to_string());
        self.tokens(m.tokens.clone());
        visit::visit_macro(self, m);
    }
}

fn main() {
    let mut files = BTreeMap::new();
    sources(Path::new("src"), &mut files);
    let modules = files.keys().cloned().collect();
    let mut graph = Graph::new();

    for (name, file) in files {
        let mut imports = Imports {
            module: &name,
            modules: &modules,
            edges: BTreeSet::new(),
        };
        imports.visit_file(&file);
        graph.insert(name.clone(), imports.edges);
    }

    while !graph.is_empty() {
        let Some((name, _)) = graph.iter().find(|(_, edges)| edges.is_empty()) else {
            panic!("module cycle: {graph:?}");
        };

        let name = name.clone();
        graph.remove(&name);

        for edges in graph.values_mut() {
            edges.remove(&name);
        }
    }

    println!("Architecture OK ({} modules)", modules.len());
}
