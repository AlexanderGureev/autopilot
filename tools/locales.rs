// English is written in the code, every other language in locales/. Check that
// the two agree and that no other file brings a second language back.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;

use proc_macro2::{TokenStream, TokenTree};
use syn::visit::{self, Visit};

// Russian editions of the texts for people.
const EDITIONS: &[&str] = &["locales/ru/", "README.ru.md", "docs/guide.ru.md"];
// Working instructions and specs belong to the owner, not to the product. The
// samples of the spec format are a verbatim copy with checksums.
const OWNER: &[&str] = &[
    "AGENTS.md",
    ".agents/",
    "spec/",
    "tests/specs/files.md",
    "tests/specs/fixtures/",
];

type Names = BTreeSet<String>;

#[derive(Default)]
struct Phrases {
    // Template, its placeholders and whether it counts something.
    found: BTreeMap<String, (Names, bool)>,
    errors: Vec<String>,
}

fn placeholders(text: &str) -> Result<Names, String> {
    let mut names = Names::new();
    let mut rest = text;
    while let Some(at) = rest.find(['{', '}']) {
        let brace = &rest[at..=at];
        rest = &rest[at + 1..];
        if let Some(tail) = rest.strip_prefix(brace) {
            rest = tail;
            continue;
        }
        let (name, tail) = rest
            .split_once('}')
            .filter(|(name, _)| brace == "{" && syn::parse_str::<syn::Ident>(name).is_ok())
            .ok_or("unbalanced braces")?;
        names.insert(name.into());
        rest = tail;
    }
    Ok(names)
}

impl Phrases {
    fn add(&mut self, module: &str, template: String, args: Option<Names>, counted: bool) {
        let known = match placeholders(&template) {
            Ok(known) => known,
            Err(e) => {
                self.errors.push(format!("{module}: {template:?}: {e}"));
                return;
            }
        };
        if let Some(args) = args
            && args != known
        {
            self.errors.push(format!(
                "{module}: {template:?} takes {known:?}, got {args:?}"
            ));
        }
        self.found.insert(template, (known, counted));
    }

    // msg!("..." | "...", name, name = value) with an optional leading locale.
    fn phrase(&mut self, module: &str, name: &str, body: TokenStream) {
        let mut parts: Vec<Vec<TokenTree>> = vec![Vec::new()];
        for token in body {
            if matches!(&token, TokenTree::Punct(p) if p.as_char() == ',') {
                parts.push(Vec::new());
            } else {
                parts.last_mut().unwrap().push(token);
            }
        }
        if name == "tr" {
            parts.remove(0);
        }

        let mut parts = parts.into_iter().filter(|part| !part.is_empty());
        let templates: Vec<_> = parts
            .next()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|token| syn::parse2::<syn::LitStr>(token.into()).ok())
            .map(|text| text.value())
            .collect();
        let args: Names = parts.map(|part| part[0].to_string()).collect();

        match templates.as_slice() {
            [text] => self.add(module, text.clone(), Some(args), false),
            [one, many] => {
                if placeholders(one).as_ref() != Ok(&args) {
                    self.errors
                        .push(format!("{module}: {one:?} takes {args:?}"));
                }
                self.add(module, many.clone(), Some(args), true);
            }
            _ => self
                .errors
                .push(format!("{module}: {name}! needs a literal")),
        }
    }

    // The macros also stand inside other macros, which syn leaves unparsed.
    fn tokens(&mut self, module: &str, stream: TokenStream) {
        let mut tokens = stream.into_iter().peekable();
        while let Some(token) = tokens.next() {
            match token {
                TokenTree::Group(group) => self.tokens(module, group.stream()),
                // The definitions repeat themselves with a parameter: ! name { ... }
                TokenTree::Ident(name) if name == "macro_rules" => drop(tokens.nth(2)),
                TokenTree::Ident(name) if name == "msg" || name == "tr" => {
                    if !matches!(tokens.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '!') {
                        continue;
                    }
                    tokens.next();
                    if let Some(TokenTree::Group(group)) = tokens.next() {
                        self.phrase(module, &name.to_string(), group.stream());
                        self.tokens(module, group.stream());
                    }
                }
                _ => {}
            }
        }
    }
}

// clap turns documentation comments into help. They are catalog keys as well.
struct Help<'a>(&'a mut Phrases);

impl Help<'_> {
    fn docs(&mut self, attrs: &[syn::Attribute]) {
        for attr in attrs {
            if attr.path().is_ident("command") {
                let _ = attr.parse_nested_meta(|meta| {
                    if let Ok(value) = meta.value() {
                        let text = value.parse::<syn::Expr>()?;
                        if (meta.path.is_ident("about") || meta.path.is_ident("before_help"))
                            && let syn::Expr::Lit(text) = text
                            && let syn::Lit::Str(text) = text.lit
                        {
                            self.0.add("cli", text.value(), None, false);
                        }
                    }
                    Ok(())
                });
            }
            if attr.path().is_ident("doc")
                && let syn::Meta::NameValue(meta) = &attr.meta
                && let syn::Expr::Lit(text) = &meta.value
                && let syn::Lit::Str(text) = &text.lit
            {
                self.0
                    .add("cli", text.value().trim().to_owned(), None, false);
            }
        }
    }
}

impl<'ast> Visit<'ast> for Help<'_> {
    fn visit_item_struct(&mut self, node: &'ast syn::ItemStruct) {
        self.docs(&node.attrs);
        visit::visit_item_struct(self, node);
    }

    fn visit_variant(&mut self, node: &'ast syn::Variant) {
        self.docs(&node.attrs);
        visit::visit_variant(self, node);
    }

    fn visit_field(&mut self, node: &'ast syn::Field) {
        self.docs(&node.attrs);
    }
}

fn cyrillic(text: &str) -> bool {
    text.chars().any(|c| matches!(c, '\u{400}'..='\u{52f}'))
}

// A source archive has no repository. There every file belongs to the project
// except for the results of the build.
fn walk(dir: &Path, found: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.strip_prefix(".").unwrap().to_str().unwrap();
        if path.is_symlink() || path.is_file() {
            found.push(name.to_owned());
        } else if !matches!(name, "target" | "dist") {
            walk(&path, found);
        }
    }
}

fn files() -> Vec<String> {
    if !Path::new(".git").exists() {
        let mut found = Vec::new();
        walk(Path::new("."), &mut found);
        return found;
    }
    let output = Command::new("git")
        .args(["ls-files", "-z", "-co", "--exclude-standard"])
        .output()
        .unwrap();
    assert!(output.status.success(), "git ls-files");
    String::from_utf8(output.stdout)
        .unwrap()
        .split_terminator('\0')
        .map(str::to_owned)
        .collect()
}

// Two editions of one document keep the same keys and the same samples.
fn compare(path: &str, english: &toml::Value, russian: &toml::Value, errors: &mut Vec<String>) {
    match (english, russian) {
        (toml::Value::Table(a), toml::Value::Table(b)) => {
            for key in a.keys().chain(b.keys()).collect::<BTreeSet<_>>() {
                let path = format!("{path} {key}");
                match (a.get(key), b.get(key)) {
                    (Some(a), Some(b)) => compare(&path, a, b, errors),
                    (None, _) => errors.push(format!("{path}: not in English")),
                    (_, None) => errors.push(format!("{path}: not in Russian")),
                }
            }
        }
        (toml::Value::String(a), toml::Value::String(b)) => {
            let marks = |text: &str| -> Vec<String> {
                let mut marks: Vec<_> = text
                    .split("{{")
                    .skip(1)
                    .filter_map(|s| s.split_once("}}"))
                    .map(|(name, _)| name.to_owned())
                    .collect();
                marks.sort();
                marks
            };
            if marks(a) != marks(b) {
                errors.push(format!("{path}: different {{{{marks}}}}"));
            }
            if samples(a, "  ") != samples(b, "  ") {
                errors.push(format!("{path}: different commands"));
            }
        }
        _ if english == russian => {}
        _ => errors.push(format!("{path}: different values")),
    }
}

fn samples<'a>(text: &'a str, indent: &str) -> Vec<&'a str> {
    text.lines()
        .filter(|line| line.starts_with(indent))
        .collect()
}

// The Russian README quick-start block sets AUTOPILOT_LANG=ru and prints its
// fallback notice in Russian. Check that every command line still agrees.
fn normalize_readme_quickstart(block: &str, russian: bool) -> String {
    block
        .lines()
        .map(|line| {
            let trimmed = line.trim();
            if trimmed.starts_with('\'')
                && (trimmed.ends_with("' \\") || trimmed.ends_with("' >&2"))
            {
                let suffix = if trimmed.ends_with('\\') { "\\" } else { ">&2" };
                return format!("'MSG' {suffix}");
            }
            if russian {
                line.replacen("AUTOPILOT_LANG=ru \"$cli\" demo", "\"$cli\" demo", 1)
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// Commands and files in the fences are the same in both editions. Drawings in
// ```text are for people.
fn blocks(text: &str) -> Vec<&str> {
    text.split("\n```")
        .skip(1)
        .step_by(2)
        .filter(|block| !block.starts_with("text\n"))
        .collect()
}

fn main() {
    let mut phrases = Phrases::default();
    let mut errors = Vec::new();

    for path in files() {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let allowed = EDITIONS.iter().chain(OWNER).any(|p| path.starts_with(p));
        if !allowed && let Some(at) = text.lines().position(cyrillic) {
            errors.push(format!("{path}:{}: Russian outside locales", at + 1));
        }

        // A built-in graph describes itself in its own file.
        if path.starts_with("src/development/") && path.ends_with(".toml") {
            let graph: toml::Value = toml::from_str(&text).unwrap();
            if let Some(text) = graph.get("description").and_then(|d| d.as_str()) {
                phrases.add(&path, text.into(), None, false);
            }
        }

        let Some(module) = path.strip_prefix("src/").filter(|p| p.ends_with(".rs")) else {
            continue;
        };
        phrases.tokens(module, text.parse().unwrap());
        if module == "cli.rs" {
            Help(&mut phrases).visit_file(&syn::parse_file(&text).unwrap());
        }
    }
    errors.append(&mut phrases.errors);

    let read = |path: &str| fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let table = |path: &str| -> toml::Value { toml::from_str(&read(path)).unwrap() };
    let catalog = table("locales/ru/messages.toml");
    let catalog = catalog.as_table().unwrap();
    for (template, (names, counted)) in &phrases.found {
        let texts: Vec<_> = match catalog.get(template) {
            None => {
                errors.push(format!("no Russian for {template:?}"));
                continue;
            }
            Some(toml::Value::String(text)) if !counted => vec![text.as_str()],
            Some(toml::Value::Array(forms)) if *counted && forms.len() == 3 => {
                forms.iter().filter_map(|f| f.as_str()).collect()
            }
            _ => {
                errors.push(format!("wrong number of forms for {template:?}"));
                continue;
            }
        };
        for text in texts {
            if placeholders(text).as_ref() != Ok(names) {
                errors.push(format!("{text:?} has to take {names:?}"));
            }
        }
    }
    for template in catalog.keys() {
        if !phrases.found.contains_key(template) {
            errors.push(format!("unused Russian for {template:?}"));
        }
    }

    for name in ["commands", "examples"] {
        let path = |language| format!("locales/{language}/{name}.toml");
        compare(name, &table(&path("en")), &table(&path("ru")), &mut errors);
    }
    for (english, russian) in [
        ("README.md", "README.ru.md"),
        ("docs/guide.md", "docs/guide.ru.md"),
    ] {
        let path = english;
        let (english, russian) = (read(english), read(russian));
        let (english, russian) = (blocks(&english), blocks(&russian));
        for i in 0..english.len().max(russian.len()) {
            let matches = match (english.get(i), russian.get(i)) {
                (Some(en), Some(ru)) if path == "README.md" && i == 0 => {
                    normalize_readme_quickstart(en, false) == normalize_readme_quickstart(ru, true)
                        && ru.contains("AUTOPILOT_LANG=ru \"$cli\" demo")
                }
                (en, ru) => en == ru,
            };
            if !matches {
                errors.push(format!("{path}: block {} differs in Russian", i + 1));
            }
        }
    }

    for error in &errors {
        eprintln!("{error}");
    }
    assert!(errors.is_empty(), "{} locale errors", errors.len());
    println!("Locales OK ({} phrases)", phrases.found.len());
}
