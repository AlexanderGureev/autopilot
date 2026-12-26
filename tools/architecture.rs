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
    aliases: BTreeMap<String, Vec<String>>,
    reexport: bool,
}

impl Imports<'_> {
    fn demo_boundary(&self, base: &[&str], parts: &[String], execution: bool) {
        let inside = |root: &str| {
            self.module == root
                || self
                    .module
                    .strip_prefix(root)
                    .is_some_and(|tail| tail.starts_with("::"))
        };
        let demo = inside("app::demo");
        if !demo && base.starts_with(&["app", "demo"]) {
            let private = base
                .get(2)
                .is_some_and(|item| self.modules.contains(&format!("app::demo::{item}")));
            assert!(
                (self.module == "main" || inside("cli::examples")) && !self.reexport && !private,
                "forbidden demo access {} -> {}",
                self.module,
                base.join("::")
            );
        }

        if demo {
            let process = parts.first().is_some_and(|p| p == "std")
                && parts.get(1).is_some_and(|p| p == "process");
            let internal = execution || matches!(base, ["app", "State" | "decide" | "Session", ..]);
            assert!(
                !process && !internal && matches!(base.first(), Some(&"app" | &"message")),
                "forbidden demo dependency {} -> {}",
                self.module,
                if process {
                    parts.join("::")
                } else {
                    base.join("::")
                }
            );
        }
    }

    fn path(&mut self, parts: &[String], import: bool) {
        if !import && parts.len() < 2 {
            return;
        }
        let mut expanded;
        let mut parts = match parts {
            [root, name, ..] if root == "self" && self.aliases.contains_key(name) => &parts[1..],
            _ => parts,
        };
        let mut seen = BTreeSet::new();
        while let Some(name) = parts.first()
            && let Some(prefix) = self.aliases.get(name)
            && seen.insert(name.clone())
        {
            expanded = [prefix.as_slice(), &parts[1..]].concat();
            parts = &expanded;
        }
        // A glob can hide any member of a layer, including a module that
        // has narrower access than the layer. Check its resolved parent.
        if let [parent @ .., star] = parts
            && star == "*"
        {
            assert!(
                !matches!(
                    parent.last().map(String::as_str),
                    Some("app" | "provider" | "project" | "core")
                ),
                "{}: use named adapter contracts instead of {}::*",
                self.module,
                parent.join("::")
            );
            parts = parent;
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

        if owner == "cli" {
            assert!(
                !(first == "std" && parts.get(1).is_some_and(|p| p == "process")),
                "{}: use application operations instead of spawning a process",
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

        let execution = matches!(
            base.as_slice(),
            [
                "app",
                "Storage"
                    | "Journal"
                    | "Runtime"
                    | "Recovery"
                    | "Intent"
                    | "Commit"
                    | "WriteCheck"
                    | "WriteError",
                ..
            ]
        );
        self.demo_boundary(&base, parts, execution);

        if owner != "main" {
            assert!(
                base.first()
                    .is_some_and(|name| self.modules.contains(*name))
                    && !base.ends_with(&["Catalog", "compile"]),
                "{}: access to the assembly root: {parts:?}",
                self.module
            );
            if base.starts_with(&["app", "specs"]) {
                assert!(
                    matches!(self.module, "app::work" | "app::specs") || owner == "simulation",
                    "{}: forbidden access to the specs adapter, use source facts",
                    self.module
                );
            }
        }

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

        if matches!(
            base.as_slice(),
            ["core", "decide"] | ["core", "engine", "decide"]
        ) {
            assert!(
                matches!(self.module, "core" | "app"),
                "{}: enter through Session::commit",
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

        // Rules and adapters return messages. The language is chosen where the
        // text leaves for a person: a terminal or a notification.
        if base.first() == Some(&"locale") {
            assert!(
                matches!(owner, "main" | "cli" | "simulation" | "locale")
                    || matches!(self.module, "app" | "app::notifications"),
                "{}: return a Message and let the interface choose the language",
                self.module
            );
        }

        if owner == "process" {
            assert!(
                !matches!(base.as_slice(), ["app", "steps", "Attempt", ..]),
                "{}: read output by attempt ID and source",
                self.module
            );
            assert!(
                !execution && !matches!(base.as_slice(), ["app", "Plan" | "Queue" | "Session", ..]),
                "{}: process adapters take one assigned action, got {parts:?}",
                self.module
            );
        }

        if owner == "cli" {
            assert!(
                !execution
                    && !matches!(
                        base.as_slice(),
                        ["app", "work", "Environment" | "Workspace" | "Programs", ..]
                    ),
                "{}: use application operations for {parts:?}",
                self.module
            );
        }

        while !base.is_empty() {
            let target = base.join("::");

            if self.modules.contains(&target) {
                if target != self.module {
                    let layer = base[0];
                    // Concrete providers and source readers are siblings. Only
                    // main may wire one to the runtime, even within its layer.
                    let adapter = match base.as_slice() {
                        ["process", "provider", _, ..] => Some(&base[..3]),
                        ["project", _, ..] => Some(&base[..2]),
                        _ => None,
                    };
                    if let Some(adapter) = adapter {
                        assert!(
                            owner == "main"
                                || self
                                    .module
                                    .split("::")
                                    .take(adapter.len())
                                    .eq(adapter.iter().copied()),
                            "forbidden adapter import {} -> {target}",
                            self.module
                        );
                    }
                    if self.module == "app::cleanup" || self.module == "app::history" {
                        assert!(
                            matches!(layer, "app" | "message"),
                            "{}: use the owner summary and index, not engine internals",
                            self.module
                        );
                    }
                    assert!(
                        owner == "main"
                            || owner == layer
                            || matches!(layer, "message" | "locale")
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
                                    | "notify"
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
        let mut public = false;

        while let Some(token) = tokens.next() {
            match token {
                TokenTree::Ident(ident) if ident == "pub" => {
                    public = true;
                    continue;
                }
                TokenTree::Group(group)
                    if public && group.delimiter() == proc_macro2::Delimiter::Parenthesis =>
                {
                    self.tokens(group.stream());
                    continue;
                }
                TokenTree::Group(group) => self.tokens(group.stream()),
                TokenTree::Ident(ident) if ident == "use" => {
                    let mut item = TokenStream::from(TokenTree::Ident(ident));
                    for token in tokens.by_ref() {
                        let end = matches!(&token, TokenTree::Punct(p) if p.as_char() == ';');
                        item.extend([token]);
                        if end {
                            break;
                        }
                    }
                    if let Ok(mut import) = syn::parse2::<ItemUse>(item.clone()) {
                        if public {
                            import.vis = syn::Visibility::Public(Default::default());
                        }
                        self.visit_item_use(&import);
                    } else {
                        self.tokens(item.into_iter().skip(1).collect());
                    }
                }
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
            public = false;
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
            UseTree::Glob(_) => {
                prefix.push("*".into());
                self.path(prefix, true);
                prefix.pop();
            }
            _ => {
                prefix.push(match tree {
                    UseTree::Name(n) => n.ident.unraw().to_string(),
                    UseTree::Rename(r) => r.ident.unraw().to_string(),
                    _ => unreachable!(),
                });
                self.path(prefix, true);
                let mut path = prefix.clone();
                if path.last().is_some_and(|p| p == "self") {
                    path.pop();
                }
                let name = match tree {
                    UseTree::Rename(rename) => rename.rename.unraw().to_string(),
                    _ => path.last().unwrap().clone(),
                };
                if name != "_" && path.first() != Some(&name) {
                    self.aliases.insert(name, path);
                }
                prefix.pop();
            }
        }
    }
}

impl<'ast> Visit<'ast> for Imports<'_> {
    fn visit_block(&mut self, block: &'ast syn::Block) {
        // Module aliases are in scope throughout their block, including
        // references above the use. They must not leak to sibling blocks.
        let mut outer = None;
        for stmt in &block.stmts {
            if let syn::Stmt::Item(syn::Item::Use(import)) = stmt {
                outer.get_or_insert_with(|| self.aliases.clone());
                self.visit_item_use(import);
            }
        }
        visit::visit_block(self, block);
        if let Some(aliases) = outer {
            self.aliases = aliases;
        }
    }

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

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        if self.module.starts_with("core::engine")
            && let syn::Type::Path(ty) = &*node.self_ty
            && ty.path.segments.last().is_some_and(|s| s.ident == "State")
        {
            for item in &node.items {
                if let syn::ImplItem::Fn(method) = item
                    && !matches!(method.vis, syn::Visibility::Inherited)
                    && let Some(receiver) = method.sig.receiver()
                    && receiver.mutability.is_some()
                {
                    assert!(
                        self.module != "core::engine"
                            && matches!(&method.vis, syn::Visibility::Restricted(v) if v.path.is_ident("super")),
                        "Engine::{}: public mutation outside decide",
                        method.sig.ident
                    );
                }
            }
        }
        visit::visit_item_impl(self, node);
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
        self.reexport = !matches!(node.vis, syn::Visibility::Inherited);
        self.tree(&mut Vec::new(), &node.tree);
        self.reexport = false;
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
    assert!(
        files.contains_key("app::demo")
            && files["app"].items.iter().any(
                |item| matches!(item, syn::Item::Mod(m) if m.ident=="demo" && m.content.is_none())
            ),
        "missing app::demo module"
    );
    let modules = files.keys().cloned().collect();
    let mut graph = Graph::new();

    for (name, file) in files {
        let mut imports = Imports {
            module: &name,
            modules: &modules,
            edges: BTreeSet::new(),
            aliases: BTreeMap::new(),
            reexport: false,
        };
        // A use item also applies above its declaration.
        for item in &file.items {
            if let syn::Item::Use(import) = item {
                imports.visit_item_use(import);
            }
        }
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
